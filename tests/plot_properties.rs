use matrust::{
    Engine, files,
    plot::{LinePattern, PlotKind},
};

#[test]
fn marker_only_plot_is_a_mutable_line() {
    let mut e = Engine::default();
    e.execute("h=plot(1:3,1:3,'*'); assert(strcmp(get(h,'Type'),'line')); assert(strcmp(get(h,'LineStyle'),'none')); set(h,'Color',[1 0 0],'LineStyle','--'); assert(isequal(get(h,'Color'),[1 0 0])); assert(strcmp(get(h,'LineStyle'),'--')); ").unwrap();
    assert!(e.figure.as_ref().unwrap().svg().contains("#ff0000"));
}

#[test]
fn plot_property_pairs_must_follow_all_data() {
    let mut e = Engine::default();
    e.execute("plot(1:3,1:3,'r','LineWidth',2);").unwrap();
    assert!(
        e.execute("plot(1:3,1:3,'color','b',1:3,1:3,'ro');")
            .is_err()
    );
    assert!(e.execute("loglog(1:3,1:3,'LineWidth',2,'v');").is_err());
}

#[test]
fn fix15_plot_properties_automatic_color_order_root_and_yyaxis() {
    let mut e = Engine::default();
    e.execute(
        "ax = axes; order = get(ax, 'ColorOrder');
         assert(isequal(order, get(groot, 'DefaultAxesColorOrder')));
         assert(isequal(order, get(groot, 'FactoryAxesColorOrder')));
         yyaxis left; h = plot(1:3);
         assert(isequal(get(h, 'Color'), order(1,:)));",
    )
    .unwrap();
}

#[test]
fn fix15_plot_properties_default_line_color_keeps_plot_color_order() {
    // The public graphics defaults page gives ColorOrder priority for plot.
    let mut e = Engine::default();
    e.execute(
        "set(groot, 'DefaultLineColor', 'k');
         h = plot(rand(3,2));
         order = get(gca, 'ColorOrder');
         c1 = get(h(1), 'Color'); c2 = get(h(2), 'Color');
         assert(~isequal(c1, c2));
         assert(isequal(c1, order(1,:)) && isequal(c2, order(2,:)));
         primitive = line(1:2, 1:2);
         assert(isequal(get(primitive, 'Color'), [0 0 0]));
         manual = line(1:2, 1:2, 'Color', 'r');
         assert(isequal(get(manual, 'Color'), [1 0 0]));
         ax = gca; ax.ColorOrder = [1 0 1; 0 1 1];
         assert(isequal(get(h(1), 'Color'), [1 0 1]));
         assert(isequal(get(h(2), 'Color'), [0 1 1]));
         assert(isequal(get(primitive, 'Color'), [0 0 0]));
         set(groot, 'DefaultLineColor', 'factory');
         factory = get(groot, 'FactoryLineColor');
         assert(isequal(get(groot, 'DefaultLineColor'), factory));
         restored = line(1:2, 1:2);
         assert(isequal(get(restored, 'Color'), round(255 * factory) / 255));
         reset(groot);",
    )
    .unwrap();
}

#[test]
fn plot_properties_apply_to_all_new_pairs_and_columns_with_explicit_precedence() {
    let mut e = Engine::default();
    e.execute("plot([1 2],[3 4],'ro',[2 3],[5 6],'b--','LineWidth',2.5,'Color',[0.1 0.5 1],'LineStyle','-.','DisplayName','Measured');").unwrap();
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.series.len(), 2);
    for s in &f.series {
        assert_eq!(s.line_width, Some(2.5));
        assert_eq!(s.color, [26, 128, 255]);
        assert_eq!(s.pattern, LinePattern::DashDot);
        assert_eq!(s.kind, PlotKind::Line);
        assert_eq!(s.label, "Measured");
    }
    assert!(f.series[0].markers);
    assert!(!f.series[1].markers);
    assert_eq!(
        f.series[1].points.iter().collect::<Vec<_>>().as_slice(),
        &[[2., 5.], [3., 6.]]
    );
    e.execute("plot([1 2;3 4;5 6],'linewidth',1,'LINEWIDTH',4,'Color','#09F');")
        .unwrap();
    let f = e.figure.unwrap();
    assert_eq!(f.series.len(), 2);
    assert_eq!(
        f.series[1].points.iter().collect::<Vec<_>>().as_slice(),
        &[[1., 2.], [2., 4.], [3., 6.]]
    );
    assert!(
        f.series
            .iter()
            .all(|s| s.line_width == Some(4.) && s.color == [0, 153, 255])
    );
}

#[test]
fn plot_properties_hold_preserves_old_shared_samples_and_other_axes() {
    let mut e = Engine::default();
    e.execute("subplot(1,2,1);plot([1 2]);subplot(1,2,2);plot([3 4]);hold on;")
        .unwrap();
    let original = e.figure.clone().unwrap();
    e.execute("plot([5 6],'LineWidth',3,'Visible','off','DisplayName','Hidden');")
        .unwrap();
    let f = e.figure.unwrap();
    assert!((f.series[0].points).same_storage(&original.series[0].points));
    assert_eq!(f.series[0].line_width, None);
    assert!(!f.series[1].visible);
    assert_eq!(f.series[1].label, "Hidden");
    assert!(
        f.layout.as_ref().unwrap().others[0]
            .axes
            .same_snapshot(&original.layout.as_ref().unwrap().others[0].axes)
    );
}

#[test]
fn plot_properties_supported_plot_families_keep_geometry_and_style() {
    for command in ["plot", "semilogx", "semilogy", "loglog", "stairs", "stem"] {
        let mut e = Engine::default();
        e.execute(&format!(
            "{command}([1 2],[3 4],'r--o','Color','magenta','LineWidth',2,'Visible',1);"
        ))
        .unwrap();
        let s = &e.figure.as_ref().unwrap().series[0];
        assert_eq!(s.color, [255, 0, 255]);
        assert_eq!(s.line_width, Some(2.));
        assert_eq!(
            s.points.iter().collect::<Vec<_>>().as_slice(),
            &[[1., 3.], [2., 4.]]
        );
        assert!(s.visible && s.markers);
    }
    let mut e = Engine::default();
    e.execute("stem([1 2],'filled','LineWidth',2,'Visible',false);")
        .unwrap();
    let s = &e.figure.as_ref().unwrap().series[0];
    assert!(s.marker_filled && !s.visible);
    e.execute("scatter([1 2],[3 4],'MarkerEdgeColor','#123456','LineWidth',3);")
        .unwrap();
    let s = &e.figure.as_ref().unwrap().series[0];
    assert_eq!(
        s.marker_edge_color,
        matrust::plot::MarkerColor::Rgb([0x12, 0x34, 0x56])
    );
    assert_ne!(s.color, [0x12, 0x34, 0x56]);
    e.execute("bar([1 2;3 4],'FaceColor','cyan','DisplayName','Bars','Visible','off');")
        .unwrap();
    assert!(
        e.figure
            .as_ref()
            .unwrap()
            .series
            .iter()
            .all(|s| s.color == [0, 255, 255] && !s.visible)
    );
    assert!(e.figure.as_ref().unwrap().series[0].bar_offset < 0.);
}

#[test]
fn plot_properties_invalid_pairs_preserve_existing_figure_and_data() {
    let mut e = Engine::default();
    e.execute("plot([1 2]);title('Keep');hold on;").unwrap();
    let before = e.figure.clone().unwrap();
    for source in [
        "plot([1 2],'LineWidth')",
        "plot([1 2],'LineWidth',0)",
        "plot([1 2],'LineWidth',NaN)",
        "plot([1 2],'LineWidth',[1 2])",
        "plot([1 2],'Color',[0 1 2])",
        "plot([1 2],'Color',[0 NaN 1])",
        "plot([1 2],'Color','#zff')",
        "plot([1 2],'Color','none')",
        "plot([1 2],'Visible',2)",
        "plot([1 2],'Visible','maybe')",
        "plot([1 2],'DisplayName',12)",
        "plot([1 2],'MarkerIndices',8)",
        "plot([1 2],'LineStyle','invalid')",
        "plot([1 2],'LineWidth',2,[1 2],[3 4])",
        "plot('Color','red')",
        "bar([1 2],'LineWidth',0)",
        "bar([1 2],'Color','red')",
        "scatter([1 2],'Color','red')",
    ] {
        assert!(e.execute(source).is_err(), "{source}");
        assert!(before.same_snapshot(e.figure.as_ref().unwrap()), "{source}");
        assert!(
            (before.series[0].points).same_storage(&e.figure.as_ref().unwrap().series[0].points)
        );
    }
    let source = format!("plot([1 2]{});", ",'Visible',1".repeat(17));
    assert!(e.execute(&source).unwrap_err().contains("16 plot property"));
    assert!(before.same_snapshot(e.figure.as_ref().unwrap()));
}

#[test]
fn plot_properties_named_colors_and_native_fig_roundtrips() {
    let mut e = Engine::default();
    e.execute(
        "plot([1 2],[3 4],'bo-','Color','red','LineWidth',3,'DisplayName','Saved','Visible','on');",
    )
    .unwrap();
    let f = e.figure.as_ref().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for ext in ["mfig", "fig"] {
        let path = dir.path().join(format!("properties.{ext}"));
        files::save_figure(&path, f).unwrap();
        let read = files::load_figure(&path).unwrap();
        assert_eq!(read.svg(), f.svg());
        assert_eq!(read.series[0].line_width, Some(3.));
    }
    for (color, rgb) in [
        ("RED", [255, 0, 0]),
        ("g", [0, 255, 0]),
        ("#abc", [170, 187, 204]),
        ("#A0b1C2", [160, 177, 194]),
    ] {
        e.execute(&format!("plot([1 2],'Color','{color}');"))
            .unwrap();
        assert_eq!(e.figure.as_ref().unwrap().series[0].color, rgb);
    }
}

#[test]
fn fix15c_color_order_recolors_yyaxis_lines_and_rulers_by_side() {
    let mut e = Engine::default();
    e.execute(
        "yyaxis left; h1 = plot(1:3); yyaxis right; h2 = plot(1:3);
         set(gca, 'ColorOrder', [1 0 0; 0 0 1]);
         assert(isequal(h2.Color, [0 0 1]));
         assert(isequal(get(gca, 'YColor'), [0 0 1]));
         yyaxis left;
         assert(isequal(h1.Color, [1 0 0]));
         assert(isequal(get(gca, 'YColor'), [1 0 0]));
         yyaxis right; h3 = plot(1:3);
         assert(isequal(h3.Color, [0 0 1]));
         set(gca, 'ColorOrder', [0 1 0; 1 0 1]);
         assert(isequal(h3.Color, [1 0 1]));
         figure; set(gca, 'ColorOrder', [1 0 0; 0 0 1]);
         yyaxis right; h4 = plot(1:3);
         set(gca, 'ColorOrder', [0 1 0; 1 0 1]);
         assert(isequal(h4.Color, [1 0 1]));
         assert(isequal(get(gca, 'YColor'), [1 0 1]));",
    )
    .unwrap();
}

#[test]
fn fix15c_theme_change_recolors_automatic_yyaxis_rulers_and_lines() {
    let mut e = Engine::default();
    e.execute(
        "yyaxis left; h1 = plot(1:3); hold on; h2 = plot(1:3, 'r');
         yyaxis right; h3 = plot(1:3);
         set(gcf, 'Theme', 'dark');
         order = get(gca, 'ColorOrder');
         assert(isequal(get(gca, 'YColor'), order(2,:)));
         assert(isequal(get(h3, 'Color'), order(2,:)));
         yyaxis left;
         assert(isequal(get(gca, 'YColor'), order(1,:)));
         assert(isequal(get(h1, 'Color'), order(1,:)));
         assert(isequal(get(h2, 'Color'), [1 0 0]));
         set(gca, 'YColor', 'g');
         set(gcf, 'Theme', 'light');
         assert(isequal(get(gca, 'YColor'), [0 1 0]));
         yyaxis right;
         light_order = get(gca, 'ColorOrder');
         assert(isequal(get(gca, 'YColor'), light_order(2,:)));
         assert(isequal(get(h3, 'Color'), light_order(2,:)));",
    )
    .unwrap();
}

#[test]
fn fix15c_animatedline_honours_default_line_color() {
    let mut e = Engine::default();
    e.execute(
        "set(groot, 'DefaultLineColor', 'k');
         a = animatedline(1:2, 1:2);
         assert(isequal(get(a, 'Color'), [0 0 0]));
         p = plot(1:2, 1:2);
         order = get(gca, 'ColorOrder');
         assert(isequal(get(p, 'Color'), order(1,:)));",
    )
    .unwrap();
}

#[test]
fn creation_metadata_and_stacking() {
    let mut e = Engine::default();
    e.execute("h=plot([1 2; 3 4],'Tag','ref','UserData',{'abc',42}); assert(numel(findall(gca,'Type','line','Tag','ref'))==2); assert(numel(findobj(gca,'Tag','ref'))==2); assert(isequal(get(h(1),'UserData'),{'abc',42})); set(h(2),'UserData','text'); assert(strcmp(get(h(2),'UserData'),'text')); hold on; a=line([1 2],[3 4],'Tag','primitive','UserData','hello'); assert(strcmp(get(a,'UserData'),'hello')); assert(numel(findall(gca,'Tag','primitive'))==1);").unwrap();
    e.execute("p=plot3(1:2,1:2,1:2,'Tag','three','UserData','text'); assert(strcmp(get(p,'UserData'),'text')); hold on; s=scatter(1:2,1:2,'Tag','dots'); b=bar(1:2,'Tag','bars'); t=stairs(1:2,'Tag','stairs'); m=stem(1:2,'Tag','stem'); assert(strcmp(get(s,'Tag'),'dots')); assert(strcmp(get(b,'Tag'),'bars')); assert(strcmp(get(t,'Tag'),'stairs')); assert(strcmp(get(m,'Tag'),'stem'));").unwrap();
    let err = e.execute("plot(1:3,'NotAProperty',1);").unwrap_err();
    assert!(err.contains("NotAProperty"), "{err}");
    // Creation-time HandleVisibility stays an explicit error until legend/Children honour it (r4 review item 8).
    let err = e
        .execute("plot(1:3,'HandleVisibility','off');")
        .unwrap_err();
    assert!(err.contains("HandleVisibility"), "{err}");
    e.execute("clf; a=line(1:2,1:2); b=line(1:2,2:3); c=line(1:2,3:4); k=get(gca,'Children'); assert(isequal(k,[c;b;a])); uistack(a); k=get(gca,'Children'); assert(isequal(k,[a;c;b])); uistack(a,'bottom'); k=get(gca,'Children'); assert(isequal(k,[c;b;a])); uistack(a,'up'); k=get(gca,'Children'); assert(isequal(k,[c;a;b])); uistack(c,'down',2); k=get(gca,'Children'); assert(isequal(k,[a;b;c])); uistack([b;c],'top'); k=get(gca,'Children'); assert(isequal(k,[b;c;a]));").unwrap();
    assert!(e.execute("uistack(42)").is_err());
    e.execute("figure(2); d=line(1:2,1:2);").unwrap();
    assert!(e.execute("uistack([a;d])").is_err());
}
