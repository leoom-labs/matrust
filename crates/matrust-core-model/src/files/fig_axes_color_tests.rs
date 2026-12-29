use super::*;

// Authored minimal supported projection of the observed axes/text RGB properties.
// It is not a MATLAB-produced fixture and does not import the shipped arrow scene.
#[cfg(test)]
fn projection(
    background: mat::Encoded<'static>,
    extra: Option<(&'static str, mat::Encoded<'static>)>,
) -> Vec<u8> {
    projection_fields(background, extra.into_iter().collect())
}
pub fn projection_fields(
    background: mat::Encoded<'static>,
    extras: Vec<(&'static str, mat::Encoded<'static>)>,
) -> Vec<u8> {
    let mut props = vec![
        ("Color", background),
        ("XColor", num(&[-0., 0.15, 1.])),
        ("YColor", num(&[0.25, 0.5, 0.75])),
        ("XGrid", mat::text("off")),
        ("YGrid", mat::text("off")),
        ("XLim", num(&[0., 1.])),
        ("YLim", num(&[1., 3.])),
    ];
    props.extend(extras);
    let line = node(
        "graph2d.lineseries",
        3.,
        vec![
            ("XData", num(&[-0., 1.])),
            ("YData", num(&[2., 3.])),
            ("Color", num(&[0., 0., 1.])),
        ],
        vec![],
        &[],
    );
    let title = node(
        "text",
        4.,
        vec![
            ("String", mat::text("")),
            ("Color", num(&[0.125, 0.25, 0.5])),
            ("ColorMode", mat::text("auto")),
        ],
        vec![],
        &[],
    );
    let xlabel = node(
        "text",
        5.,
        vec![("String", mat::text("Time")), ("Color", num(&[1., 0., 0.]))],
        vec![],
        &[],
    );
    let ylabel = node(
        "text",
        6.,
        vec![
            ("String", mat::text("Value")),
            ("Color", num(&[0., 1., 0.])),
        ],
        vec![],
        &[],
    );
    let axes = node(
        "axes",
        2.,
        props,
        vec![line, title, xlabel, ylabel],
        &[2., 3., 4., 0.],
    );
    mat::file(mat::structure(
        "hgS_070000",
        node(
            "figure",
            1.,
            vec![("CurrentAxes", num(&[2.]))],
            vec![axes],
            &[],
        ),
    ))
    .unwrap()
}

#[test]
fn genuine_saved_reference_label_rgb_is_imported_without_theme_or_color_mode_inference() {
    for name in ["matlab-lines.fig", "matlab-lines-v6.fig"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fig")
            .join(name);
        let figure = load_matlab_figure(&path).unwrap();
        assert_eq!(figure.appearance, None);
        let colors = figure.colors.unwrap();
        assert_eq!(colors.background, None);
        assert_eq!(colors.x, None);
        assert_eq!(colors.y, None);
        assert_eq!(colors.title, Some([0.; 3]));
        assert_eq!(colors.xlabel, Some([0.15; 3]));
        assert_eq!(colors.ylabel, Some([0.15; 3]));
        assert_eq!(
            (&*figure.title, &*figure.xlabel, &*figure.ylabel),
            ("Shared figure", "Time", "Amplitude")
        );
        let bytes = crate::files::encode_native_figure(&figure).unwrap();
        let native = crate::files::decode_native_figure(&bytes).unwrap();
        assert!(figure.same_metadata(&native));
        assert_eq!(crate::files::encode_native_figure(&native).unwrap(), bytes);
    }
}

#[test]
fn explicit_light_rgb_fig_projection_keeps_colors_and_empty_label_through_two_saves() {
    let bytes = projection(num(&[1., 1., 1.]), None);
    let source = decode_matlab_figure(&bytes).unwrap();
    let stamp = crate::plot::SnapshotStamp::new(&source);
    let mut current = source.clone();
    for _ in 0..2 {
        let written = encode_matlab_figure(&current).unwrap();
        current = decode_matlab_figure(&written).unwrap();
        assert_eq!(current.colors, source.colors);
        assert!(current.title.is_empty());
        assert_eq!(current.xlabel, "Time");
        assert_eq!(current.ylabel, "Value");
        for (a, b) in current.series[0]
            .points
            .iter()
            .zip(source.series[0].points.iter())
        {
            assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));
        }
    }
    assert!(stamp.matches(&source));
    assert!(
        source.series[0]
            .points
            .same_storage(&source.clone().series[0].points)
    );
    let mut dark = source.clone();
    dark.set_figure_theme(crate::plot::FigureTheme::Dark);
    dark.series[0].kind = PlotKind::Stairs; // Still outside the Dark static subset.
    let error = encode_matlab_figure(&dark).unwrap_err();
    assert!(error.contains("stairs and stem"), "{error}");
    assert_eq!(dark.colors, source.colors);
}

#[test]
fn unsupported_color_storage_and_unrepresented_explicit_grid_styles_are_not_dropped() {
    for rgb in [
        mat::text("none"),
        num(&[0., 1.]),
        num(&[0., f64::NAN, 1.]),
        num(&[0., -0.1, 1.]),
        num(&[0., f64::INFINITY, 1.]),
    ] {
        assert!(decode_matlab_figure(&projection(rgb, None)).is_err());
    }
    for (key, value) in [
        ("GridColor", num(&[1., 0., 0.])),
        ("GridAlpha", num(&[0.5])),
        ("MinorGridColor", num(&[1., 0., 0.])),
        ("MinorGridAlpha", num(&[0.5])),
    ] {
        let error =
            decode_matlab_figure(&projection(num(&[1.; 3]), Some((key, value)))).unwrap_err();
        assert!(error.contains(key), "{error}");
    }
    for key in ["MinorGridColorMode", "MinorGridAlphaMode"] {
        for mode in ["auto", "manual"] {
            let error =
                decode_matlab_figure(&projection(num(&[1.; 3]), Some((key, mat::text(mode)))))
                    .unwrap_err();
            assert!(error.contains(key), "{error}");
        }
    }
    for (axis, key) in ["XMinorGrid", "YMinorGrid"].into_iter().enumerate() {
        // Minor grids are represented now; only their explicit style is not.
        for state in [false, true] {
            let value = mat::text(if state { "on" } else { "off" });
            let figure = decode_matlab_figure(&projection(num(&[1.; 3]), Some((key, value))));
            assert_eq!(figure.unwrap().axes.minor_grid[axis], state);
        }
        assert!(
            decode_matlab_figure(&projection(
                num(&[1.; 3]),
                Some((key, mat::text("invalid")))
            ))
            .is_err()
        );
    }
    // The exact observed shipped storage kind (miUINT8 inside mxDOUBLE) is
    // accepted through the same borrowed number reader; no f64 array copy.
    let data = [1_u8, 0, 1];
    let fields = BTreeMap::from([(
        "Color".into(),
        Value::Number {
            kind: 2,
            endian: mat::Endian::Big,
            bytes: &data,
            count: 3,
            shape: [1, 3],
        },
    )]);
    assert_eq!(
        optional_axes_rgb(&fields, "Color").unwrap(),
        Some([1., 0., 1.])
    );
}

#[test]
fn visible_ruler_and_modern_implicit_grids_publish_complete_static_light_fig() {
    let source = decode_matlab_figure(&projection(num(&[1.; 3]), None)).unwrap();
    let root = std::env::temp_dir().join(format!(
        "matrust-fig-ruler-grid-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let destination = root.join("existing.fig");
    let old = encode_matlab_figure(&source).unwrap();
    std::fs::write(&destination, &old).unwrap();
    for x in [false, true] {
        let mut edited = source.clone();
        edited.xgrid = x;
        edited.ygrid = !x;
        let stamp = crate::plot::SnapshotStamp::new(&edited);
        save_matlab_figure(&destination, &edited).unwrap();
        let reopened = load_matlab_figure(&destination).unwrap();
        let expected = edited
            .axes
            .resolve_colors(edited.resolve_appearance(crate::plot::BaseTheme::Light));
        let actual = reopened
            .axes
            .resolve_colors(reopened.resolve_appearance(crate::plot::BaseTheme::Light));
        assert_eq!(
            (actual.grid_x, actual.grid_y, actual.grid_alpha),
            (expected.grid_x, expected.grid_y, expected.grid_alpha)
        );
        assert_eq!((reopened.xgrid, reopened.ygrid), (x, !x));
        assert_eq!(reopened.colors.unwrap().grid.unwrap().alpha, 1.);
        let native = crate::files::decode_native_figure(
            &crate::files::encode_native_figure(&edited).unwrap(),
        )
        .unwrap();
        assert!(native.same_metadata(&edited));
        assert!(stamp.matches(&edited));
        assert!(
            edited.series[0]
                .points
                .same_storage(&source.series[0].points)
        );
    }
    let mut modern = source.clone();
    modern.colors = None;
    modern.set_figure_theme(crate::plot::FigureTheme::Auto);
    for x in [false, true] {
        modern.xgrid = x;
        modern.ygrid = !x;
        let stamp = crate::plot::SnapshotStamp::new(&modern);
        save_matlab_figure(&destination, &modern).unwrap();
        let reopened = load_matlab_figure(&destination).unwrap();
        let grid = reopened.colors.unwrap().grid.unwrap();
        assert_eq!(
            (grid.alpha, grid.color_mode, grid.alpha_mode),
            (
                0.15,
                crate::plot::ColorMode::Auto,
                crate::plot::ColorMode::Auto
            )
        );
        assert_eq!((reopened.xgrid, reopened.ygrid), (x, !x));
        assert!(stamp.matches(&modern));
        let native = crate::files::decode_native_figure(
            &crate::files::encode_native_figure(&modern).unwrap(),
        )
        .unwrap();
        assert!(native.same_metadata(&modern));
    }
    modern.xgrid = false;
    modern.ygrid = false;
    save_matlab_figure(&destination, &modern).unwrap();
    let reopened = load_matlab_figure(&destination).unwrap();
    assert!(!reopened.xgrid && !reopened.ygrid);
    assert_eq!(
        reopened.series[0].points.len(),
        modern.series[0].points.len()
    );
    assert!(
        modern.series[0]
            .points
            .same_storage(&source.series[0].points)
    );
    std::fs::remove_dir_all(root).unwrap();
}
