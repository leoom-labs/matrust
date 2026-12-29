//! Axes colour FIG tests that replay through the engine (from src/files/fig_axes_color_tests.rs).
use crate::files::fig_mat as mat;
use crate::files::matlab_fig::axes_color_tests::projection_fields;
use crate::files::matlab_fig::{decode_matlab_figure, encode_matlab_figure, num};

#[test]
fn complete_authored_grid_records_preserve_independent_modes_through_fig_and_script() {
    use crate::plot::{BaseTheme, ColorMode};
    for x in ["auto", "manual"] {
        for y in ["auto", "manual"] {
            for grid in ["auto", "manual"] {
                let bytes = projection_fields(
                    num(&[1.; 3]),
                    vec![
                        ("GridColor", num(&[0.6, 0.2, 0.4])),
                        ("GridAlpha", num(&[0.4])),
                        ("XColorMode", mat::text(x)),
                        ("YColorMode", mat::text(y)),
                        ("GridColorMode", mat::text(grid)),
                        ("GridAlphaMode", mat::text("manual")),
                    ],
                );
                let source = decode_matlab_figure(&bytes).unwrap();
                let saved = source.colors.unwrap().grid.unwrap();
                assert_eq!(
                    saved.x_mode,
                    if x == "auto" {
                        ColorMode::Auto
                    } else {
                        ColorMode::Manual
                    }
                );
                assert_eq!(
                    saved.y_mode,
                    if y == "auto" {
                        ColorMode::Auto
                    } else {
                        ColorMode::Manual
                    }
                );
                let resolved = source
                    .axes
                    .resolve_colors(source.resolve_appearance(BaseTheme::Light));
                assert_eq!(
                    resolved.grid_x,
                    if grid == "auto" && x == "manual" {
                        [0, 38, 255]
                    } else {
                        [153, 51, 102]
                    }
                );
                assert_eq!(
                    resolved.grid_y,
                    if grid == "auto" && y == "manual" {
                        [64, 128, 191]
                    } else {
                        [153, 51, 102]
                    }
                );
                assert_eq!(resolved.grid_alpha, 0.4);
                let reopened =
                    decode_matlab_figure(&encode_matlab_figure(&source).unwrap()).unwrap();
                assert_eq!(reopened.colors, source.colors);
                let reopened_colors = reopened
                    .axes
                    .resolve_colors(reopened.resolve_appearance(BaseTheme::Light));
                assert_eq!(
                    (
                        reopened_colors.grid_x,
                        reopened_colors.grid_y,
                        reopened_colors.grid_alpha
                    ),
                    (resolved.grid_x, resolved.grid_y, resolved.grid_alpha)
                );
                let native = crate::files::decode_native_figure(
                    &crate::files::encode_native_figure(&source).unwrap(),
                )
                .unwrap();
                assert!(source.same_metadata(&native));
                let mut current = source.clone();
                for _ in 0..2 {
                    let script = crate::files::matlab_plot_script(
                        &current,
                        &std::sync::atomic::AtomicBool::new(false),
                    )
                    .unwrap();
                    let mut engine = crate::Engine::default();
                    engine.execute(&script).unwrap();
                    current = engine.figure.unwrap();
                    assert_eq!(current.colors, source.colors);
                    let actual = current
                        .axes
                        .resolve_colors(current.resolve_appearance(BaseTheme::Light));
                    assert_eq!(
                        (actual.grid_x, actual.grid_y, actual.grid_alpha),
                        (resolved.grid_x, resolved.grid_y, resolved.grid_alpha)
                    );
                }
            }
        }
    }
    for alpha in [0.15, 0.4] {
        let result = decode_matlab_figure(&projection_fields(
            num(&[1.; 3]),
            vec![
                ("GridColor", num(&[0.6, 0.2, 0.4])),
                ("GridAlpha", num(&[alpha])),
                ("XColorMode", mat::text("auto")),
                ("YColorMode", mat::text("auto")),
                ("GridColorMode", mat::text("auto")),
                ("GridAlphaMode", mat::text("auto")),
            ],
        ));
        assert_eq!(result.is_ok(), alpha == 0.15);
    }
}

#[test]
fn modern_ruler_without_grid_rejects_public_script_atomically_but_legacy_replays() {
    use std::sync::atomic::AtomicBool;
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("existing_plot.m");
    let cancel = AtomicBool::new(false);
    let reason = "Axes ruler RGB on a modern figure needs explicit grid state for script reconstruction; use .mrfig";
    let mut engine = crate::Engine::default();
    engine
        .execute("plot([-0 1],[2 3]);xlabel('Time');ylabel('Value');")
        .unwrap();
    for x in [false, true] {
        let mut source = engine.figure.clone().unwrap();
        let rgb = [-0., 0.25, 0.75];
        source.colors = Some(crate::plot::AxesColors {
            x: x.then_some(rgb),
            y: (!x).then_some(rgb),
            ..Default::default()
        });
        assert!(source.appearance.is_some());
        let snapshot = source.clone();
        let native = crate::files::encode_native_figure(&source).unwrap();
        std::fs::write(&destination, b"existing destination remains intact").unwrap();
        assert_eq!(
            crate::files::matlab_plot_script(&source, &cancel).unwrap_err(),
            reason
        );
        assert_eq!(
            crate::files::write_matlab_plot_script_with_cancel(&destination, &source, &cancel)
                .unwrap_err(),
            reason
        );
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"existing destination remains intact"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert!(source.same_snapshot(&snapshot));
        assert_eq!(crate::files::encode_native_figure(&source).unwrap(), native);
        assert!(
            source.series[0]
                .points
                .same_storage(&engine.figure.as_ref().unwrap().series[0].points)
        );
        // The supported legacy RGB projection remains writable and executable.
        source.appearance = None;
        let legacy = source.clone();
        crate::files::write_matlab_plot_script_with_cancel(&destination, &source, &cancel).unwrap();
        let script = std::fs::read_to_string(&destination).unwrap();
        let mut replay = crate::Engine::default();
        replay.execute(&script).unwrap();
        let reopened = replay.figure.unwrap();
        let expected = source
            .axes
            .resolve_colors(source.resolve_appearance(crate::plot::BaseTheme::Light));
        let actual = reopened
            .axes
            .resolve_colors(reopened.resolve_appearance(crate::plot::BaseTheme::Light));
        assert_eq!(
            (
                actual.x,
                actual.y,
                actual.grid_x,
                actual.grid_y,
                actual.grid_alpha
            ),
            (
                expected.x,
                expected.y,
                expected.grid_x,
                expected.grid_y,
                expected.grid_alpha
            )
        );
        for (a, b) in reopened.series[0]
            .points
            .iter()
            .zip(source.series[0].points.iter())
        {
            assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));
        }
        assert!(source.same_snapshot(&legacy));
    }
}
