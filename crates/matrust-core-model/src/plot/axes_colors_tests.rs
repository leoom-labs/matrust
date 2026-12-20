use super::*;
use crate::files;

#[test]
fn independent_grid_mode_table_and_alpha_keep_original_values() {
    for x_mode in [ColorMode::Auto, ColorMode::Manual] {
        for y_mode in [ColorMode::Auto, ColorMode::Manual] {
            for color_mode in [ColorMode::Auto, ColorMode::Manual] {
                for (alpha, alpha_mode) in [
                    (0., ColorMode::Manual),
                    (0.4, ColorMode::Manual),
                    (1., ColorMode::Manual),
                    (0.15, ColorMode::Auto),
                ] {
                    let grid = AxesGridStyle {
                        color: [0.2, 0.4, 0.6],
                        alpha,
                        x_mode,
                        y_mode,
                        color_mode,
                        alpha_mode,
                    };
                    let mut figure = Figure::default();
                    figure.axes.colors = Some(AxesColors {
                        x: Some([1., 0., 0.]),
                        y: Some([0., 0., 1.]),
                        grid: Some(grid),
                        ..Default::default()
                    });
                    figure
                        .add(vec![Series::new(vec![[0., 1.]], PlotKind::Line)])
                        .unwrap();
                    let resolved = figure
                        .axes
                        .resolve_colors(figure.resolve_appearance(BaseTheme::Dark));
                    assert_eq!(
                        resolved.grid_x,
                        if color_mode == ColorMode::Auto && x_mode == ColorMode::Manual {
                            [255, 0, 0]
                        } else {
                            [51, 102, 153]
                        }
                    );
                    assert_eq!(
                        resolved.grid_y,
                        if color_mode == ColorMode::Auto && y_mode == ColorMode::Manual {
                            [0, 0, 255]
                        } else {
                            [51, 102, 153]
                        }
                    );
                    assert_eq!(resolved.grid_alpha.to_bits(), alpha.to_bits());
                    let native =
                        files::decode_native_figure(&files::encode_native_figure(&figure).unwrap())
                            .unwrap();
                    assert_eq!(native.colors, figure.colors);
                }
            }
        }
    }
}

#[test]
fn ruler_rgb_falls_back_only_for_its_label_independently_of_grid_mode() {
    for direction in 0..2 {
        for mode in [ColorMode::Auto, ColorMode::Manual] {
            for host in [BaseTheme::Light, BaseTheme::Dark] {
                let mut figure = Figure::default();
                figure
                    .add(vec![Series::new(vec![[-0., 1.], [2., 3.]], PlotKind::Line)])
                    .unwrap();
                let mut colors = AxesColors::default();
                let supplied = [-0., 0.25, 0.75];
                if direction == 0 {
                    colors.x = Some(supplied);
                } else {
                    colors.y = Some(supplied);
                }
                let mut grid =
                    AxesGridStyle::from_appearance(figure.resolve_appearance(host), true);
                if direction == 0 {
                    grid.x_mode = mode;
                } else {
                    grid.y_mode = mode;
                }
                colors.grid = Some(grid);
                figure.colors = Some(colors);
                let original = figure.clone();
                let appearance = figure.resolve_appearance(host);
                let resolved = figure.resolve_colors(appearance);
                assert_eq!([resolved.xlabel, resolved.ylabel][direction], [0, 64, 191]);
                assert_eq!(
                    [resolved.xlabel, resolved.ylabel][1 - direction],
                    appearance.text
                );
                assert_eq!(figure.colors, original.colors);
                assert_eq!(
                    figure
                        .colors
                        .unwrap()
                        .x
                        .or(figure.colors.unwrap().y)
                        .unwrap()[0]
                        .to_bits(),
                    (-0.0_f64).to_bits()
                );
                let reopened =
                    files::decode_native_figure(&files::encode_native_figure(&figure).unwrap())
                        .unwrap();
                assert_eq!(reopened.colors, figure.colors);
                assert_eq!(
                    [
                        reopened.resolve_colors(appearance).xlabel,
                        reopened.resolve_colors(appearance).ylabel
                    ][direction],
                    [0, 64, 191]
                );
                if direction == 0 {
                    figure.colors.as_mut().unwrap().xlabel = Some([0., 1., 0.]);
                } else {
                    figure.colors.as_mut().unwrap().ylabel = Some([0., 1., 0.]);
                }
                let resolved = figure.resolve_colors(appearance);
                assert_eq!([resolved.xlabel, resolved.ylabel][direction], [0, 255, 0]);
                assert_eq!([resolved.x, resolved.y][direction], [0, 64, 191]);
                assert!(
                    figure.series[0]
                        .points
                        .same_storage(&original.series[0].points)
                );
            }
        }
    }
}
