//! The plots of the neural-network apps. They show what the app's script drew
//! into its figures: the same curves in the same order, colours, line styles
//! and texts.
use crate::response_plot;
use eframe::egui;
use matrust::plot::{AxisTransform, Figure, LinePattern, MarkerShape, PlotKind, Series};

/// Smallest height of a plot; more plots than fit scroll.
const LEAST_HEIGHT: f32 = 160.;
/// Smallest size of a number inside a map cell.
const LEAST_NUMBER: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Line(LinePattern),
    Points(MarkerShape),
    /// Separate lines from zero with a dot at the value.
    Stems,
    /// Filled areas: the bars of a histogram, the cells of a map.
    Areas,
}
#[derive(Clone, Debug)]
pub(crate) struct Curve {
    pub label: String,
    pub kind: Kind,
    /// The colour the engine gave the curve in the figure.
    pub color: [u8; 3],
    /// One piece per unbroken line, one per area, else a single one.
    pub pieces: Vec<Vec<[f64; 2]>>,
    /// How much of the accent fills the cell of a map, from 0 to 1.
    pub shade: f32,
}
/// A number in a cell of a map.
#[derive(Clone, Debug)]
pub(crate) struct Note {
    pub at: [f64; 2],
    pub text: String,
    /// Width of the cell around it, in axis units.
    pub room: f64,
    pub shade: f32,
}
#[derive(Clone, Debug)]
pub(crate) struct Chart {
    pub title: String,
    pub x: String,
    pub y: String,
    pub curves: Vec<Curve>,
    pub notes: Vec<Note>,
    /// A map of neurons: a picture whose axes would only count rows.
    pub map: bool,
}
/// A curve that a click on its name in the legend has hidden: the view, the
/// chart in it and the name.
pub(crate) type Hidden = (usize, usize, String);

fn axis_label(label: &str, scale: matrust::plot::AxisScale) -> String {
    if scale == matrust::plot::AxisScale::Linear {
        label.into()
    } else {
        format!("log10({label})")
    }
}

/// The charts of one figure, in the order in which the script drew them.
pub(super) fn read(figure: &Figure) -> Vec<Chart> {
    // The figure lists the axes that were drawn last first.
    let mut axes: Vec<_> = figure.all_axes().map(|(_, axes)| axes).collect();
    axes.sort_by_key(|axes| axes.identity.creation_order());
    axes.into_iter()
        .map(|axes| {
            let map = axes
                .series
                .iter()
                .any(|s| s.label == "Neuron" && s.kind == PlotKind::Patch);
            let scales = [axes.xscale, axes.yscale].map(|scale| AxisTransform {
                scale,
                negative: false,
            });
            let mut curves: Vec<_> = axes.series.iter().map(|s| curve(s, scales)).collect();
            spread_distances(&mut curves);
            let notes = axes
                .extras
                .texts
                .iter()
                .map(|text| {
                    let at = [text.position[0], text.position[1]];
                    let (room, shade) = cell_at(&curves, at);
                    Note {
                        at,
                        text: text.string.clone(),
                        room,
                        shade,
                    }
                })
                .collect();
            let mut title = axes.title.clone();
            if let Some(width) = bar_width(&curves).filter(|_| !map) {
                title += &format!(", each {} wide", super::short(width));
            }
            Chart {
                title,
                x: axis_label(&axes.xlabel, axes.xscale),
                y: axis_label(&axes.ylabel, axes.yscale),
                curves,
                notes,
                map,
            }
        })
        .collect()
}

fn curve(series: &Series, scales: [AxisTransform; 2]) -> Curve {
    let points = series.display_points_axes(2000, scales);
    let (kind, pieces) = match series.kind {
        PlotKind::Patch => (
            Kind::Areas,
            areas(
                &points,
                series.patch.map_or(4, |patch| patch.vertices_per_face()),
            ),
        ),
        // Three points per stem: the base, the value and a gap.
        PlotKind::Stem => (
            Kind::Stems,
            vec![
                points
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|stem| stem[1])
                    .collect(),
            ],
        ),
        PlotKind::Scatter => (Kind::Points(series.effective_marker()), vec![points]),
        _ if series.pattern == LinePattern::None => {
            (Kind::Points(series.effective_marker()), vec![points])
        }
        _ => (
            Kind::Line(series.pattern),
            points
                .split(|p| !(p[0].is_finite() && p[1].is_finite()))
                .filter(|piece| !piece.is_empty())
                .map(<[_]>::to_vec)
                .collect(),
        ),
    };
    // The figures code a distance as [1-a, 1-a, 0] and a weight as
    // [min(2a, 1), max(2a-1, 0), 0]. The map shows both by the strength of the
    // accent, pale for a small value.
    let [r, g, b] = series.color.map(|c| f32::from(c) / 255.);
    let shade = if series.label == "Distance" {
        0.15 + 0.8 * (1. - r)
    } else if b == 0. {
        0.15 + 0.8 * (r + g) / 2.
    } else {
        0.2
    };
    Curve {
        label: series.label.clone(),
        kind,
        color: series.color,
        pieces,
        shade,
    }
}

/// The distances of a trained map lie close together. The nearest neighbours
/// get the palest link and the farthest ones the darkest.
fn spread_distances(curves: &mut [Curve]) {
    let distances = || curves.iter().filter(|c| c.label == "Distance");
    let least = distances().map(|c| c.shade).fold(f32::INFINITY, f32::min);
    let most = distances().map(|c| c.shade).fold(0., f32::max);
    if most > least {
        for curve in curves.iter_mut().filter(|c| c.label == "Distance") {
            curve.shade = 0.1 + 0.85 * (curve.shade - least) / (most - least);
        }
    }
}

/// The faces of a patch. The maps come as triangles around one corner of each
/// cell; they are put together again, so a cell has no lines inside.
fn areas(points: &[[f64; 2]], corners: usize) -> Vec<Vec<[f64; 2]>> {
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    for face in points.chunks_exact(corners) {
        match out.last_mut() {
            Some(cell) if corners == 3 && cell[0] == face[0] && cell.last() == Some(&face[1]) => {
                cell.push(face[2]);
            }
            _ => out.push(face.to_vec()),
        }
    }
    out
}

/// Width and shade of the smallest cell around a point; no width outside.
fn cell_at(curves: &[Curve], at: [f64; 2]) -> (f64, f32) {
    curves
        .iter()
        .filter(|curve| curve.kind == Kind::Areas)
        .flat_map(|curve| curve.pieces.iter().map(move |piece| (piece, curve.shade)))
        .filter_map(|(cell, shade)| {
            let bounds = |axis: usize| {
                cell.iter()
                    .map(|p| p[axis])
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                        (lo.min(v), hi.max(v))
                    })
            };
            let (x, y) = (bounds(0), bounds(1));
            (x.0 <= at[0] && at[0] <= x.1 && y.0 <= at[1] && at[1] <= y.1)
                .then_some((x.1 - x.0, shade))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap_or((0., 0.))
}

/// The width of the bars, if the areas are the bars of a histogram.
fn bar_width(curves: &[Curve]) -> Option<f64> {
    let bars = curves.iter().find(|curve| curve.kind == Kind::Areas)?;
    let bar = bars.pieces.first()?;
    (bar.len() == 4).then(|| (bar[1][0] - bar[0][0]).abs())
}

/// The names in the legend, each once. One name alone says nothing that the
/// title does not say, and a map explains itself.
pub(crate) fn legend_names(chart: &Chart) -> Vec<&Curve> {
    let mut out: Vec<&Curve> = Vec::new();
    for curve in &chart.curves {
        if !curve.label.is_empty() && out.iter().all(|c| c.label != curve.label) {
            out.push(curve);
        }
    }
    if chart.map || out.len() < 2 {
        out.clear();
    }
    out
}

/// Relative luminance of the WCAG definition.
fn luminance(color: egui::Color32) -> f32 {
    let rgb = egui::Rgba::from(color);
    0.2126 * rgb.r() + 0.7152 * rgb.g() + 0.0722 * rgb.b()
}
fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}
/// Black or white, whichever reads better on an opaque fill.
pub(super) fn ink_on(fill: egui::Color32) -> egui::Color32 {
    if contrast(fill, egui::Color32::BLACK) >= contrast(fill, egui::Color32::WHITE) {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    }
}
/// The engine's colour, made for white paper. On a dark plot it moves towards
/// the colour of the text until it stands out: black would be invisible.
pub(crate) fn visible(ui: &egui::Ui, [r, g, b]: [u8; 3]) -> egui::Color32 {
    let color = egui::Color32::from_rgb(r, g, b);
    if !ui.visuals().dark_mode {
        return color;
    }
    let p = crate::tokens::palette(ui.ctx());
    (0..=10)
        .map(|step| color.lerp_to_gamma(p.text, step as f32 / 10.))
        .find(|c| contrast(*c, p.surface) >= 3.)
        .unwrap_or(p.text)
}

/// Columns and rows for `count` charts. Curves stand under each other, as
/// their time axes belong together; maps take the arrangement that shows them
/// largest.
fn arrangement(count: usize, maps: bool, area: egui::Vec2) -> (usize, usize) {
    let side =
        |columns: usize| (area.x / columns as f32).min(area.y / count.div_ceil(columns) as f32);
    let columns = if maps {
        (1..=count.max(1)).fold(1, |best, columns| {
            if side(columns) > side(best) + 1. {
                columns
            } else {
                best
            }
        })
    } else {
        1
    };
    (columns, count.div_ceil(columns))
}

/// All charts of a view. `run` is the training they come from: after another
/// one, a moved or zoomed plot starts whole again.
pub(super) fn show(
    ui: &mut egui::Ui,
    charts: &[Chart],
    view: usize,
    run: u64,
    hidden: &mut Vec<Hidden>,
) {
    let area = ui.available_size();
    let (columns, rows) = arrangement(charts.len(), charts.iter().any(|c| c.map), area);
    // A wrapped row is as tall as a control even if it holds only text.
    let title = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(ui.spacing().interact_size.y)
        + 2. * ui.spacing().item_spacing.y;
    let height = (area.y / rows.max(1) as f32 - title)
        .floor()
        .max(LEAST_HEIGHT);
    for (row, charts) in charts.chunks(columns).enumerate() {
        ui.columns(columns, |cells| {
            for (column, (ui, chart)) in cells.iter_mut().zip(charts).enumerate() {
                let index = row * columns + column;
                title_ui(ui, chart, (view, index), hidden);
                if !chart.curves.is_empty() {
                    chart_ui(ui, chart, (view, index), run, height, hidden);
                }
            }
        });
    }
}

/// The title and, on the same line, the legend: there it never covers a curve.
/// A click on a name hides its curves.
fn title_ui(ui: &mut egui::Ui, chart: &Chart, at: (usize, usize), hidden: &mut Vec<Hidden>) {
    let p = crate::tokens::palette(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(&chart.title);
        ui.spacing_mut().item_spacing.x = crate::tokens::L;
        for curve in legend_names(chart) {
            let key = (at.0, at.1, curve.label.clone());
            let on = !hidden.contains(&key);
            let ink = if on { p.text } else { p.text_muted };
            let text = ui.painter().layout_no_wrap(
                curve.label.clone(),
                egui::FontId::proportional(crate::tokens::BODY),
                ink,
            );
            let picture = egui::vec2(20., text.size().y);
            let size = egui::vec2(picture.x + crate::tokens::XS + text.size().x, picture.y);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
            let color = visible(ui, curve.color).gamma_multiply(if on { 1. } else { 0.3 });
            sample(
                ui.painter(),
                egui::Rect::from_min_size(rect.min, picture),
                curve.kind,
                color,
            );
            let left = rect.right() - text.size().x;
            ui.painter().galley(egui::pos2(left, rect.top()), text, ink);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Checkbox,
                    true,
                    on,
                    curve.label.as_str(),
                )
            });
            if response
                .on_hover_text(if on { "Click to hide" } else { "Click to show" })
                .clicked()
            {
                if on {
                    hidden.push(key);
                } else {
                    hidden.retain(|h| *h != key);
                }
            }
        }
    });
}

/// The picture of a curve in the legend.
fn sample(painter: &egui::Painter, rect: egui::Rect, kind: Kind, color: egui::Color32) {
    let stroke = egui::Stroke::new(LINE, color);
    let ends = [rect.left_center(), rect.right_center()];
    match kind {
        Kind::Line(LinePattern::Solid) => {
            painter.line_segment(ends, stroke);
        }
        Kind::Line(_) => {
            painter.extend(egui::Shape::dashed_line(&ends, stroke, 4., 3.));
        }
        Kind::Stems => {
            let top = egui::pos2(rect.center().x, rect.top() + 4.);
            painter.line_segment([top, egui::pos2(top.x, rect.bottom() - 2.)], stroke);
            painter.circle_filled(top, STEM_DOT, color);
        }
        Kind::Points(MarkerShape::Point) => {
            painter.circle_filled(rect.center(), STEM_DOT, color);
        }
        Kind::Points(MarkerShape::Plus | MarkerShape::Cross | MarkerShape::Asterisk) => {
            let c = rect.center();
            painter.hline(c.x - MARKER..=c.x + MARKER, c.y, stroke);
            painter.vline(c.x, c.y - MARKER..=c.y + MARKER, stroke);
        }
        Kind::Points(_) => {
            painter.circle_stroke(rect.center(), MARKER, stroke);
        }
        Kind::Areas => {
            let square = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(10.));
            painter.rect_filled(square, 0., color);
        }
    }
}
const LINE: f32 = 1.5;
const MARKER: f32 = 3.5;
const STEM_DOT: f32 = 2.5;

fn chart_ui(
    ui: &mut egui::Ui,
    chart: &Chart,
    (view, index): (usize, usize),
    run: u64,
    height: f32,
    hidden: &[Hidden],
) {
    let p = crate::tokens::palette(ui.ctx());
    let shown: Vec<_> = chart
        .curves
        .iter()
        .filter(|c| !hidden.contains(&(view, index, c.label.clone())))
        .map(|c| (c, visible(ui, c.color)))
        .collect();
    let id = format!("neural_{view}_{index}");
    let run = run.to_string();
    let frame = response_plot::Chart {
        id: &id,
        view: &run,
        height,
        x_label: &chart.x,
        y_label: &chart.y,
        x_range: [0.; 2],
        y_axis: response_plot::YAxis::Data,
    };
    response_plot::show(
        ui,
        &frame,
        |plot| {
            let plot = plot.show_background(true);
            if chart.map {
                plot.data_aspect(1.)
                    .show_axes(false)
                    .show_grid(false)
                    .show_crosshair(false)
                    .show_x(false)
                    .show_y(false)
            } else {
                response_plot::close_numbers(plot, &chart.x, &chart.y)
            }
        },
        move |plot| {
            for (curve, color) in shown {
                draw(plot, chart.map, curve, color, p);
            }
            let scale = plot.transform().dpos_dvalue_x().abs();
            for note in &chart.notes {
                // Two thirds of a digit's height is its width.
                let room = (note.room * scale) as f32 / note.text.chars().count().max(2) as f32;
                let size = (room * 1.4).clamp(LEAST_NUMBER, crate::tokens::BODY);
                plot.text(
                    egui_plot::Text::new(
                        "",
                        egui_plot::PlotPoint::new(note.at[0], note.at[1]),
                        egui::RichText::new(&note.text).size(size),
                    )
                    .color(ink_on(fill(p, note.shade)))
                    .allow_hover(false),
                );
            }
        },
    );
}

/// The colour of a map cell: opaque, so nothing shines through.
fn fill(p: &crate::tokens::Palette, shade: f32) -> egui::Color32 {
    p.surface.lerp_to_gamma(p.accent, shade)
}

fn draw(
    plot: &mut egui_plot::PlotUi<'_>,
    map: bool,
    curve: &Curve,
    color: egui::Color32,
    p: &crate::tokens::Palette,
) {
    match curve.kind {
        Kind::Areas => {
            for area in &curve.pieces {
                // Neighbouring bars have a hair of the background between them.
                let (fill, stroke) = if map {
                    (fill(p, curve.shade), egui::Stroke::NONE)
                } else {
                    (color, egui::Stroke::new(1., p.surface))
                };
                plot.polygon(
                    egui_plot::Polygon::new(&curve.label, area.clone())
                        .fill_color(fill)
                        .stroke(stroke)
                        .allow_hover(!map),
                );
            }
        }
        Kind::Stems => {
            for points in &curve.pieces {
                response_plot::strong_stems(plot, &curve.label, color, points.clone());
            }
        }
        Kind::Points(shape) => {
            for points in &curve.pieces {
                let many = points.len() > 200;
                let marker = match shape {
                    MarkerShape::Plus => egui_plot::MarkerShape::Plus,
                    MarkerShape::Cross => egui_plot::MarkerShape::Cross,
                    _ => egui_plot::MarkerShape::Circle,
                };
                plot.points(
                    egui_plot::Points::new(&curve.label, points.clone())
                        .shape(marker)
                        .filled(shape == MarkerShape::Point)
                        .radius(if many { 2.5 } else { MARKER })
                        .color(color),
                );
            }
        }
        Kind::Line(pattern) => {
            // The outlines and links of a map are not curves.
            let (color, width) = if map {
                (p.text_muted, 1.)
            } else {
                (color, LINE)
            };
            for piece in &curve.pieces {
                plot.line(
                    egui_plot::Line::new(&curve.label, piece.clone())
                        .color(color)
                        .width(width)
                        .allow_hover(!map)
                        .style(match pattern {
                            LinePattern::Solid => egui_plot::LineStyle::Solid,
                            LinePattern::Dotted => egui_plot::LineStyle::dotted_dense(),
                            _ => egui_plot::LineStyle::dashed_dense(),
                        }),
                );
            }
        }
    }
}
