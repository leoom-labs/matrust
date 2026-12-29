use matrust::{
    Engine, Matrix, files,
    plot::{Figure, LinePattern, PlotKind},
};
fn run(source: &str) -> Figure {
    let mut e = Engine::default();
    e.execute(source).unwrap();
    e.figure.unwrap()
}
#[test]
fn matrix_series_pairs_styles_and_hold_preserve_data() {
    let f = run(
        "x=[1 2 3];Y=[2 4;3 5;4 6];plot(x,Y);hold on;plot(x,x.^2,'r--o');legend('a','b','square');grid off;",
    );
    assert_eq!(f.series.len(), 3);
    assert_eq!(
        f.series[1].points.iter().collect::<Vec<_>>().as_slice(),
        &[[1., 4.], [2., 5.], [3., 6.]]
    );
    assert_eq!(f.series[2].color, [255, 0, 0]);
    assert_eq!(f.series[2].pattern, LinePattern::Dashed);
    assert!(f.series[2].markers && f.legend && f.hold && !f.xgrid && !f.ygrid);
    let f = run("plot([1 2],[2 3],'b:',[2 4],[5 6],'ko');");
    assert_eq!(f.series.len(), 2);
    assert_eq!(f.series[1].kind, PlotKind::Line);
    assert_eq!(f.series[1].pattern, LinePattern::None);
    assert!(run("plot([1 2],'k.');").series[0].marker_filled);
    let f = run("plot([1 2],[2 3]);hold on;plot([1 2],[3 4]);hold off;plot([5 6]);");
    assert_eq!(f.series.len(), 1);
    assert_eq!(f.series[0].points.get(0).unwrap(), [1., 5.]);
}
#[test]
fn row_and_column_orientations_and_shared_y() {
    let f = run("plot([10 20],[1 2;3 4;5 6]);");
    assert_eq!(f.series.len(), 3);
    assert_eq!(
        f.series[2].points.iter().collect::<Vec<_>>().as_slice(),
        &[[10., 5.], [20., 6.]]
    );
    let f = run("plot([1 2;3 4;5 6],[10 20 30]);");
    assert_eq!(f.series.len(), 2);
    assert_eq!(
        f.series[1].points.iter().collect::<Vec<_>>().as_slice(),
        &[[2., 10.], [4., 20.], [6., 30.]]
    );
    let f = run("plot([1 2;3 4;5 6],[10 20]);");
    assert_eq!(f.series.len(), 3);
    assert_eq!(
        f.series[1].points.iter().collect::<Vec<_>>().as_slice(),
        &[[3., 10.], [4., 20.]]
    );
}
#[test]
fn figure_selection_retains_shared_storage_and_independent_axes() {
    let mut e = Engine::default();
    e.execute("figure(3);plot([1 2],[3 4]);hold on;xlim([0 3]);")
        .unwrap();
    let data = e.figure.as_ref().unwrap().series[0].points.clone();
    e.execute("figure(7);bar([4 -2 5]);figure(3);").unwrap();
    assert!((data).same_storage(&e.figure.as_ref().unwrap().series[0].points));
    assert!(e.figure.as_ref().unwrap().hold);
    assert_eq!(e.figure_ids(), vec![3, 7]);
    e.execute("close(3);").unwrap();
    assert_eq!(e.current_figure, 7);
    assert_eq!(e.figure.as_ref().unwrap().series[0].kind, PlotKind::Bar);
    e.execute("close all;").unwrap();
    assert!(e.figure_ids().is_empty());
    for i in 1..=16 {
        e.select_figure(i).unwrap();
    }
    assert!(e.select_figure(17).is_err());
    assert_eq!(e.figure_ids().len(), 16);
}
#[test]
fn invalid_plot_and_axis_edits_do_not_replace_figure() {
    let mut e = Engine::default();
    e.execute("plot([1 2],[3 4]);axis([0 5 -2 6]);").unwrap();
    let data = e.figure.as_ref().unwrap().series[0].points.clone();
    for bad in [
        "plot([1 2],[1 2 3])",
        "plot([1 2],'bad')",
        "axis([0 1 5 2])",
        "bar([2 1],[1 2])",
        "plot(zeros(10001,100))",
    ] {
        assert!(e.execute(bad).is_err(), "{bad}");
        assert!((data).same_storage(&e.figure.as_ref().unwrap().series[0].points));
        assert_eq!(e.figure.as_ref().unwrap().ylim, Some([-2., 6.]));
    }
    e.execute("limits=axis();xlim('auto');clf;").unwrap();
    assert_eq!(e.variables["limits"].data(), &[0., 5., -2., 6.]);
    assert!(e.figure.unwrap().series.is_empty());
}
#[test]
fn grouped_bars_have_separate_offsets_and_zero_baseline() {
    let f = run("bar([10 20 30],[1 -2;3 4;5 6]);");
    assert_eq!(f.series.len(), 2);
    assert!(f.series[0].bar_offset < 0. && f.series[1].bar_offset > 0.);
    assert_eq!(f.series[0].bar_width, 4.);
    assert_eq!(f.bounds().1, [-2., 6.]);
    let f = run("bar([2 3]);");
    assert_eq!(f.bounds().1, [0., 3.]);
    assert!(f.svg().contains("<rect x="));
}
#[test]
fn large_series_parallel_construction_matches_serial() {
    let x = Matrix::from_column_vec(20000, 1, (0..20000).map(|i| i as f64).collect()).unwrap();
    let y =
        Matrix::from_column_vec(20000, 8, (0..160000).map(|i| (i as f64).sin()).collect()).unwrap();
    let run = |n| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap()
            .install(|| Figure::new(&x, &y).unwrap())
    };
    let a = run(1);
    let b = run(8);
    for (a, b) in a.series.iter().zip(&b.series) {
        assert_eq!(a.points, b.points);
    }
}
#[test]
fn editable_multiseries_roundtrip_preserves_styles_bits_and_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multi.mfig");
    let f = run(
        "plot([0 1 2],[NaN 2 Inf],'r-.');hold on;scatter([3 4],[5 6]);bar([8 9],[2 -1]);legend('A <&>','scatter','bars');axis([-1 10 -2 8]);title('Multiple series');grid off;",
    );
    files::save_figure(&path, &f).unwrap();
    let loaded = files::load_figure(&path).unwrap();
    assert_eq!(loaded.svg(), f.svg());
    assert!(loaded.hold);
    assert!(!loaded.xgrid && !loaded.ygrid);
    for (a, b) in f.series.iter().zip(&loaded.series) {
        assert_eq!(a.label, b.label);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.pattern, b.pattern);
        for (x, y) in a.points.iter().flatten().zip(b.points.iter().flatten()) {
            assert_eq!(x.to_bits(), y.to_bits());
        }
    }
    let csv = dir.path().join("multi.csv");
    files::write_figure_csv(&csv, &loaded).unwrap();
    let text = std::fs::read_to_string(csv).unwrap();
    assert!(text.starts_with("series,x,y\n"));
    assert_eq!(text.lines().count(), 8);
}
#[test]
fn legacy_figure_loads_and_inconsistent_new_metadata_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.mfig");
    let json = br#"{"title":"old","xlabel":"x","ylabel":"y","count":1}"#;
    let mut bytes = b"MATRFIG1".to_vec();
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(json);
    bytes.extend_from_slice(&1f64.to_le_bytes());
    bytes.extend_from_slice(&2f64.to_le_bytes());
    std::fs::write(&path, &bytes).unwrap();
    let f = files::load_figure(&path).unwrap();
    assert_eq!(f.series[0].points.get(0).unwrap(), [1., 2.]);
    bytes[..8].copy_from_slice(b"MATRFIG2");
    std::fs::write(&path, &bytes).unwrap();
    assert!(files::load_figure(&path).is_err());
    let mut f = f;
    f.series[0].bar_width = f64::NAN;
    assert!(files::save_figure(&path, &f).is_err());
}
#[test]
fn all_bounds_and_svg_geometry_remain_finite_with_extreme_data() {
    let x = Matrix::from_column_slice(1, 3, &[-f64::MAX, 0., f64::MAX]).unwrap();
    let f = Figure::new(&x, &x).unwrap();
    let svg = f.svg();
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
    let tiny = Matrix::from_column_slice(1, 2, &[1e-310, 2e-310]).unwrap();
    let svg = Figure::new(&tiny, &tiny).unwrap().svg();
    assert!(svg.contains("e-310"));
    assert!(svg.contains("M70.00,490.00 L920.00,60.00"));
    let mut f = f;
    f.xlim = Some([-1., 1.]);
    f.ylim = Some([-1., 1.]);
    let svg = f.svg();
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
}
#[cfg(feature = "plot-export")]
#[test]
fn multiseries_exports_decode_with_both_colors_and_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let f = run(
        "plot([0 1 2],[0 2 0],'r--o');hold on;plot([0 1 2],[2 0 2],'b:');bar([0.5 1.5],[0.3 0.4]);legend('red','blue','bars');",
    );
    for ext in ["png", "jpg", "bmp", "tiff", "svg", "pdf"] {
        let path = dir.path().join(format!("figure.{ext}"));
        matrust::export::export_figure(&f, &path, 960, 560).unwrap();
        if !matches!(ext, "svg" | "pdf") {
            let img = image::open(path).unwrap().to_rgb8();
            for channel in [0, 2] {
                assert!(
                    img.pixels()
                        .filter(|p| p.0[channel] > 150 && p.0[1] < 100)
                        .count()
                        > 100
                );
            }
        }
    }
}

#[test]
fn set_on_numeric_patch_handle_array_and_empty_varargin() {
    let mut e = Engine::default();
    e.execute(
        "figure(); ax = gca; hold(ax, 'on'); \
         h = zeros(2, 1); \
         h(1) = patch(ax, [0 1 0], [0 0 1], [0 0 0], 'r'); \
         h(2) = patch(ax, [1 2 1], [0 0 1], [0 0 0], 'b'); \
         set(h); \
         set(h, 'FaceAlpha', 0.5); \
         a1 = get(h(1), 'FaceAlpha'); \
         a2 = get(h(2), 'FaceAlpha');",
    )
    .unwrap();
    assert_eq!(e.variables["a1"].as_scalar().unwrap(), 0.5);
    assert_eq!(e.variables["a2"].as_scalar().unwrap(), 0.5);
    // Error case: arbitrary numeric double is still rejected.
    assert!(e.execute("set(42, 'FaceAlpha', 0.5);").is_err());
}

#[test]
fn plot_scalar_paired_with_vector_creates_single_point_series() {
    let mut e = Engine::default();
    e.execute("h1 = plot([1; 2; 3], -2.8, 'bx');").unwrap();
    assert_eq!(e.figure.as_ref().unwrap().axes.series.len(), 3);
    assert_eq!(e.figure.as_ref().unwrap().axes.series[0].points.len(), 1);
    assert_eq!(
        e.figure.as_ref().unwrap().axes.series[2].points.get(0),
        Some([3.0, -2.8])
    );

    e.execute("h2 = plot(1.5, [10 20], 'ro');").unwrap();
    assert_eq!(e.figure.as_ref().unwrap().axes.series.len(), 2);
    assert_eq!(
        e.figure.as_ref().unwrap().axes.series[1].points.get(0),
        Some([1.5, 20.0])
    );
    // Error case: mismatched non-scalar vectors stay an error.
    assert!(e.execute("plot([1 2 3], [1 2]);").is_err());
}

#[test]
fn daspect_and_triplot_behavior_and_errors() {
    let mut e = Engine::default();
    e.execute(
        "figure(); plot([0 2], [0 1]); \
         assert(strcmp(daspect('mode'), 'auto')); \
         daspect([1 1 1]); \
         r1 = daspect; \
         assert(strcmp(daspect('mode'), 'manual')); \
         daspect('auto'); \
         assert(strcmp(daspect('mode'), 'auto'));",
    )
    .unwrap();
    assert_eq!(e.variables["r1"].data(), &[1., 1., 1.]);
    assert!(e.execute("daspect([1 0 1]);").is_err());

    e.execute(
        "figure(); \
         T = [1 2 3; 2 3 4]; \
         x = [0 1 0 1]'; y = [0 0 1 1]'; \
         h = triplot(T, x, y, 'r--'); \
         assert(strcmp(get(h, 'Type'), 'line')); \
         tr = triangulation(T, [x y]); \
         h2 = triplot(tr, 'LineWidth', 2);",
    )
    .unwrap();
    // Two triangles sharing 1 edge = 5 unique edges => 5*2 + 4 NaNs = 14 points.
    assert_eq!(e.figure.as_ref().unwrap().axes.series.len(), 1);
    assert_eq!(e.figure.as_ref().unwrap().axes.series[0].points.len(), 14);
    // Error case: 3-D triangulation is rejected by triplot.
    assert!(
        e.execute("tr3 = triangulation([1 2 3 4], [0 0 0; 1 0 0; 0 1 0; 0 0 1]); triplot(tr3);")
            .is_err()
    );
}

#[test]
fn triplot_preserves_subplot_axes_and_title() {
    let mut e = Engine::default();
    e.execute("figure(); subplot(2,2,2); ax = gca; t = title('kept'); pos = get(ax,'Position'); triplot([1 2 3],[0 1 0],[0 0 1]); assert(ax == gca); assert(isequal(pos,get(gca,'Position'))); set(t,'String','still here'); assert(strcmp(get(t,'String'),'still here'));").unwrap();
    assert_eq!(
        e.figure.as_ref().unwrap().axes.view,
        matrust::plot::view3d::VIEW_2D
    );
}

#[test]
fn triplot_explicit_line_spec_overrides_defaults() {
    let mut e = Engine::default();
    e.execute("set(groot,'DefaultLineLineStyle',':','DefaultLineMarker','+'); h = triplot([1 2 3],[0 1 0],[0 0 1],'r--o','LineStyle','-.'); assert(strcmp(get(h,'Marker'),'o')); assert(strcmp(get(h,'LineStyle'),'-.')); h = triplot([1 2 3],[0 1 0],[0 0 1],'r--'); assert(strcmp(get(h,'LineStyle'),'--')); ").unwrap();
    assert_eq!(
        e.figure.as_ref().unwrap().axes.series[0].pattern,
        LinePattern::Dashed
    );
}

#[test]
fn triplot_rejects_oversized_edge_workspace() {
    let mut e = Engine::default();
    let err = e
        .execute("triplot(ones(333334,3),[0 1 0],[0 0 1]);")
        .unwrap_err();
    assert!(
        err.to_string().contains("mesh exceeds plot point limit"),
        "{err}"
    );
}

#[test]
fn plot_box_aspect_ratio_and_pbaspect_behavior_and_errors() {
    let mut e = Engine::default();
    e.execute(
        "figure(); \
         h1 = subplot(1, 2, 1); plot([0 1], [0 1]); pbaspect([2 1 1]); \
         assert(strcmp(pbaspect('mode'), 'manual')); \
         assert(strcmp(get(h1, 'PlotBoxAspectRatioMode'), 'manual')); \
         r1 = pbaspect; \
         assert(isequal(r1, [2 1 1])); \
         h2 = subplot(1, 2, 2); plot([0 1], [0 1]); \
         h2.PlotBoxAspectRatio = h1.PlotBoxAspectRatio; \
         h2.PlotBoxAspectRatio(1) = h2.PlotBoxAspectRatio(1) / 2; \
         r2 = get(h2, 'PlotBoxAspectRatio'); \
         assert(isequal(r2, [1 1 1])); \
         pbaspect(h1, 'auto'); \
         assert(strcmp(get(h1, 'PlotBoxAspectRatioMode'), 'auto'));",
    )
    .unwrap();
    let svg = e.figure.as_ref().unwrap().svg();
    assert!(!svg.is_empty());
    // Error cases: non-positive or wrong-length vectors stay errors.
    assert!(e.execute("pbaspect([1 0 1]);").is_err());
    assert!(
        e.execute("set(gca, 'PlotBoxAspectRatio', [1 -1 1]);")
            .is_err()
    );
    assert!(
        e.execute("set(gca, 'PlotBoxAspectRatioMode', 'bogus');")
            .is_err()
    );
}

#[test]
fn numeric_handle_array_limit_is_checked_before_resolution() {
    let mut e = Engine::default();
    let err = e.execute("set(zeros(1,70000));").unwrap_err();
    assert!(
        err.to_string()
            .contains("Cell table exceeds 65536 slots or dimension bound"),
        "{err}"
    );
}

#[test]
fn pbaspect_auto_matches_axes_property() {
    let mut e = Engine::default();
    e.execute("figure(); plot([0 1], [0 1]); a = pbaspect; b = get(gca,'PlotBoxAspectRatio'); assert(isequal(a,b)); assert(a(1) ~= a(2)); subplot(1,2,2); plot([0 1],[1 0]); assert(isequal(pbaspect, get(gca,'PlotBoxAspectRatio'))); pbaspect([2 3 4]); assert(isequal(pbaspect, get(gca,'PlotBoxAspectRatio'))); pbaspect('auto'); assert(isequal(pbaspect, get(gca,'PlotBoxAspectRatio')));").unwrap();
}

#[test]
fn axes_title_and_labels_fontname_roundtrip() {
    let mut e = Engine::default();
    e.execute("plot([0 1]); t=title('T','FontName','Courier'); x=xlabel('X','FontName','Arial'); y=ylabel('Y','FontName','Times'); s=subtitle('S','FontName','Courier'); assert(strcmp(get(t,'FontName'),'Courier')); assert(strcmp(get(x,'FontName'),'Arial')); assert(strcmp(get(y,'FontName'),'Times')); assert(strcmp(get(s,'FontName'),'Courier')); set(t,'FontName','Arial'); set(x,'FontName','Courier'); set(y,'FontName','Arial'); set(s,'FontName','Times'); assert(strcmp(get(t,'FontName'),'Arial')); assert(strcmp(get(x,'FontName'),'Courier')); assert(strcmp(get(y,'FontName'),'Arial')); assert(strcmp(get(s,'FontName'),'Times'));").unwrap();
    assert!(e.execute("set(t,'FontName','');").is_err());
}

#[test]
fn hold_on_append_preserves_order_color_cycling_and_legend_entries() {
    let mut e = Engine::default();
    e.execute(
        "plot([0 1],[1 1],'DisplayName','first'); \
         hold on; \
         legend('show'); \
         for k = 2:10, plot([0 1],[k k]); end",
    )
    .unwrap();
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.series.len(), 10);
    for (i, s) in f.series.iter().enumerate() {
        let expected_y = (i + 1) as f64;
        assert_eq!(s.points.get(0).unwrap(), [0., expected_y]);
        assert_eq!(s.points.get(1).unwrap(), [1., expected_y]);
        assert_eq!(s.auto_palette.unwrap().slot, (i % 7) as u8);
    }
    assert_eq!(f.palette_cycle.unwrap().next_slot, 10 % 7);
    let labels: Vec<String> = f
        .legend_entries()
        .map(|(_, s)| s.label.to_string())
        .collect();
    assert_eq!(
        labels,
        vec![
            "first", "data2", "data3", "data4", "data5", "data6", "data7", "data8", "data9",
            "data10",
        ]
    );
    f.validate().unwrap();
}

#[test]
fn hold_on_erroring_append_leaves_figure_unchanged() {
    let mut e = Engine::default();
    e.execute(
        "plot([0 1],[1 2],'DisplayName','a'); \
         hold on; \
         legend('show'); \
         plot([0 1],[2 3],'DisplayName','b');",
    )
    .unwrap();
    let before = e.figure.clone().unwrap();
    let before_svg = before.svg();
    for bad in [
        "plot([0 1],[3 4],'LineWidth',-1)",
        "plot([0 1],[3 4],'MarkerSize',0)",
        "plot([0 1],[3 4],'NoSuchProp',1)",
        "plot([0 1],[3 4],'zzz')",
        "plot([0 1],[3 4],'DisplayName',repmat('x',1,5000))",
    ] {
        assert!(e.execute(bad).is_err(), "expected error for: {bad}");
        let after = e.figure.as_ref().unwrap();
        assert_eq!(
            after.series.len(),
            before.series.len(),
            "series len changed on {bad}"
        );
        assert_eq!(
            after.palette_cycle, before.palette_cycle,
            "palette changed on {bad}"
        );
        assert!(after.same_snapshot(&before), "snapshot changed on {bad}");
        assert_eq!(after.svg(), before_svg, "svg changed on {bad}");
    }
    // Subsequent valid append continues from the exact pre-error palette slot & legend count.
    e.execute("plot([0 1],[3 4]);").unwrap();
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.series.len(), 3);
    assert_eq!(f.series[2].auto_palette.unwrap().slot, 2);
    assert_eq!(f.series[2].label, "data3");
    f.validate().unwrap();

    // Log-axis stem with invalid BaseValue also rolls back cleanly.
    let mut e2 = Engine::default();
    e2.execute("semilogy([1 2],[1 10]); hold on; semilogy([1 2],[2 20]);")
        .unwrap();
    let before2 = e2.figure.clone().unwrap();
    let before2_svg = before2.svg();
    assert!(e2.execute("stem([1 2],[1 2],'BaseValue',-1)").is_err());
    let after2 = e2.figure.as_ref().unwrap();
    assert!(after2.same_snapshot(&before2));
    assert_eq!(after2.svg(), before2_svg);
}

#[test]
fn hold_on_point_budget_error_raised_at_same_count() {
    let mut e = Engine::default();
    e.execute(
        "x = zeros(1, 100000); \
         plot(x, x); \
         hold on; \
         for k = 2:10, plot(x, x); end",
    )
    .unwrap();
    let before = e.figure.clone().unwrap();
    assert_eq!(before.series.len(), 10);
    assert_eq!(before.point_count(), matrust::plot::MAX_POINTS);
    let err = e.execute("plot([0], [0])").unwrap_err();
    assert!(
        err.contains("Geometry exceeds the retained/expanded resource budget limits"),
        "unexpected budget error: {err}"
    );
    let after = e.figure.as_ref().unwrap();
    assert_eq!(after.series.len(), 10);
    assert_eq!(after.point_count(), matrust::plot::MAX_POINTS);
    assert!(after.same_snapshot(&before));
}
