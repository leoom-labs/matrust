//! Bounded legend rows use series metadata, never the original sample buffers.
use super::{StyledPoints, native_marker};
use crate::theme::ThemedScrollArea;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use egui_plot::{PlotBounds, PlotItem, PlotPoint, PlotPoints, PlotTransform, Points};
use matrust::plot::{Axes, LinePattern, PlotKind, Series};
use std::borrow::Cow;

#[derive(Default)]
pub(super) struct Response {
    pub visibility: Option<Vec<bool>>,
    pub hovered: Option<egui::Id>,
    pub rect: Option<Rect>,
}

#[derive(Clone, Default)]
struct KeyboardFocus {
    entry: Option<(usize, matrust::plot::WeakSeriesPoints)>,
    suspended: bool,
}

// Explicitly release state owned by a retired detached plot generation.
pub(super) fn forget(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|d| {
        d.remove::<KeyboardFocus>(id.with("legend_keyboard_focus"));
        d.remove::<f32>(id.with("legend_offset"));
        if let Some(scroll) = d.get_temp::<egui::Id>(id.with("legend_scroll_id")) {
            d.remove::<egui::scroll_area::State>(scroll);
        }
        d.remove::<egui::Id>(id.with("legend_scroll_id"));
    });
}

#[cfg(test)]
pub(super) fn show(ui: &mut egui::Ui, axes: &Axes, frame: Rect, id: egui::Id) -> Response {
    show_placed(
        ui,
        axes,
        frame,
        id,
        None,
        axes.legend_location.fixed_anchor(),
        matrust::plot::ResolvedAppearance::default(),
    )
}

fn legend_grid(axes: &Axes, count: usize) -> (usize, usize) {
    let columns = if let Some(n) = axes.extras.legend_num_columns {
        n.min(count).max(1)
    } else if axes.extras.legend_orientation == matrust::plot::LegendOrientation::Horizontal {
        count.max(1)
    } else {
        1
    };
    (columns, count.div_ceil(columns))
}

fn legend_font(ui: &egui::Ui, axes: &Axes) -> egui::FontId {
    let mut font = crate::theme::figure_body(ui.ctx());
    font.size = axes.extras.legend_style.font_size_pixels(font.size);
    font
}

fn legend_row_height(ui: &egui::Ui, axes: &Axes) -> f32 {
    let font = legend_font(ui, axes);
    let line_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    24_f32.max(line_height + 4.)
}

fn title_height(axes: &Axes) -> f32 {
    axes.extras
        .legend_title
        .as_ref()
        .filter(|t| t.visible && !t.string.is_empty())
        .map_or(0., |t| {
            (t.font_size * 4. / 3.) as f32 * 1.3 * t.string.lines().count().max(1) as f32 + 4.
        })
}

/// Room for the sample line in front of a label, and the gap behind it.
const ICON_WIDTH: f32 = 38.;
const ICON_GAP: f32 = 4.;
/// Above this many entries the labels are not measured: such a legend scrolls
/// and takes the widest column.
const MEASURED_ENTRIES: usize = 64;

/// Width of one column: the longest entry (or the title), never more than the
/// room the axes can give to a legend.
fn column_width(
    ui: &egui::Ui,
    axes: &Axes,
    entries: &[(usize, Cow<'_, Series>)],
    columns: usize,
    available: f32,
    outside: bool,
) -> f32 {
    let widest = (available * if outside { 1. } else { 0.65 }).clamp(100., 240.);
    if entries.len() > MEASURED_ENTRIES {
        return widest;
    }
    let inset = 4. + 2. * ui.visuals().window_stroke().width;
    let measure = |text: &str, interpreter, font, emphasis| {
        let job = super::super::graphics_overlay::markup_job_styled(
            text,
            interpreter,
            font,
            Color32::BLACK,
            emphasis,
        );
        ui.painter().layout_job(job).size().x
    };
    let emphasis = super::super::graphics_overlay::TextEmphasis::from(axes.extras.legend_style);
    let label = entries
        .iter()
        .map(|(_, series)| {
            measure(
                &series.label,
                axes.extras.legend_interpreter,
                legend_font(ui, axes),
                emphasis,
            )
        })
        .fold(0., f32::max);
    // The last term keeps the text clear of the border on the right.
    let mut width = ICON_WIDTH + ICON_GAP + label.ceil() + 6. + inset;
    if title_height(axes) > 0.
        && let Some(title) = &axes.extras.legend_title
    {
        let title = measure(
            &title.string,
            title.interpreter,
            egui::FontId::proportional((title.font_size * 4. / 3.) as f32),
            super::super::graphics_overlay::TextEmphasis {
                bold: title.bold,
                italic: title.italic,
            },
        );
        width = width.max((title.ceil() + 8. + inset) / columns as f32);
    }
    width.min(widest)
}

pub(super) fn extent(ui: &egui::Ui, axes: &Axes, available: Rect, outside: bool) -> Option<Vec2> {
    let entries: Vec<_> = axes.legend_entries().collect();
    let count = entries.len();
    if !axes.legend || count == 0 || available.width() < 48. || available.height() < 32. {
        return None;
    }
    let (columns, total_rows) = legend_grid(axes, count);
    let row_height = legend_row_height(ui, axes);
    let title_height = title_height(axes);
    let pitch = row_height + 2.;
    let inset = 4. + 2. * ui.visuals().window_stroke().width;
    let max_height = if outside {
        available.height()
    } else {
        (available.height() * 0.5).max(row_height + inset)
    };
    let rows = (((max_height - inset - title_height + 2.) / pitch).floor() as usize)
        .max(1)
        .min(total_rows);
    let column = column_width(ui, axes, &entries, columns, available.width(), outside);
    Some(egui::vec2(
        (column * columns as f32).min(available.width()),
        rows as f32 * pitch - 2. + inset + title_height,
    ))
}

pub(super) fn show_placed(
    ui: &mut egui::Ui,
    axes: &Axes,
    frame: Rect,
    id: egui::Id,
    placement: Option<Rect>,
    location: matrust::plot::LegendLocation,
    appearance: matrust::plot::ResolvedAppearance,
) -> Response {
    let mut result = Response::default();
    let focus_key = id.with("legend_keyboard_focus");
    if !axes.legend {
        ui.ctx().data_mut(|d| d.remove::<KeyboardFocus>(focus_key));
        return result;
    }
    let entries: Vec<_> = axes.legend_entries().collect();
    let available = placement
        .unwrap_or_else(|| frame.shrink(4.))
        .intersect(ui.clip_rect());
    let minimum_height = if placement.is_some() {
        28. + 2. * ui.visuals().window_stroke().width
    } else {
        32.
    };
    if entries.is_empty() || available.width() < 48. || available.height() < minimum_height {
        ui.ctx().data_mut(|d| d.remove::<KeyboardFocus>(focus_key));
        return result;
    }
    let (columns, total_rows) = legend_grid(axes, entries.len());
    let row_height = legend_row_height(ui, axes);
    let title_height = title_height(axes);
    let inset = 4. + 2. * ui.visuals().window_stroke().width;
    // A legend of usual length shows all its names if the axes have the room;
    // a long one takes half the height and scrolls.
    let full = total_rows as f32 * (row_height + 2.) - 2. + inset + title_height;
    let max_height = if placement.is_some() || (total_rows <= 12 && full <= available.height()) {
        available.height()
    } else {
        (available.height() * 0.5).max(row_height + inset)
    };
    let shown_rows = (((max_height - inset - title_height + 2.) / (row_height + 2.)).floor()
        as usize)
        .max(1)
        .min(total_rows);
    let height = shown_rows as f32 * (row_height + 2.) - 2. + inset + title_height;
    // An outside legend was given exactly the room that `extent` asked for.
    let width = if placement.is_some() && columns > 1 {
        available.width()
    } else {
        let column = column_width(
            ui,
            axes,
            &entries,
            columns,
            available.width(),
            placement.is_some(),
        );
        // The scroll bar takes nothing from the names.
        let bar = if total_rows > shown_rows {
            crate::theme::scroll_style().allocated_width()
        } else {
            0.
        };
        (column * columns as f32 + bar)
            .min(240. * columns as f32)
            .min(available.width())
    };
    let border = if axes.extras.legend_box.is_on() {
        ui.visuals().window_stroke()
    } else {
        Stroke::NONE
    };
    let fill = if axes.extras.legend_box.is_on() {
        ui.visuals().extreme_bg_color
    } else {
        Color32::TRANSPARENT
    };
    // Explicit isolated capture mode drives the same input path as the user.
    let capture_id = egui::Id::new("legend_keyboard_capture");
    if ui.is_enabled()
        && entries.len() == 64
        && let Some(stage) = ui.ctx().data(|d| d.get_temp::<u8>(capture_id))
    {
        let next = match stage {
            0 => {
                ui.memory_mut(|m| m.request_focus(id.with(("legend_series", entries[0].0))));
                1
            }
            1 | 2 | 4 | 6 => {
                ui.input_mut(|i| {
                    i.events.push(egui::Event::Key {
                        key: if stage == 1 {
                            egui::Key::End
                        } else if stage == 4 {
                            egui::Key::Enter
                        } else {
                            egui::Key::Space
                        },
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                });
                stage + 1
            }
            3 if !entries[63].1.visible => 4,
            5 if entries[63].1.visible => 6,
            7 if !entries[63].1.visible
                && ui.memory(|m| m.has_focus(id.with(("legend_series", entries[63].0)))) =>
            {
                eprintln!(
                    "Legend keyboard capture: three toggles completed; last series hidden; focus retained."
                );
                8
            }
            _ => stage,
        };
        if next != stage {
            ui.ctx().data_mut(|d| d.insert_temp(capture_id, next));
        }
        if next < 8 {
            ui.ctx().request_repaint();
        }
    }
    let mut focus_state = ui
        .ctx()
        .data(|d| d.get_temp::<KeyboardFocus>(focus_key))
        .unwrap_or_default();
    let current_focus = ui.memory(|m| m.focused());
    let owner = focus_state
        .entry
        .as_ref()
        .map(|(index, _)| id.with(("legend_series", index)));
    let mut restore = None;
    if !ui.is_enabled() {
        if current_focus.is_none() || current_focus == owner {
            focus_state.suspended = focus_state.entry.is_some();
        } else {
            focus_state = KeyboardFocus::default();
        }
    } else if focus_state.suspended {
        if (current_focus.is_none() || current_focus == owner)
            && let Some((index, points)) = &focus_state.entry
        {
            restore = entries
                .iter()
                .position(|(i, s)| i == index && points.matches(&s.points));
            if let Some(row) = restore {
                ui.memory_mut(|m| m.request_focus(id.with(("legend_series", entries[row].0))));
            }
        }
        focus_state.suspended = false;
    }
    let focused = ui.memory(|m| m.focused()).and_then(|focus| {
        entries
            .iter()
            .position(|(index, _)| id.with(("legend_series", index)) == focus)
    });
    let mut target = restore;
    if ui.is_enabled()
        && let Some(focused) = focused
    {
        ui.input_mut(|input| {
            input.events.retain(|event| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && *modifiers == egui::Modifiers::NONE
                {
                    let current = target.unwrap_or(focused);
                    let next = match key {
                        egui::Key::ArrowUp => current.saturating_sub(1),
                        egui::Key::ArrowDown => (current + 1).min(entries.len() - 1),
                        egui::Key::Home => 0,
                        egui::Key::End => entries.len() - 1,
                        egui::Key::PageUp => current.saturating_sub(shown_rows),
                        egui::Key::PageDown => (current + shown_rows).min(entries.len() - 1),
                        _ => return true,
                    };
                    target = Some(next);
                    return false;
                }
                true
            })
        });
        if target.is_some() {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
    }
    let [horizontal, vertical] = location.alignment();
    let rect = Rect::from_min_size(
        egui::pos2(
            available.left() + (available.width() - width).max(0.) * horizontal as f32,
            available.top() + (available.height() - height).max(0.) * vertical as f32,
        ),
        egui::vec2(width, height),
    );
    result.rect = Some(rect);
    let mut legend = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("series_legend"))
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    legend.set_clip_rect(rect.intersect(ui.clip_rect()));
    legend.spacing_mut().item_spacing = egui::vec2(4., 2.);
    // Cover the entire legend background, including gaps between rows, so a
    // pointer gesture on it does not begin dragging the plot underneath.
    legend.interact(rect, id.with("legend_background"), Sense::click_and_drag());
    let mut clicked = None;
    let mut shapes = Vec::with_capacity(4);
    egui::Frame::new()
        .inner_margin(2)
        .fill(fill)
        .stroke(border)
        .corner_radius(3)
        .show(&mut legend, |ui| {
            ui.set_width((width - inset).max(1.));
            if title_height > 0. {
                let t = axes.extras.legend_title.as_ref().unwrap();
                let color = t.color.map_or_else(|| Color32::from_rgb(appearance.text[0], appearance.text[1], appearance.text[2]),
                    |rgb| Color32::from_rgb((rgb[0]*255.).round() as u8, (rgb[1]*255.).round() as u8, (rgb[2]*255.).round() as u8));
                let font = egui::FontId::proportional((t.font_size * 4. / 3.) as f32);
                let emphasis = super::super::graphics_overlay::TextEmphasis { bold: t.bold, italic: t.italic };
                let job = super::super::graphics_overlay::markup_job_styled(&t.string, t.interpreter, font, color, emphasis);
                let galley = ui.painter().layout_job(job);
                let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), title_height - 2.));
                let pos = egui::pos2(rect.center().x - galley.size().x/2., rect.top());
                if t.bold { super::super::graphics_overlay::paint_bold_copy(ui.painter(), pos, &galley, color); }
                ui.painter().galley(pos, galley, color);
            }
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(id.with("legend_scroll"))
                .scroll_bar_visibility(if total_rows > shown_rows {
                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible
                } else {
                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden
                })
                .max_height((height - inset - title_height).max(1.))
                .min_scrolled_height(0.)
                .auto_shrink([false, true]);
            if let Some(entry_idx) = target {
                let row = entry_idx / columns;
                let top = row as f32 * (row_height + 2.);
                let bottom = top + row_height;
                let offset = ui.ctx().data(|d| d.get_temp::<f32>(id.with("legend_offset"))).unwrap_or(0.);
                let viewport = height - inset;
                scroll = scroll.vertical_scroll_offset(if top < offset { top }
                    else if bottom > offset + viewport { bottom - viewport } else { offset });
            }
            let cell_width = ((width - inset - 4. * (columns.saturating_sub(1)) as f32) / columns as f32).max(24.);
            let output = scroll.show_rows_themed(ui, row_height, total_rows, |ui, range| {
                    for grid_row in range {
                        ui.horizontal(|ui| {
                            for col_idx in 0..columns {
                                let row = grid_row * columns + col_idx;
                                if row >= entries.len() {
                                    break;
                                }
                                let (index, series) = &entries[row];
                                let (index, series) = (*index, series.as_ref());
                                let w = if columns == 1 { ui.available_width() } else { cell_width };
                                let (_, rect) = ui.allocate_space(egui::vec2(w, row_height));
                        let response =
                            ui.interact(rect, id.with(("legend_series", index)), Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                ui.is_enabled(),
                                series.visible,
                                &series.label,
                            )
                        });
                        if target == Some(row) { response.request_focus(); }
                        if response.hovered() {
                            result.hovered = Some(egui::Id::new(("series", index)));
                        }
                        if response.clicked() {
                            response.request_focus();
                            clicked = Some(index);
                        }
                        if response.has_focus() {
                            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter {
                                vertical_arrows: true, ..Default::default()
                            }));
                        }
                        if response.hovered() || response.has_focus() {
                            ui.painter().rect_filled(
                                rect,
                                2.,
                                ui.visuals().widgets.hovered.bg_fill,
                            );
                            if response.has_focus() {
                                ui.painter().rect_stroke(
                                    rect,
                                    2.,
                                    ui.visuals().selection.stroke,
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                        let icon_width = ICON_WIDTH.min(rect.width() * 0.45);
                        let icon = Rect::from_min_max(
                            rect.min,
                            egui::pos2(rect.left() + icon_width, rect.bottom()),
                        );
                        draw_icon_in_appearance(ui, series, icon, &mut shapes, appearance);
                        let text_rect =
                            Rect::from_min_max(egui::pos2(icon.right() + ICON_GAP, rect.top()), rect.max);
                        let color = if series.visible {
                            ui.visuals().text_color()
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        let emphasis = super::super::graphics_overlay::TextEmphasis::from(
                            axes.extras.legend_style,
                        );
                        let mut job = super::super::graphics_overlay::markup_job_styled(
                            &series.label,
                            axes.extras.legend_interpreter,
                            legend_font(ui, axes),
                            color,
                            emphasis,
                        );
                        job.wrap.max_width = text_rect.width().max(1.);
                        job.wrap.max_rows = 1;
                        let galley = ui.painter().layout_job(job);
                        let pos = egui::pos2(
                            text_rect.left(),
                            text_rect.center().y - galley.size().y * 0.5,
                        );
                        if emphasis.bold {
                            super::super::graphics_overlay::paint_bold_copy(
                                ui.painter(),
                                pos,
                                &galley,
                                color,
                            );
                        }
                        ui.painter().galley(pos, galley, color);
                        response.on_hover_ui(|ui| {
                            ui.set_max_width(320.);
                            egui::ScrollArea::vertical()
                                .max_height(160.)
                                .show_themed(ui, |ui| {
                                    ui.label(&series.label);
                                });
                            ui.label("Click or Space/Enter to show/hide; Alt-click to isolate or restore all.");
                            ui.label("Up/Down, Home/End and Page Up/Down move through the legend.");
                            ui.label("Legend symbols are fitted to the row.");
                        });
                            }
                        });
                    }
                });
            ui.ctx().data_mut(|d| { d.insert_temp(id.with("legend_offset"),output.state.offset.y); d.insert_temp(id.with("legend_scroll_id"),output.id); });
        });
    if ui.is_enabled() {
        focus_state.entry = ui.memory(|m| m.focused()).and_then(|focus| {
            entries
                .iter()
                .find(|(index, _)| id.with(("legend_series", index)) == focus)
                .map(|(index, s)| (*index, s.points.downgrade()))
        });
    }
    ui.ctx().data_mut(|d| d.insert_temp(focus_key, focus_state));
    if let Some(index) = clicked {
        let mut visible = axes.legend_visibility();
        if ui.input(|i| i.modifiers.alt) {
            let isolated = entries.iter().all(|(i, s)| *i == index || !s.visible);
            for (i, _) in entries {
                visible[i] = isolated || i == index;
            }
        } else {
            visible[index] = !visible[index];
        }
        result.visibility = Some(visible);
    }
    result
}

#[cfg(test)]
fn draw_icon(ui: &egui::Ui, series: &Series, rect: Rect, shapes: &mut Vec<egui::Shape>) {
    draw_icon_in_appearance(
        ui,
        series,
        rect,
        shapes,
        matrust::plot::ResolvedAppearance::default(),
    );
}
fn draw_icon_in_appearance(
    ui: &egui::Ui,
    series: &Series,
    rect: Rect,
    shapes: &mut Vec<egui::Shape>,
    appearance: matrust::plot::ResolvedAppearance,
) {
    let rgb = appearance.series_color(series);
    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]).gamma_multiply(if series.visible {
        1.
    } else {
        0.35
    });
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let center = rect.center();
    let stroke = Stroke::new(series.stroke_width(1.7).min(3.), color);
    let left = rect.left() + 3.;
    let right = rect.right() - 3.;
    let mut marker = center;
    match series.kind {
        PlotKind::Bar | PlotKind::Patch => {
            painter.rect_filled(
                Rect::from_center_size(center, Vec2::new((rect.width() - 8.).max(1.), 10.)),
                0.,
                color,
            );
            if let Some(edge) = series.face_edge_color
                && series.pattern != LinePattern::None
            {
                let rect =
                    Rect::from_center_size(center, Vec2::new((rect.width() - 8.).max(1.), 10.));
                let edge = Color32::from_rgb(edge[0], edge[1], edge[2])
                    .gamma_multiply(if series.visible { 1. } else { 0.35 });
                let mut path = vec![
                    rect.left_top(),
                    rect.right_top(),
                    rect.right_bottom(),
                    rect.left_bottom(),
                    rect.left_top(),
                ];
                let mut budget = 200000.;
                super::face_edge_path(
                    &mut path,
                    Stroke::new(series.face_edge_width().min(3.), edge),
                    series.pattern,
                    &mut budget,
                    shapes,
                );
                painter.extend(shapes.drain(..));
            }
        }
        PlotKind::Scatter => {}
        _ if series.pattern == LinePattern::None => {}
        kind => {
            let (path, count) = match kind {
                PlotKind::Stairs => {
                    marker.y -= 3.;
                    (
                        [
                            Pos2::new(left, center.y + 3.),
                            Pos2::new(center.x, center.y + 3.),
                            marker,
                            Pos2::new(right, marker.y),
                        ],
                        4,
                    )
                }
                PlotKind::Stem => {
                    marker.y -= 3.;
                    painter.line_segment(
                        [
                            Pos2::new(left + 5., center.y + 7.),
                            Pos2::new(right - 5., center.y + 7.),
                        ],
                        stroke,
                    );
                    (
                        [Pos2::new(center.x, center.y + 7.), marker, marker, marker],
                        2,
                    )
                }
                _ => (
                    [
                        Pos2::new(left, center.y),
                        Pos2::new(right, center.y),
                        center,
                        center,
                    ],
                    2,
                ),
            };
            if series.pattern == LinePattern::Solid {
                painter.add(egui::Shape::line(path[..count].to_vec(), stroke));
            } else {
                let (dash, gap): (&[f32], &[f32]) = match series.pattern {
                    LinePattern::Dashed => (&[8.], &[5.]),
                    LinePattern::Dotted => (&[2.], &[4.]),
                    LinePattern::DashDot => (&[8., 2.], &[4., 4.]),
                    _ => unreachable!(),
                };
                painter.extend(egui::Shape::dashed_line_with_offset(
                    &path[..count],
                    stroke,
                    dash,
                    gap,
                    0.,
                ));
            }
        }
    }
    if series.kind == PlotKind::Scatter || series.markers {
        let point = [PlotPoint::new(0., 0.)];
        let transform = PlotTransform::new(
            Rect::from_center_size(marker, Vec2::splat(2.)),
            PlotBounds::from_min_max([-1., -1.], [1., 1.]),
            [false; 2],
        );
        let points = StyledPoints {
            points: Points::new("", PlotPoints::Borrowed(&point))
                .color(color)
                .filled(series.marker_is_filled())
                .shape(native_marker(series.effective_marker()))
                .radius(series.marker_radius().min(7.)),
            width: Some(series.stroke_width(1.).min(3.)),
        };
        shapes.clear();
        points.shapes(ui, &transform, shapes);
        painter.extend(shapes.drain(..));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::plot::MarkerShape;

    fn frame(
        ctx: &egui::Context,
        axes: &Axes,
        events: Vec<egui::Event>,
        modifiers: egui::Modifiers,
        enabled: bool,
    ) -> (egui::FullOutput, Response) {
        let mut result = Response::default();
        let output = crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 300.))),
                events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                    .chain(events)
                    .collect(),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    if !enabled {
                        ui.disable();
                    }
                    result = show(ui, axes, ui.max_rect(), egui::Id::new("legend_test"));
                });
            },
        );
        (output, result)
    }
    fn texts(output: &egui::FullOutput) -> Vec<&egui::epaint::TextShape> {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t),
                _ => None,
            })
            .collect()
    }
    fn click(
        ctx: &egui::Context,
        axes: &Axes,
        pos: Pos2,
        modifiers: egui::Modifiers,
        enabled: bool,
    ) -> Response {
        let mut result = Response::default();
        for pressed in [true, false] {
            result = frame(
                ctx,
                axes,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                    },
                ],
                modifiers,
                enabled,
            )
            .1;
        }
        result
    }
    #[test]
    fn native_legend_subset_order_and_click_resolve_original_series_identity() {
        let ctx = egui::Context::default();
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        for label in ["First", "Excluded", "Third"] {
            let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
            s.label = label.into();
            axes.series.push(s);
        }
        axes.legend_state = Some(matrust::plot::LegendState {
            identity: matrust::ObjectIdentity::default(),
            members: vec![
                axes.series[2].identity.clone(),
                axes.series[0].identity.clone(),
            ],
            auto_update: false,
        });
        let samples = axes.series[2].points.clone();
        for _ in 0..3 {
            frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        }
        let (output, response) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        let labels = texts(&output);
        assert!(!labels.iter().any(|t| t.galley.text() == "Excluded"));
        let third = labels.iter().find(|t| t.galley.text() == "Third").unwrap();
        let first = labels.iter().find(|t| t.galley.text() == "First").unwrap();
        assert!(third.pos.y < first.pos.y);
        let point = third.pos + third.galley.size() * 0.5;
        assert!(response.rect.unwrap().contains(point));
        assert_eq!(
            click(&ctx, &axes, point, egui::Modifiers::NONE, true).visibility,
            Some(vec![true, true, false])
        );
        assert!((samples).same_storage(&axes.series[2].points));
    }
    /// A legend with short names covered a third of the curves.
    #[test]
    fn a_legend_is_as_wide_as_its_longest_entry() {
        let width = |names: [&str; 2]| {
            let ctx = egui::Context::default();
            let mut axes = Axes {
                legend: true,
                ..Default::default()
            };
            for name in names {
                let mut series = Series::new(vec![[0., 1.]], PlotKind::Line);
                series.label = name.into();
                axes.series.push(series);
            }
            for _ in 0..3 {
                frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            }
            let (output, response) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            let rect = response.rect.unwrap();
            for text in texts(&output) {
                assert!(!text.galley.elided, "{} is cut", text.galley.text());
                assert!(rect.contains_rect(text.visual_bounding_rect()));
            }
            rect.width()
        };
        let (short, long) = (width(["a", "b"]), width(["Measured current", "Filtered"]));
        assert!(short < 80., "{short}");
        assert!(long > short + 60. && long < 220., "{short} {long}");
    }
    #[test]
    fn native_legend_locations_anchor_inside_view_and_remain_clickable() {
        use matrust::plot::LegendLocation;
        for location in LegendLocation::INSIDE {
            let ctx = egui::Context::default();
            let mut axes = Axes {
                legend: true,
                legend_location: location,
                ..Default::default()
            };
            let mut series = Series::new(vec![[0., 1.]], PlotKind::Line);
            series.label = "Signal".into();
            axes.series.push(series);
            for _ in 0..3 {
                frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            }
            let (output, response) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            let rect = response.rect.unwrap();
            assert!(
                Rect::from_min_max(Pos2::new(12., 12.), Pos2::new(388., 288.)).contains_rect(rect)
            );
            match location {
                LegendLocation::North | LegendLocation::Northeast | LegendLocation::Northwest => {
                    assert!((rect.top() - 12.).abs() < 0.1)
                }
                LegendLocation::South | LegendLocation::Southeast | LegendLocation::Southwest => {
                    assert!((rect.bottom() - 288.).abs() < 0.1)
                }
                _ => assert!((rect.center().y - 150.).abs() < 0.1),
            }
            match location {
                LegendLocation::West | LegendLocation::Northwest | LegendLocation::Southwest => {
                    assert!((rect.left() - 12.).abs() < 0.1)
                }
                LegendLocation::East | LegendLocation::Northeast | LegendLocation::Southeast => {
                    assert!((rect.right() - 388.).abs() < 0.1)
                }
                _ => assert!((rect.center().x - 200.).abs() < 0.1),
            }
            let label = texts(&output)
                .into_iter()
                .find(|t| t.galley.text() == "Signal")
                .unwrap();
            assert_eq!(
                click(
                    &ctx,
                    &axes,
                    label.pos + label.galley.size() * 0.5,
                    egui::Modifiers::NONE,
                    true
                )
                .visibility,
                Some(vec![false])
            );
        }
    }
    #[test]
    fn native_legend_duplicate_labels_alt_isolation_keyboard_and_disabled_controls() {
        let ctx = egui::Context::default();
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        for label in ["Duplicate", "Duplicate", ""] {
            let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
            s.label = label.into();
            axes.series.push(s);
        }
        let samples = axes.series[1].points.clone();
        let mut positions = Vec::new();
        for _ in 0..3 {
            let (out, _) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            positions = texts(&out)
                .iter()
                .map(|t| t.pos + t.galley.size() * 0.5)
                .collect();
        }
        assert_eq!(positions.len(), 2);
        let alt = egui::Modifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            click(&ctx, &axes, positions[1], alt, true).visibility,
            Some(vec![false, true, true])
        );
        axes.series[0].visible = false;
        assert_eq!(
            click(&ctx, &axes, positions[1], alt, true).visibility,
            Some(vec![true, true, true])
        );
        axes.series[0].visible = true;
        assert_eq!(
            click(&ctx, &axes, positions[1], egui::Modifiers::NONE, true).visibility,
            Some(vec![true, false, true])
        );
        axes.series[1].visible = false;
        let keyboard = frame(
            &ctx,
            &axes,
            vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            egui::Modifiers::NONE,
            true,
        )
        .1;
        assert_eq!(keyboard.visibility, Some(vec![true, true, true]));
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, false);
        assert!(
            click(&ctx, &axes, positions[0], egui::Modifiers::NONE, false)
                .visibility
                .is_none()
        );
        assert!((samples).same_storage(&axes.series[1].points));
    }
    #[test]
    fn a_legend_shows_all_names_and_scrolls_only_when_it_is_long() {
        for (count, scrolls) in [(6, false), (10, false), (20, true)] {
            let ctx = egui::Context::default();
            let mut axes = Axes {
                legend: true,
                ..Default::default()
            };
            for i in 0..count {
                let mut series = Series::new(vec![[0., 1.]], PlotKind::Line);
                series.label = format!("quadratic {i:02}");
                axes.series.push(series);
            }
            for _ in 0..3 {
                frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            }
            let (output, response) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            let names = texts(&output);
            for text in &names {
                assert!(!text.galley.elided, "{} is cut", text.galley.text());
            }
            assert_eq!(names.len() < count, scrolls, "{} of {count}", names.len());
            assert!(response.rect.unwrap().height() < if scrolls { 150. } else { 300. });
        }
    }
    #[test]
    fn native_legend_long_labels_are_bounded_virtualized_and_last_row_scrolls_into_view() {
        let ctx = egui::Context::default();
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        for i in 0..64 {
            let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
            s.label = format!("Series {i:02} {}", "\u{03bb}".repeat(1500));
            axes.series.push(s);
        }
        let mut rect = Rect::NOTHING;
        for _ in 0..3 {
            let (out, result) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            rect = result.rect.unwrap();
            assert!(rect.width() <= 240. && rect.height() <= 150.);
            let labels = texts(&out);
            assert!(!labels.is_empty() && labels.len() < 10);
            assert!(labels.iter().all(|t| t.galley.size().x < rect.width()));
            for clipped in &out.shapes {
                if let egui::Shape::Text(t) = &clipped.shape {
                    let bounds = Rect::from_min_size(t.pos, t.galley.size());
                    if clipped.clip_rect.intersect(bounds).is_positive() {
                        assert!(
                            clipped.clip_rect.expand(0.01).contains_rect(bounds),
                            "Initial legend row is clipped"
                        );
                    }
                }
                if let egui::Shape::Rect(r) = &clipped.shape
                    && clipped.clip_rect == rect
                    && r.stroke.width > 0.
                {
                    assert!(
                        rect.expand(0.01).contains_rect(r.rect),
                        "Legend border extends outside its clip"
                    );
                }
            }
        }
        frame(
            &ctx,
            &axes,
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0., -10000.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            egui::Modifiers::NONE,
            true,
        );
        let mut last = None;
        for _ in 0..60 {
            let (out, _) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            last = texts(&out)
                .into_iter()
                .find(|t| t.galley.text().starts_with("Series 63 "))
                .map(|t| t.pos + Vec2::new(20., t.galley.size().y * 0.5));
            if last.is_some() {
                break;
            }
        }
        let result = click(
            &ctx,
            &axes,
            last.expect("Last legend row unreachable"),
            egui::Modifiers::NONE,
            true,
        );
        let visible = result.visibility.unwrap();
        assert_eq!(visible.iter().filter(|v| **v).count(), 63);
        assert!(!visible[63]);
    }
    #[test]
    fn native_legend_symbol_previews_reuse_shapes_and_bound_large_sizes() {
        let ctx = egui::Context::default();
        let icon = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(38., 24.));
        for marker in MarkerShape::ALL {
            let mut series = Series::new(vec![], PlotKind::Scatter);
            series.marker_shape = Some(marker);
            series.marker_size = Some(100.);
            series.line_width = Some(50.);
            series.color = [255, 0, 0];
            let out = crate::headless::run(&ctx, Default::default(), |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    draw_icon(ui, &series, icon, &mut Vec::new());
                });
            });
            let glyphs: Vec<_> = out.shapes.iter().filter(|s| s.clip_rect == icon).collect();
            assert!(!glyphs.is_empty());
            assert!(
                glyphs
                    .iter()
                    .all(|s| icon.contains_rect(s.shape.visual_bounding_rect()))
            );
            match marker {
                MarkerShape::Circle | MarkerShape::Point => {
                    let egui::Shape::Circle(c) = &glyphs[0].shape else {
                        panic!("Expected circle")
                    };
                    assert_eq!(c.radius, 7.);
                    assert_eq!(c.stroke.width, 3.);
                    assert_eq!(c.fill == Color32::RED, marker == MarkerShape::Point);
                }
                MarkerShape::Plus | MarkerShape::Cross => assert_eq!(glyphs.len(), 2),
                MarkerShape::Asterisk => assert_eq!(glyphs.len(), 3),
                _ => assert!(matches!(&glyphs[0].shape,egui::Shape::Path(p) if p.closed)),
            }
        }
    }
    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }
    #[test]
    fn native_legend_keyboard_navigation_reveals_rows_and_keeps_series_identity() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("legend_test");
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        for index in 0..64 {
            let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
            s.label = match index {
                0 | 2 => "Duplicate".into(),
                1 => String::new(),
                _ => format!("Row {index:02}"),
            };
            axes.series.push(s);
        }
        let samples: Vec<_> = axes.series.iter().map(|s| s.points.clone()).collect();
        let mut pos = None;
        for _ in 0..3 {
            let (out, _) = frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
            pos = texts(&out)
                .iter()
                .find(|t| t.galley.text() == "Duplicate")
                .map(|t| t.pos + t.galley.size() * 0.5);
        }
        assert!(
            !click(&ctx, &axes, pos.unwrap(), egui::Modifiers::NONE, true)
                .visibility
                .unwrap()[0]
        );
        axes.series[0].visible = false;
        let press = |axes: &Axes, key| {
            frame(
                &ctx,
                axes,
                vec![key_event(key, true), key_event(key, false)],
                egui::Modifiers::NONE,
                true,
            )
        };
        for (key, index) in [
            (egui::Key::ArrowDown, 2usize),
            (egui::Key::ArrowUp, 0),
            (egui::Key::ArrowUp, 0),
            (egui::Key::End, 63),
            (egui::Key::ArrowDown, 63),
        ] {
            let (out, result) = press(&axes, key);
            assert!(result.visibility.is_none());
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(id.with(("legend_series", index)))
            );
            let label = &axes.series[index].label;
            assert!(out.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t)
                if t.galley.text()==label && s.clip_rect.contains_rect(Rect::from_min_size(t.pos,t.galley.size())))));
        }
        let result = press(&axes, egui::Key::Space).1.visibility.unwrap();
        assert!(!result[63] && !result[0] && result[1..63].iter().all(|v| *v));
        axes.series[63].visible = false;
        for (key, index) in [
            (egui::Key::Home, 0usize),
            (egui::Key::PageDown, 6),
            (egui::Key::PageUp, 0),
        ] {
            assert!(press(&axes, key).1.visibility.is_none());
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(id.with(("legend_series", index)))
            );
        }
        let repeated = frame(
            &ctx,
            &axes,
            vec![
                key_event(egui::Key::ArrowDown, true),
                key_event(egui::Key::ArrowDown, true),
                key_event(egui::Key::ArrowDown, true),
                key_event(egui::Key::ArrowDown, false),
            ],
            egui::Modifiers::NONE,
            true,
        )
        .1;
        assert!(repeated.visibility.is_none());
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(id.with(("legend_series", 4usize)))
        );
        press(&axes, egui::Key::End);
        let result = press(&axes, egui::Key::Enter).1.visibility.unwrap();
        assert!(result[63] && !result[0]);
        assert!(
            axes.series
                .iter()
                .zip(samples)
                .all(|(s, p)| (s.points).same_storage(&p))
        );
    }
    #[test]
    fn native_legend_keyboard_navigation_respects_disabled_absent_and_changed_focus() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("legend_test");
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        for label in ["First", "Second"] {
            let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
            s.label = label.into();
            axes.series.push(s);
        }
        for _ in 0..3 {
            frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        }
        let has_end = || {
            ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::End,
                            pressed: true,
                            ..
                        }
                    )
                })
            })
        };
        assert!(
            frame(
                &ctx,
                &axes,
                vec![key_event(egui::Key::End, true)],
                egui::Modifiers::NONE,
                true
            )
            .1
            .visibility
            .is_none()
        );
        assert!(has_end(), "Unfocused legend consumed navigation");
        ctx.memory_mut(|m| m.request_focus(id.with(("legend_series", 0usize))));
        frame(
            &ctx,
            &axes,
            vec![key_event(egui::Key::End, true)],
            egui::Modifiers::NONE,
            false,
        );
        assert!(has_end(), "Disabled legend consumed navigation");
        ctx.memory_mut(|m| m.request_focus(id.with(("legend_series", 1usize))));
        axes.series.pop();
        frame(
            &ctx,
            &axes,
            vec![key_event(egui::Key::End, true)],
            egui::Modifiers::NONE,
            true,
        );
        assert!(has_end(), "Removed row retained keyboard ownership");
        ctx.memory_mut(|m| m.request_focus(id.with(("legend_series", 0usize))));
        axes.legend = false;
        frame(
            &ctx,
            &axes,
            vec![key_event(egui::Key::End, true)],
            egui::Modifiers::NONE,
            true,
        );
        assert!(has_end(), "Hidden legend consumed navigation");
    }
    #[test]
    fn native_legend_keyboard_focus_survives_busy_toggle_without_stealing_other_focus() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("legend_test");
        let mut axes = Axes {
            legend: true,
            ..Default::default()
        };
        let mut s = Series::new(vec![[0., 1.]], PlotKind::Line);
        s.label = "Focus me".into();
        axes.series.push(s);
        for _ in 0..3 {
            frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        }
        let row_id = id.with(("legend_series", 0usize));
        ctx.memory_mut(|m| m.request_focus(row_id));
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        let toggle = frame(
            &ctx,
            &axes,
            vec![
                key_event(egui::Key::Space, true),
                key_event(egui::Key::Space, false),
            ],
            egui::Modifiers::NONE,
            true,
        )
        .1;
        assert_eq!(toggle.visibility, Some(vec![false]));
        for _ in 0..2 {
            frame(&ctx, &axes, vec![], egui::Modifiers::NONE, false);
        }
        axes.series[0].visible = false;
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(row_id),
            "Busy update lost legend keyboard focus"
        );
        assert_eq!(
            frame(
                &ctx,
                &axes,
                vec![
                    key_event(egui::Key::Enter, true),
                    key_event(egui::Key::Enter, false)
                ],
                egui::Modifiers::NONE,
                true
            )
            .1
            .visibility,
            Some(vec![true])
        );
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, false);
        let other = egui::Id::new("other_input");
        ctx.memory_mut(|m| m.request_focus(other));
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        assert_ne!(
            ctx.memory(|m| m.focused()),
            Some(row_id),
            "Legend stole another control's focus"
        );
        ctx.memory_mut(|m| m.request_focus(row_id));
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, false);
        axes.series[0].points = std::sync::Arc::new(vec![[4., 5.]]).into();
        frame(&ctx, &axes, vec![], egui::Modifiers::NONE, true);
        assert_ne!(
            ctx.memory(|m| m.focused()),
            Some(row_id),
            "Focus was restored to replacement samples"
        );
    }
    #[test]
    fn native_legend_line_patterns_and_plot_families_have_distinct_previews() {
        let ctx = egui::Context::default();
        let icon = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(38., 24.));
        let render = |kind, pattern| {
            let mut series = Series::new(vec![], kind);
            series.pattern = pattern;
            series.markers = false;
            series.color = [255, 0, 0];
            let out = crate::headless::run(&ctx, Default::default(), |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    draw_icon(ui, &series, icon, &mut Vec::new());
                });
            });
            out.shapes
                .into_iter()
                .filter(|s| s.clip_rect == icon)
                .map(|s| s.shape)
                .collect::<Vec<_>>()
        };
        let mut patterns = std::collections::BTreeSet::new();
        for pattern in [
            LinePattern::Solid,
            LinePattern::Dashed,
            LinePattern::Dotted,
            LinePattern::DashDot,
        ] {
            let shapes = render(PlotKind::Line, pattern);
            assert!(!shapes.is_empty());
            assert!(
                shapes
                    .iter()
                    .all(|s| icon.contains_rect(s.visual_bounding_rect()))
            );
            patterns.insert(format!("{shapes:?}"));
        }
        assert_eq!(patterns.len(), 4);
        for kind in [PlotKind::Line, PlotKind::Stairs, PlotKind::Stem] {
            assert!(render(kind, LinePattern::None).is_empty());
        }
        assert!(
            matches!(&render(PlotKind::Line,LinePattern::Solid)[0],egui::Shape::Path(p) if p.points.len()==2)
        );
        assert!(
            matches!(&render(PlotKind::Stairs,LinePattern::Solid)[0],egui::Shape::Path(p) if p.points.len()==4)
        );
        assert_eq!(render(PlotKind::Stem, LinePattern::Solid).len(), 2);
        assert!(
            matches!(&render(PlotKind::Bar,LinePattern::Solid)[0],egui::Shape::Rect(r) if r.fill==Color32::RED)
        );
    }
}

#[cfg(test)]
mod line_style_none_tests {
    use super::*;
    #[test]
    fn line_style_none_native_legend_retains_marker_icon() {
        let ctx = egui::Context::default();
        let icon = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(38., 24.));
        let mut series = Series::new(vec![], PlotKind::Line);
        series.pattern = LinePattern::None;
        series.markers = true;
        series.marker_shape = Some(matrust::plot::MarkerShape::Circle);
        series.color = [255, 0, 0];
        let out = crate::headless::run(&ctx, Default::default(), |root| {
            egui::CentralPanel::default()
                .show(root, |ui| draw_icon(ui, &series, icon, &mut Vec::new()));
        });
        let shapes: Vec<_> = out
            .shapes
            .into_iter()
            .filter(|s| s.clip_rect == icon)
            .collect();
        assert_eq!(shapes.len(), 1);
        assert!(matches!(&shapes[0].shape,egui::Shape::Circle(c) if c.stroke.color==Color32::RED));
    }
}

#[cfg(test)]
mod face_edge_legend_tests {
    use super::*;
    #[test]
    fn native_face_legend_paints_separate_fill_and_outline() {
        let ctx = egui::Context::default();
        let icon = Rect::from_min_size(Pos2::new(20., 20.), Vec2::new(38., 24.));
        for kind in [PlotKind::Bar, PlotKind::Patch] {
            let mut s = Series::new(vec![], kind);
            s.color = [0, 0, 255];
            s.face_edge_color = Some([255, 0, 0]);
            s.pattern = LinePattern::Solid;
            let out = crate::headless::run(&ctx, Default::default(), |root| {
                egui::CentralPanel::default()
                    .show(root, |ui| draw_icon(ui, &s, icon, &mut Vec::new()));
            });
            let glyphs: Vec<_> = out.shapes.iter().filter(|s| s.clip_rect == icon).collect();
            assert!(
                glyphs
                    .iter()
                    .any(|s| matches!(&s.shape,egui::Shape::Rect(r) if r.fill==Color32::BLUE))
            );
            assert!(glyphs.iter().any(|s|matches!(&s.shape,egui::Shape::Path(p) if p.stroke.color==egui::epaint::ColorMode::Solid(Color32::RED) && p.points.len()==5)));
        }
    }
}
