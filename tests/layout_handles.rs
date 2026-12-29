use matrust::{Array, Engine, GraphicsKind};

fn as_bool(a: Array) -> bool {
    match a {
        Array::Logical(m) => m.as_scalar().unwrap(),
        _ => panic!("expected logical scalar"),
    }
}

fn as_text(a: Array) -> String {
    match a {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        _ => panic!("expected character row"),
    }
}

fn as_vec(a: Array) -> Vec<f64> {
    match a {
        Array::Numeric(m) => m.data().to_vec(),
        _ => panic!("expected numeric matrix"),
    }
}

fn as_handle_kind(a: Array) -> GraphicsKind {
    match a {
        Array::Graphics(g) => g.scalar_handle().unwrap().kind(),
        _ => panic!("expected graphics handle"),
    }
}

#[test]
fn layout_handles_no_output_statements_are_silent() {
    for command in ["subplot(2,1,1)", "tiledlayout(1,2)", "nexttile"] {
        let mut e = Engine::default();
        let result = e.execute(command).unwrap();
        assert!(result.output.is_empty(), "{command}: {:?}", result.output);
        assert!(e.array("ans").is_none(), "{command} set ans");
    }
}

#[test]
fn layout_handles_link_initial_union_and_keep_other_dimension() {
    let mut e = Engine::default();
    e.execute("a=subplot(1,2,1); b=subplot(1,2,2); xlim(a,[1 3]); xlim(b,[1 9]); linkaxes([a b],'x'); x1=xlim(a); x2=xlim(b); linkaxes([a b],'y'); xlim(a,[2 7]); x3=xlim(b);").unwrap();
    assert_eq!(as_vec(e.array("x1").unwrap()), vec![1., 9.]);
    assert_eq!(as_vec(e.array("x2").unwrap()), vec![1., 9.]);
    assert_eq!(as_vec(e.array("x3").unwrap()), vec![2., 7.]);
}

#[test]
fn layout_handles_replot_syncs_linked_limits() {
    let mut e = Engine::default();
    e.execute("a=subplot(1,2,1); plot(a,1:3); b=subplot(1,2,2); plot(b,1:3); linkaxes([a b],'x'); plot(a,1:9); xa=xlim(a); xb=xlim(b);").unwrap();
    assert_eq!(
        as_vec(e.array("xa").unwrap()),
        as_vec(e.array("xb").unwrap())
    );
    assert!(as_vec(e.array("xb").unwrap())[1] >= 9.);
}

#[test]
fn layout_handles_subplot_and_tiledlayout_basics() {
    let mut e = Engine::default();
    e.execute(
        "h=subplot(2,1,1); \
         ok=isgraphics(h); \
         tp=get(h,'Type'); \
         h2=subplot(2,1,2,'align'); \
         hp=subplot('Position',[0.15 0.2 0.7 0.6]);",
    )
    .unwrap();
    assert!(as_bool(e.array("ok").unwrap()));
    assert_eq!(as_text(e.array("tp").unwrap()), "axes");
    assert_eq!(as_handle_kind(e.array("h").unwrap()), GraphicsKind::Axes);
    assert_eq!(as_handle_kind(e.array("h2").unwrap()), GraphicsKind::Axes);
    assert_eq!(as_handle_kind(e.array("hp").unwrap()), GraphicsKind::Axes);

    e.execute(
        "clf; \
         f=gcf; \
         t=tiledlayout(1,2); \
         ok_t=isgraphics(t); \
         tp_t=get(t,'Type'); \
         gs=t.GridSize; \
         ts=t.TileSpacing; \
         pd=t.Padding; \
         par=t.Parent; \
         n0=numel(get(t,'Children')); \
         ax1=nexttile; \
         ax2=nexttile(t); \
         n2=numel(get(t,'Children'));",
    )
    .unwrap();
    assert!(as_bool(e.array("ok_t").unwrap()));
    assert_eq!(as_text(e.array("tp_t").unwrap()), "tiledlayout");
    assert_eq!(as_vec(e.array("gs").unwrap()), vec![1., 2.]);
    assert_eq!(as_text(e.array("ts").unwrap()), "loose");
    assert_eq!(as_text(e.array("pd").unwrap()), "loose");
    assert_eq!(
        as_handle_kind(e.array("par").unwrap()),
        GraphicsKind::Figure
    );
    assert_eq!(as_vec(e.array("n0").unwrap()), vec![0.]);
    assert_eq!(as_vec(e.array("n2").unwrap()), vec![2.]);
    assert_eq!(as_handle_kind(e.array("ax1").unwrap()), GraphicsKind::Axes);
    assert_eq!(as_handle_kind(e.array("ax2").unwrap()), GraphicsKind::Axes);
}

#[test]
fn layout_handles_axes_first_and_shared_labels() {
    let mut e = Engine::default();
    e.execute(
        "h=subplot(2,1,1); \
         other=subplot(2,1,2); \
         ln=plot(h,1:3); \
         p=get(ln,'Parent'); \
         same=isequal(p,h); \
         hold(h,'on'); \
         plot(h,[1 3],[3 1]); \
         title(h,'Top'); \
         xlabel(h,'X'); \
         ylabel(h,'Y'); \
         grid(h,'on'); \
         axis(h,[0 4 0 4]); \
         legend(h,'first','second');",
    )
    .unwrap();
    assert!(as_bool(e.array("same").unwrap()));
    assert_eq!(
        as_handle_kind(e.array("other").unwrap()),
        GraphicsKind::Axes
    );

    e.execute(
        "clf; \
         t=tiledlayout('flow'); \
         a1=nexttile; plot(a1,1:3); \
         a2=nexttile([1 1]); plot(a2,2:4); \
         title(t,'T'); \
         xlabel(t,'Shared X'); \
         ylabel(t,'Shared Y'); \
         s=t.Title.String; \
         sx=t.XLabel.String; \
         sy=t.YLabel.String;",
    )
    .unwrap();
    assert_eq!(as_text(e.array("s").unwrap()), "T");
    assert_eq!(as_text(e.array("sx").unwrap()), "Shared X");
    assert_eq!(as_text(e.array("sy").unwrap()), "Shared Y");
}

#[test]
fn layout_handles_linkaxes_and_clf_reset() {
    let mut e = Engine::default();
    e.execute(
        "a1=subplot(2,1,1); plot(a1,1:4); \
         a2=subplot(2,1,2); plot(a2,1:10); \
         linkaxes([a1 a2],'x'); \
         xlim(a1,[0 5]); \
         x2=xlim(a2); \
         linkaxes([a1 a2],'y'); \
         ylim(a1,[-2 8]); \
         y2=ylim(a2); \
         linkaxes([a1 a2],'off'); \
         xlim(a1,[1 2]); \
         x2_after=xlim(a2);",
    )
    .unwrap();
    assert_eq!(as_vec(e.array("x2").unwrap()), vec![0., 5.]);
    assert_eq!(as_vec(e.array("y2").unwrap()), vec![-2., 8.]);
    assert_eq!(as_vec(e.array("x2_after").unwrap()), vec![0., 5.]);

    // Verify desktop-style zoom propagation via Figure::sync_linked_axes
    e.execute("linkaxes([a1 a2],'xy');").unwrap();
    let fig = e.figure.as_mut().unwrap();
    fig.axes.xlim = Some([10., 20.]);
    fig.axes.ylim = Some([-5., 5.]);
    let active_id = fig.axes.identity.clone();
    fig.sync_linked_axes(&active_id, true, true);
    let (_, a1_axes) = fig
        .all_axes()
        .find(|(_, a)| !a.identity.same_object(&active_id))
        .unwrap();
    assert_eq!(a1_axes.xlim, Some([10., 20.]));
    assert_eq!(a1_axes.ylim, Some([-5., 5.]));

    // Verify clf(h), clf('reset'), and clf(h,'reset')
    e.execute(
        "f=figure; \
         c_default=get(f,'Color'); \
         set(f,'Color',[1 0 0]); \
         plot(1:3); \
         clf(f); \
         c_after_clf=get(f,'Color'); \
         clf('reset'); \
         c_after_reset=get(f,'Color'); \
         set(f,'Color',[0 1 0]); \
         clf(f,'reset'); \
         c_after_h_reset=get(f,'Color');",
    )
    .unwrap();
    let default_color = as_vec(e.array("c_default").unwrap());
    assert_eq!(as_vec(e.array("c_after_clf").unwrap()), vec![1., 0., 0.]);
    assert_eq!(as_vec(e.array("c_after_reset").unwrap()), default_color);
    assert_eq!(as_vec(e.array("c_after_h_reset").unwrap()), default_color);
}

#[cfg(feature = "plot-export")]
#[test]
fn layout_handles_png_renders_shared_title_above_both_tiles() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    e.execute(
        "t=tiledlayout(1,2); \
         nexttile(t); plot(1:3); \
         nexttile(t); plot([3 2 1]); \
         title(t,'SHARED TITLE'); \
         exportgraphics(gcf,'layout.png','BackgroundColor','white','Resolution',96); \
         title(t,'XXXXXXXXXXXX'); exportgraphics(gcf,'baseline.png','BackgroundColor','white','Resolution',96);",
    )
    .unwrap();
    let img = image::open(dir.path().join("layout.png"))
        .unwrap()
        .to_rgb8();
    let baseline = image::open(dir.path().join("baseline.png"))
        .unwrap()
        .to_rgb8();
    assert_eq!(img.dimensions(), baseline.dimensions());
    assert!(img.width() > 400 && img.height() > 200);
    // Find the horizontal top borders independently in each half of the image.
    let dark = |x, y| {
        let p = img.get_pixel(x, y);
        p[0] < 220 && p[1] < 220 && p[2] < 220
    };
    let border_y = |start, end| {
        (0..img.height() / 2)
            .find(|&y| (start..end).filter(|&x| dark(x, y)).count() > ((end - start) / 4) as usize)
            .expect("tile top border")
    };
    let left_border = border_y(0, img.width() / 2);
    let right_border = border_y(img.width() / 2, img.width());
    let top_border = left_border.min(right_border);
    let mut title_pixels = 0usize;
    let x0 = img.width() / 4;
    let x1 = 3 * img.width() / 4;
    for y in 0..top_border {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            if (p[0] < 230 || p[1] < 230 || p[2] < 230) && p != baseline.get_pixel(x, y) {
                title_pixels += 1;
            }
        }
    }
    assert!(
        title_pixels > 20,
        "Expected rendered shared title pixels above both tiles, found {title_pixels}"
    );
}

#[test]
fn figure_paper_properties_and_defaults() {
    let mut e = Engine::default();
    e.execute(
        "f = figure(); \
         pt0 = get(f, 'PaperType'); \
         po0 = get(f, 'PaperOrientation'); \
         pu0 = get(f, 'PaperUnits'); \
         pm0 = get(f, 'PaperPositionMode'); \
         set(f, 'papertype', 'a4', 'paperorientation', 'landscape', \
                'paperunits', 'centimeters', 'paperposition', [1 2 20 15], \
                'paperpositionmode', 'auto', 'papersize', [21 29.7]); \
         pt = get(f, 'PaperType'); \
         po = get(f, 'PaperOrientation'); \
         pu = get(f, 'PaperUnits'); \
         pp = get(f, 'PaperPosition'); \
         pm = get(f, 'PaperPositionMode'); \
         ps = get(f, 'PaperSize');",
    )
    .unwrap();
    assert_eq!(as_text(e.array("pt0").unwrap()), "usletter");
    assert_eq!(as_text(e.array("po0").unwrap()), "portrait");
    assert_eq!(as_text(e.array("pu0").unwrap()), "inches");
    assert_eq!(as_text(e.array("pm0").unwrap()), "auto");
    assert_eq!(as_text(e.array("pt").unwrap()), "a4");
    assert_eq!(as_text(e.array("po").unwrap()), "landscape");
    assert_eq!(as_text(e.array("pu").unwrap()), "centimeters");
    assert_eq!(e.variables["pp"].data(), &[1., 2., 20., 15.]);
    assert_eq!(as_text(e.array("pm").unwrap()), "auto");
    assert_eq!(e.variables["ps"].data(), &[21., 29.7]);
    // Error case: unknown paper type stays an error.
    assert!(e.execute("set(f, 'PaperType', 'notapaper');").is_err());
}

#[test]
fn figure_default_axes_position_applies_to_new_axes() {
    let mut e = Engine::default();
    e.execute(
        "f = figure(); \
         set(f, 'DefaultAxesPosition', [0.2 0.25 0.6 0.5]); \
         d = get(f, 'DefaultAxesPosition'); \
         ax = axes('Parent', f); \
         p = get(ax, 'Position');",
    )
    .unwrap();
    assert_eq!(e.variables["d"].data(), &[0.2, 0.25, 0.6, 0.5]);
    assert_eq!(e.variables["p"].data(), &[0.2, 0.25, 0.6, 0.5]);
    // Error case: invalid axes position default stays an error.
    assert!(
        e.execute("set(f, 'DefaultAxesPosition', [0.2 0.2 -0.1 0.5]);")
            .is_err()
    );
}

/// Reset view of one axes: its limits are automatic again, and axes linked with
/// it share the range that holds the data of all of them.
#[test]
fn layout_handles_reset_view_of_linked_axes_shows_all_their_data() {
    let mut e = Engine::default();
    e.execute(
        "a=subplot(3,1,1); plot(a,0:10,0:10); \
         b=subplot(3,1,2); plot(b,2:20,1:19); \
         c=subplot(3,1,3); plot(c,0:50,0:50); \
         linkaxes([a b],'x'); \
         xlim(a,[4 5]); ylim(a,[1 2]); ylim(b,[3 4]); xlim(c,[1 2]);",
    )
    .unwrap();
    let figure = e.figure.as_mut().unwrap();
    let limits = |figure: &matrust::plot::Figure, samples: usize| {
        let (_, axes) = figure
            .all_axes()
            .find(|(_, a)| a.series[0].points.len() == samples)
            .unwrap();
        (axes.identity.clone(), axes.xlim, axes.ylim)
    };
    let (first, x, _) = limits(figure, 11);
    assert_eq!(x, Some([4., 5.]));
    figure.reset_axes_view(&first, true, true);
    assert_eq!(limits(figure, 11).1, Some([0., 20.]));
    assert_eq!(limits(figure, 19).1, Some([0., 20.]));
    assert_eq!(limits(figure, 11).2, None);
    // Only x is linked, and the third axes belongs to nobody.
    assert_eq!(limits(figure, 19).2, Some([3., 4.]));
    let (third, x, _) = limits(figure, 51);
    assert_eq!(x, Some([1., 2.]));
    figure.reset_axes_view(&third, true, false);
    assert_eq!(limits(figure, 51).1, None);
}

/// The button "Reset view" also gives the height back to the linked axes: a
/// zoom with the mouse changes both directions of the axes under it.
#[test]
fn layout_handles_reset_view_button_resets_linked_axes_in_both_directions() {
    let mut e = Engine::default();
    e.execute(
        "a=subplot(3,1,1); plot(a,0:10,0:10); \
         b=subplot(3,1,2); plot(b,2:20,1:19); \
         c=subplot(3,1,3); plot(c,0:50,0:50); \
         linkaxes([a b],'x'); \
         xlim(a,[4 5]); ylim(b,[3 4]); xlim(c,[1 2]); ylim(c,[1 2]);",
    )
    .unwrap();
    let figure = e.figure.as_mut().unwrap();
    let limits = |figure: &matrust::plot::Figure, samples: usize| {
        let (_, axes) = figure
            .all_axes()
            .find(|(_, a)| a.series[0].points.len() == samples)
            .unwrap();
        (axes.identity.clone(), axes.xlim, axes.ylim)
    };
    let first = limits(figure, 11).0;
    figure.reset_view(&first);
    for samples in [11, 19] {
        let (_, x, y) = limits(figure, samples);
        assert_eq!((x, y), (Some([0., 20.]), None), "{samples} samples");
    }
    // The third axes is linked with nobody and keeps its zoom.
    let (_, x, y) = limits(figure, 51);
    assert_eq!((x, y), (Some([1., 2.]), Some([1., 2.])));
}
