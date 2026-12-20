use matrust::{Engine, files, plot::Position};

#[test]
fn position_edit_preserves_all_samples_and_roundtrips_without_overlap_deletion() {
    let mut e = Engine::default();
    e.execute("tiledlayout(2,2);nexttile;plot([1 2]);title('First');nexttile;plot([3 4]);title('Second');nexttile([1 2]);plot([5 6]);title('Third');sgtitle('Overview');").unwrap();
    let mut f = e.figure.unwrap();
    let original = f.clone();
    let original_positions = original.normalized_axes_positions();
    let active = [0.12, 0.10, 0.76, 0.30];
    f.reposition_axes(active).unwrap();
    assert_eq!(f.active_position().normalized_plot_box(), Some(active));
    assert!(f.layout.as_ref().unwrap().tiled.is_none());
    assert_eq!(f.layout.as_ref().unwrap().title, "Overview");
    assert_eq!(f.all_axes().count(), 3);
    for (_, axes) in f.all_axes() {
        let (old_pos, old) = original
            .all_axes()
            .find(|(_, a)| a.title == axes.title)
            .unwrap();
        assert!(axes.same_snapshot(old));
        assert!((axes.series[0].points).same_storage(&old.series[0].points));
        if old_pos != original.active_position() {
            let expected = original_positions
                .iter()
                .find(|(p, _)| *p == old_pos)
                .unwrap()
                .1;
            let actual = f.all_axes().find(|(_, a)| a.title == axes.title).unwrap().0;
            assert_eq!(actual.normalized_plot_box(), Some(expected));
        }
    }
    let snapshot = f.clone();
    for invalid in [[0., 0., 0., 0.5], [0., 0., f64::NAN, 0.5]] {
        assert!(f.reposition_axes(invalid).is_err());
        assert!(f.same_snapshot(&snapshot));
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edited.mfig");
    files::save_figure(&path, &f).unwrap();
    let restored = files::load_figure(&path).unwrap();
    assert_eq!(restored.svg(), f.svg());
    f.set_shared_title(String::new()).unwrap();
    let path = dir.path().join("edited.fig");
    files::save_figure(&path, &f).unwrap();
    assert_eq!(files::load_figure(&path).unwrap().svg(), f.svg());
}

#[test]
fn geometry_conversion_matches_fig_and_handles_single_empty_and_minimum_boxes() {
    let mut e = Engine::default();
    e.execute("plot([1 2 3]);").unwrap();
    let mut f = e.figure.unwrap();
    let p = f.normalized_axes_positions()[0].1;
    for (actual, expected) in p
        .into_iter()
        .zip([70. / 960., 70. / 560., 850. / 960., 430. / 560.])
    {
        assert!((actual - expected).abs() < 1e-15);
    }
    let samples = f.series[0].points.clone();
    f.reposition_axes([0., 0., 1. / 256., 1. / 256.]).unwrap();
    assert!((samples).same_storage(&f.series[0].points));
    assert_eq!(f.point_count(), 3);

    e = Engine::default();
    e.execute("tiledlayout(2,2);").unwrap();
    let empty = e.figure.as_mut().unwrap();
    assert!(empty.normalized_axes_positions().is_empty());
    assert!(empty.reposition_axes([0.1, 0.1, 0.8, 0.8]).is_err());
    assert!(empty.empty_layout());
    e.execute("nexttile;plot([1 2]);nexttile;plot([3 4]);")
        .unwrap();
    let f = e.figure.as_ref().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grid.fig");
    files::save_figure(&path, f).unwrap();
    let loaded = files::load_figure(&path).unwrap();
    let mut expected: Vec<_> = f
        .normalized_axes_positions()
        .into_iter()
        .map(|(_, v)| Position::from_normalized(v).unwrap())
        .collect();
    let mut actual: Vec<_> = loaded.all_axes().map(|(p, _)| p).collect();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
}

#[test]
fn normalized_position_extending_past_unit_box_is_accepted_and_nonpositive_rejected() {
    let mut e = Engine::default();
    e.execute(
        "h1 = axes; plot(1:3); \
         set(h1, 'Units', 'normalized', 'Position', [0.06 0.01 0.5 1]); \
         p1 = get(h1, 'Position');",
    )
    .unwrap();
    assert_eq!(e.variables["p1"].data(), &[0.06, 0.01, 0.5, 1.]);
    e.execute("set(h1, 'Position', [-0.1 0.01 0.5 1]); p1n = get(h1, 'Position');")
        .unwrap();
    assert_eq!(e.variables["p1n"].data(), &[-0.1, 0.01, 0.5, 1.]);
    let svg = e.figure.as_ref().unwrap().svg();
    assert!(svg.contains("<svg "));
    // Non-positive width/height and non-finite positions stay errors.
    assert!(e.execute("set(h1, 'Position', [0.1 0.1 0 0.5]);").is_err());
    assert!(
        e.execute("set(h1, 'Position', [0.1 0.1 0.5 -0.2]);")
            .is_err()
    );
    assert!(
        e.execute("set(h1, 'Position', [NaN 0.1 0.5 0.5]);")
            .is_err()
    );
}

#[test]
fn overlapping_position_edits_keep_axes_and_invalid_dimensions_error() {
    let mut e = Engine::default();
    e.execute("a=subplot(1,2,1); b=subplot(1,2,2); set(a,'Position',[0 0 1 1]); set(b,'OuterPosition',[0 0 1 1]);").unwrap();
    assert_eq!(e.figure.as_ref().unwrap().all_axes().count(), 2);
    assert!(e.execute("set(a,'Position',[0 0 -1 1]);").is_err());
}

#[test]
fn coincident_positions_keep_handle_targets_distinct() {
    let mut e = Engine::default();
    e.execute("a=subplot(1,2,1); plot(a,1:3); b=subplot(1,2,2); plot(b,4:6); p=[0.1 0.1 0.7 0.7]; set(a,'Position',p); set(b,'Position',p); plot(a,1:9); set(a,'XLim',[0 10]); nb=numel(get(b,'Children')); lb=get(b,'XLim'); na=numel(get(a,'Children')); la=get(a,'XLim');").unwrap();
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.all_axes().count(), 2);
    let series: Vec<_> = f
        .all_axes()
        .map(|(_, a)| a.series[0].points.len())
        .collect();
    assert!(series.contains(&9) && series.contains(&3));
    e.execute("assert(na==1 && nb==1); assert(isequal(la,[0 10])); assert(~isequal(lb,la)); ha=get(a,'Children'); hb=get(b,'Children'); ya=get(ha,'YData'); yb=get(hb,'YData'); assert(isequal(ya(:),(1:9)')); assert(isequal(yb(:),(4:6)'));")
        .unwrap();
}

// Reference for the Units tests below: the Axes Properties doc rule (Position is
// relative to the parent figure in Units; pixel origin = parent bottom-left, as a
// 0-based distance; changing Units converts the values; absolute-units axes keep
// their size on a parent resize) plus arithmetic with FigureUnits (96 px/inch).
fn row(e: &Engine, name: &str) -> Vec<f64> {
    e.variables[name].data().to_vec()
}
fn assert_close(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for (a, b) in actual.iter().zip(expected) {
        assert!(
            (a - b).abs() <= 1e-12 * b.abs().max(1.),
            "{actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn axes_units_pixels_converts_default_position_without_moving() {
    let mut e = Engine::default();
    e.execute(
        "f = figure('Position',[100 100 800 600]); ax = axes; n = ax.Position; \
         ax.Units = 'pixels'; p = ax.Position; u = get(ax,'Units'); q = get(ax,'InnerPosition');",
    )
    .unwrap();
    assert_eq!(row(&e, "n"), [0.13, 0.11, 0.775, 0.815]);
    let expected = [0.13 * 800., 0.11 * 600., 0.775 * 800., 0.815 * 600.];
    assert_close(&row(&e, "p"), &expected);
    assert_close(&row(&e, "q"), &expected);
    e.execute("assert(strcmp(u,'pixels'))").unwrap();
    // The axes did not move: the drawn normalized box is unchanged.
    let f = e.figure.as_ref().unwrap();
    assert_eq!(
        f.normalized_axes_positions()[0].1,
        [0.13, 0.11, 0.775, 0.815]
    );
}

#[test]
fn pixel_axes_keep_size_on_figure_resize_and_normalized_axes_scale() {
    let mut e = Engine::default();
    e.execute(
        "f = figure('Position',[100 100 800 600]); ax = axes; \
         set(ax,'Units','pixels','Position',[50 60 400 300]); \
         f.Position(3:4) = [1000 800]; p = ax.Position; fp = f.Position;",
    )
    .unwrap();
    assert_eq!(row(&e, "fp"), [100., 100., 1000., 800.]);
    assert_eq!(row(&e, "p"), [50., 60., 400., 300.]);
    let f = e.figure.as_ref().unwrap();
    assert_close(
        &f.normalized_axes_positions()[0].1,
        &[0.05, 0.075, 0.4, 0.375],
    );
    e.execute("ax.Units = 'normalized'; n = ax.Position; u = ax.Units;")
        .unwrap();
    assert_eq!(row(&e, "n"), [0.05, 0.075, 0.4, 0.375]);
    e.execute("assert(strcmp(u,'normalized'))").unwrap();
    // Normalized axes scale with the parent: same fractions after a resize.
    e.execute("set(f,'Position',[100 100 500 400]); m = get(ax,'Position');")
        .unwrap();
    assert_eq!(row(&e, "m"), [0.05, 0.075, 0.4, 0.375]);
}

#[test]
fn inches_centimeters_points_characters_round_trip_at_96_pixels_per_inch() {
    let mut e = Engine::default();
    e.execute(
        "figure('Position',[100 100 800 600]); ax = axes('Units','inches','Position',[1 1 4 3]); \
         i0 = ax.Position; ax.Units = 'pixels'; px = ax.Position; \
         ax.Units = 'centimeters'; cm = ax.Position; ax.Units = 'points'; pt = ax.Position; \
         ax.Units = 'characters'; ch = ax.Position; ax.Units = 'normalized'; nz = ax.Position; \
         ax.Units = 'inches'; i1 = ax.Position;",
    )
    .unwrap();
    assert_eq!(row(&e, "i0"), [1., 1., 4., 3.]);
    assert_close(&row(&e, "px"), &[96., 96., 384., 288.]);
    assert_close(&row(&e, "cm"), &[2.54, 2.54, 10.16, 7.62]);
    assert_close(&row(&e, "pt"), &[72., 72., 288., 216.]);
    // Character cell 5 x 13 px (FigureUnits::CHAR_CELL_PX).
    assert_close(
        &row(&e, "ch"),
        &[96. / 5., 96. / 13., 384. / 5., 288. / 13.],
    );
    assert_close(&row(&e, "nz"), &[0.12, 0.16, 0.48, 0.48]);
    assert_close(&row(&e, "i1"), &[1., 1., 4., 3.]);
}

#[test]
fn axes_constructor_applies_units_and_position_in_argument_order() {
    let mut e = Engine::default();
    e.execute(
        "figure('Position',[100 100 800 600]); a = axes('Units','pixels','Position',[80 60 400 300]); \
         pa = a.Position; set(a,'Units','normalized'); na = a.Position; \
         figure('Position',[100 100 800 600]); b = axes('Position',[0.1 0.1 0.5 0.5],'Units','pixels'); \
         pb = b.Position; ub = get(b,'Units');",
    )
    .unwrap();
    assert_eq!(row(&e, "pa"), [80., 60., 400., 300.]);
    assert_close(&row(&e, "na"), &[0.1, 0.1, 0.5, 0.5]);
    assert_close(&row(&e, "pb"), &[80., 60., 400., 300.]);
    e.execute("assert(strcmp(ub,'pixels'))").unwrap();
    assert!(e.execute("set(b,'Units','furlongs')").is_err());
    assert!(e.execute("set(b,'Position',[0 0 -1 10])").is_err());
}

#[test]
fn outer_position_in_pixels_is_kept_and_reported_in_units() {
    let mut e = Engine::default();
    e.execute(
        "f = figure('Position',[100 100 800 600]); ax = axes; ax.Units = 'pixels'; \
         ax.OuterPosition = [0 0 800 600]; o = ax.OuterPosition; \
         f.Position(3:4) = [1600 1200]; o2 = ax.OuterPosition; \
         ax.Units = 'normalized'; on = ax.OuterPosition;",
    )
    .unwrap();
    // A quarter-size outer box is below the layout's minimum plot area (an
    // older limit, also in v0.1.4), so the resize halves a full-size box.
    assert_eq!(row(&e, "o"), [0., 0., 800., 600.]);
    assert_eq!(row(&e, "o2"), [0., 0., 800., 600.]);
    assert_close(&row(&e, "on"), &[0., 0., 0.5, 0.5]);
}

// Review finding 5: Units alone changes how the axes follows a figure resize,
// so it is part of the editing snapshot the desktop reconciles.
#[test]
fn axes_units_change_alone_changes_the_figure_snapshot() {
    let mut e = Engine::default();
    e.execute("figure; ax = axes;").unwrap();
    let before = e.figure.clone().unwrap();
    assert!(before.same_snapshot(e.figure.as_ref().unwrap()));
    e.execute("ax.Units = 'pixels';").unwrap();
    let pixels = e.figure.clone().unwrap();
    assert!(!before.same_snapshot(&pixels));
    assert!(!before.axes.same_metadata(&pixels.axes));
    e.execute("ax.Units = 'normalized';").unwrap();
    assert!(!pixels.same_snapshot(e.figure.as_ref().unwrap()));
}
