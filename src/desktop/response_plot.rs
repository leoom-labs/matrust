//! Filter response plots shared by the Filter Designer and the Filter
//! Visualization app: curves split at undefined values, stem plots and the
//! pole-zero plane, with the zoom and the axis limits they have in common. A
//! caller passes one trace or several; nothing here computes a response.
use eframe::egui;

/// One named trace of a curve or stem plot.
pub(crate) struct Series<'a> {
    pub name: &'a str,
    pub color: egui::Color32,
    pub x: &'a [f64],
    pub y: &'a [f64],
}

/// Zeros and poles of one filter. `marks` label a location that holds
/// several roots with their count.
pub(crate) struct Roots<'a> {
    pub zeros_name: &'a str,
    pub poles_name: &'a str,
    pub color: egui::Color32,
    pub zeros: &'a [[f64; 2]],
    pub poles: &'a [[f64; 2]],
    pub marks: &'a [([f64; 2], usize)],
}

/// The engine's series colour `index` (it wraps around).
pub(crate) fn series_color(index: usize) -> egui::Color32 {
    let [r, g, b] = matrust::plot::COLORS[index % matrust::plot::COLORS.len()];
    egui::Color32::from_rgb(r, g, b)
}

/// Splits a curve at undefined (NaN or infinite) values so each piece draws
/// as one line.
pub(crate) fn segments(x: &[f64], y: &[f64]) -> Vec<Vec<[f64; 2]>> {
    let mut out: Vec<Vec<[f64; 2]>> = vec![Vec::new()];
    for (x, y) in x.iter().zip(y) {
        if x.is_finite() && y.is_finite() {
            out.last_mut().unwrap().push([*x, *y]);
        } else if !out.last().unwrap().is_empty() {
            out.push(Vec::new());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Below this share of its own rounding error a polynomial value carries no
/// phase: `NOISE * n * eps * sum |c|` for `n` coefficients `c`.
pub(crate) const NOISE: f64 = 4.;

/// The frame of a plot: where it is, what its axes show and how flat they get.
pub(crate) struct Chart<'a> {
    pub id: &'a str,
    /// What a plot of several views shows; another view starts whole.
    pub view: &'a str,
    pub height: f32,
    pub x_label: &'a str,
    pub y_label: &'a str,
    /// First and last x of the data; a new range starts with the whole view.
    pub x_range: [f64; 2],
    /// The y values the axis must hold, when the data alone would not do.
    pub y_axis: YAxis,
}
/// How the y axis finds its first limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum YAxis {
    /// From the data.
    Data,
    /// From the data, and at least over these two values.
    Over(f64, f64),
    /// Exactly these limits; the data goes on outside them.
    Fixed(f64, f64),
}
impl YAxis {
    /// Smallest height of an axis in the unit of its label. Rounding noise on
    /// a constant curve is far below it, a difference worth reading is not.
    fn least(y_label: &str) -> f64 {
        match y_label {
            "Magnitude" => 0.01,
            "Phase (rad)" => 0.02,
            _ => 1., // dB, degrees and samples
        }
    }
    fn limits(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
        values.filter(|v| v.is_finite()).fold(None, |range, v| {
            let (low, high) = range.unwrap_or((v, v));
            Some((v.min(low), v.max(high)))
        })
    }
    /// The axis of response curves: a flat curve stays a flat line.
    pub(crate) fn curves(y_label: &str, values: impl Iterator<Item = f64>) -> Self {
        let least = Self::least(y_label);
        match Self::limits(values) {
            Some((low, high)) if high - low < least => {
                let middle = (low + high) / 2.;
                Self::Over(middle - least / 2., middle + least / 2.)
            }
            _ => Self::Data,
        }
    }
    /// The axis of amplitudes: one constant value stands above (or below)
    /// zero, a line of zeros below one. egui_plot has no scale for a flat
    /// curve and makes the axis as high as the plot is wide.
    pub(crate) fn amplitudes(mut values: impl Iterator<Item = f64>) -> Self {
        match values.find(|v| v.is_finite()) {
            Some(level) if values.all(|v| v == level || !v.is_finite()) => {
                let far = if level == 0. { 1. } else { level };
                Self::Over(far.min(0.), far.max(0.))
            }
            _ => Self::Data,
        }
    }
    pub(crate) fn set<'a>(self, plot: egui_plot::Plot<'a>) -> egui_plot::Plot<'a> {
        match self {
            Self::Data => plot,
            Self::Over(low, high) => plot.include_y(low).include_y(high),
            Self::Fixed(low, high) => plot.default_y_bounds(low, high),
        }
    }
    /// The axis of magnitudes in dB: at most 120 dB below the passband level
    /// (the peak, to the nearest 20 dB). Deeper values lie below the plot.
    pub(crate) fn decibels(values: impl Iterator<Item = f64> + Clone) -> Self {
        match Self::limits(values.clone()) {
            Some((low, high)) if low < 20. * (high / 20.).round() - 120. => {
                let floor = 20. * (high / 20.).round() - 120.;
                let margin = 0.05 * (high - floor);
                Self::Fixed(floor - margin, high + margin)
            }
            _ => Self::curves("Magnitude (dB)", values),
        }
    }
}

/// Shows a plot that moves with a drag and zooms with Ctrl and the wheel or a
/// right-drag box, like the figures. A double click or the Reset view button,
/// there while the view is changed, brings the whole curve back. The wheel
/// alone keeps scrolling the page. Returns the x under the pointer while the
/// pointer is inside the plot.
pub(crate) fn show<'a>(
    ui: &mut egui::Ui,
    chart: &Chart<'_>,
    refine: impl FnOnce(egui_plot::Plot<'a>) -> egui_plot::Plot<'a>,
    add: impl FnOnce(&mut egui_plot::PlotUi<'a>) + 'a,
) -> Option<f64> {
    let id = ui.make_persistent_id(("response_plot", chart.id));
    let axes: ([String; 3], [u64; 2]) = (
        [chart.view, chart.x_label, chart.y_label].map(str::to_owned),
        chart.x_range.map(f64::to_bits),
    );
    let kept = id.with("axes");
    // Other axes: an old zoom would show an arbitrary corner of them.
    let other = ui.data_mut(|d| {
        let other = d.get_temp(kept).is_some_and(|old| axes != old);
        d.insert_temp(kept, axes);
        other
    });
    let plot = new_plot(id)
        .id(id)
        .height(chart.height)
        .allow_scroll(false)
        .allow_axis_zoom_drag(false)
        .auto_bounds(egui::Vec2b::TRUE)
        .x_axis_label(chart.x_label.to_owned())
        .y_axis_label(chart.y_label.to_owned())
        .show_background(false);
    let shown = refine(chart.y_axis.set(plot)).show_box_zoom(ui, move |plot_ui| {
        if other {
            plot_ui.set_auto_bounds(true);
        }
        add(plot_ui);
        plot_ui
            .response()
            .contains_pointer()
            .then(|| plot_ui.pointer_coordinate().map(|p| p.x))
            .flatten()
    });
    reset_button(ui, id, shown.response.rect);
    shown.inner
}

/// A right-drag that zooms to its box, from the point where the button went
/// down. egui_plot starts its own box where it first takes the movement for a
/// drag, some points further on, so the chosen edge was cut off.
pub(crate) trait BoxZoom<'a> {
    /// Like [`egui_plot::Plot::show`].
    fn show_box_zoom<R>(
        self,
        ui: &mut egui::Ui,
        add: impl FnOnce(&mut egui_plot::PlotUi<'a>) -> R + 'a,
    ) -> egui_plot::PlotResponse<R>;
}
impl<'a> BoxZoom<'a> for egui_plot::Plot<'a> {
    fn show_box_zoom<R>(
        self,
        ui: &mut egui::Ui,
        add: impl FnOnce(&mut egui_plot::PlotUi<'a>) -> R + 'a,
    ) -> egui_plot::PlotResponse<R> {
        let shown = self.allow_boxed_zoom(false).show(ui, |plot_ui| {
            let inner = add(plot_ui);
            zoom_to_box(plot_ui);
            inner
        });
        if shown.response.dragged_by(BOX_BUTTON)
            && let Some(area) = zoom_box(&shown.response, *shown.transform.frame())
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
            let painter = ui.painter().with_clip_rect(shown.response.rect);
            for (width, color) in [(4., egui::Color32::DARK_BLUE), (2., egui::Color32::WHITE)] {
                let line = egui::Stroke::new(width, color);
                painter.rect_stroke(area, 0., line, egui::StrokeKind::Middle);
            }
        }
        shown
    }
}
const BOX_BUTTON: egui::PointerButton = egui::PointerButton::Secondary;

/// The box of the running drag on `plot`, inside the plot's `frame`.
fn zoom_box(plot: &egui::Response, frame: egui::Rect) -> Option<egui::Rect> {
    let from: egui::Pos2 = plot.ctx.data(|d| d.get_temp(plot.id.with("zoom_box")))?;
    let to = plot.ctx.input(|i| i.pointer.interact_pos())?;
    Some(egui::Rect::from_two_pos(frame.clamp(from), frame.clamp(to)))
}

/// Remembers where a right-drag starts and zooms to its box when it ends.
fn zoom_to_box(plot_ui: &mut egui_plot::PlotUi<'_>) {
    let plot = plot_ui.response().clone();
    let start = plot.id.with("zoom_box");
    if plot.drag_started_by(BOX_BUTTON) {
        let from = plot
            .ctx
            .input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()));
        if let Some(from) = from {
            plot.ctx.data_mut(|d| d.insert_temp(start, from));
        }
    }
    if !plot.drag_stopped_by(BOX_BUTTON) {
        return;
    }
    let area = zoom_box(&plot, *plot_ui.transform().frame());
    plot.ctx.data_mut(|d| d.remove_temp::<egui::Pos2>(start));
    // A box without an inside shows nothing.
    if let Some(area) = area.filter(|a| a.width() >= 1. && a.height() >= 1.) {
        let a = plot_ui.transform().value_from_position(area.min);
        let b = plot_ui.transform().value_from_position(area.max);
        plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
            [a.x.min(b.x), a.y.min(b.y)],
            [a.x.max(b.x), a.y.max(b.y)],
        ));
    }
}

/// Decimals that numbers `step` apart need.
pub(crate) fn step_decimals(step: f64) -> usize {
    (-step.abs().log10() - 1e-9).ceil().clamp(0., 16.) as usize
}

/// The marks of an axis: whole powers of ten, as egui_plot sets them, and
/// steps of 1, 2 or 5 times a power of ten where those leave fewer than four
/// numbers. An axis from 0 to 4 or from 100 to 200 had one or two.
fn axis_marks(input: egui_plot::GridInput, least: f64) -> Vec<egui_plot::GridMark> {
    /// egui_plot's closest grid lines in points; it passes them in axis units.
    const CLOSEST: f64 = 8.;
    let base = input.base_step_size;
    let points = |step: f64| step / base * CLOSEST;
    let range = [input.bounds.0, input.bounds.1];
    let numbered = |mark: &egui_plot::GridMark| {
        points(mark.step_size) > least && (range[0]..=range[1]).contains(&mark.value)
    };
    let span = range[1] - range[0];
    let mut marks = egui_plot::log_grid_spacer(10)(input);
    let numbers = marks.iter().filter(|m| numbered(m)).count();
    if numbers >= 4 {
        return marks;
    }
    let step = matrust::plot::number_step(span, |step| points(step) > least * 1.01);
    let Some(step) = step else {
        return marks;
    };
    let finer = matrust::plot::axis_numbers(range, step);
    if finer.len() <= numbers {
        return marks;
    }
    // The steps of egui_plot's marks. It leaves out the one at the very end of
    // the axis; without its step that number would read "8.0" beside "6" and "7".
    let unit = 10f64.powf(base.log10().ceil());
    let whole = |value: f64| {
        let mut steps = [100. * unit, 10. * unit, unit].into_iter();
        let on = |s: &f64| *s >= step && ((value / s).round() * s - value).abs() < 1e-6 * step;
        steps.find(on).unwrap_or(step)
    };
    for value in finer {
        match marks
            .iter_mut()
            .find(|m| (m.value - value).abs() < 1e-6 * step)
        {
            Some(mark) => mark.step_size = mark.step_size.max(step),
            None => marks.push(egui_plot::GridMark {
                value,
                step_size: whole(value),
            }),
        }
    }
    marks
}

/// A plot whose axis numbers are either there or not. egui_plot fades a number
/// by the distance to the next one, so dark and pale ones stood side by side.
/// An axis has four numbers or more where it has room for them; one that counts
/// things keeps `log_grid_spacer(10)`, one that shows decades takes [`log_x`].
pub(crate) fn new_plot<'a>(id: impl egui::AsId) -> egui_plot::Plot<'a> {
    // The shortest distances at which egui_plot shows a number at all.
    const X: f32 = 60.;
    const Y: f32 = 20.;
    let number = |mark: egui_plot::GridMark, _: &std::ops::RangeInclusive<f64>| {
        format!("{:.*}", step_decimals(mark.step_size), mark.value)
    };
    let x = egui_plot::AxisHints::new_x().label_spacing(X..=X);
    let y = egui_plot::AxisHints::new_y().label_spacing(Y..=Y);
    let [x, y] = [x, y].map(|axis| axis.formatter(number));
    egui_plot::Plot::new(id)
        .x_grid_spacer(|input| axis_marks(input, f64::from(X)))
        .y_grid_spacer(|input| axis_marks(input, f64::from(Y)))
        .custom_x_axes(vec![x])
        .custom_y_axes(vec![y])
}

/// Marks and numbers of a logarithmic horizontal axis; the plot holds the
/// powers of ten of the values.
pub(crate) fn log_x(plot: egui_plot::Plot<'_>) -> egui_plot::Plot<'_> {
    plot.x_grid_spacer(|input| log_marks(input, 60.))
        .x_axis_formatter(|mark, range| log_number(mark.value, range))
}
/// The same for a vertical axis.
pub(crate) fn log_y(plot: egui_plot::Plot<'_>) -> egui_plot::Plot<'_> {
    plot.y_grid_spacer(|input| log_marks(input, 20.))
        .y_axis_formatter(|mark, range| log_number(mark.value, range))
}

/// The marks of a logarithmic axis: numbers at the powers of ten, at every
/// second, fifth or tenth one where they are close, and at 2, 5, 3, 4 ... times
/// a power of ten where the axis has less than three of them. The other
/// multiples are lines without a number. `least` is the distance in points from
/// which egui_plot writes a number.
fn log_marks(input: egui_plot::GridInput, least: f64) -> Vec<egui_plot::GridMark> {
    /// egui_plot's closest grid lines in points; it passes them in axis units.
    const CLOSEST: f64 = 8.;
    /// Lines without a number: faint, and below every `least`.
    const FAINT: f64 = 12.;
    let (low, high) = input.bounds;
    let decade = CLOSEST / input.base_step_size;
    let near = least * 1.01 / decade;
    let (first, last) = (low.floor(), high.floor());
    if !(decade.is_finite() && decade > 0. && last - first < 1e4) {
        return Vec::new();
    }
    let edge = 1e-9 * (high - low);
    let inside = |v: f64| v >= low - edge && v <= high + edge;
    let mark = |value: f64, step_size: f64| egui_plot::GridMark { value, step_size };
    let powers = || (0..=(last - first) as i64).map(|k| first as i64 + k);
    let every = [1_i64, 2, 5, 10, 20, 50, 100, 200, 500, 1000]
        .into_iter()
        .find(|k| *k as f64 >= near)
        .unwrap_or(10_000);
    let mut numbers: Vec<f64> = powers()
        .filter(|k| k % every == 0)
        .map(|k| k as f64)
        .filter(|v| inside(*v))
        .collect();
    let decades = numbers.len();
    let lines = |f: f64| {
        powers()
            .map(move |k| k as f64 + f.log10())
            .filter(|v| inside(*v))
    };
    if every == 1 && decades < 3 {
        for factor in [5., 2., 3., 4., 7., 6., 8., 9.] {
            for value in lines(factor) {
                if numbers.iter().all(|v| (v - value).abs() >= near) {
                    numbers.push(value);
                }
            }
        }
        if numbers.len() < 3 {
            return close_log_marks([low, high], near).unwrap_or_default();
        }
    }
    let step = if numbers.len() > decades {
        near
    } else {
        every as f64
    };
    let mut marks: Vec<_> = numbers.iter().map(|v| mark(*v, step)).collect();
    // Between 8 and 9 a line needs its own points.
    if every == 1 && decade * (10_f64 / 9.).log10() > CLOSEST / 2. {
        for factor in 2..=9 {
            for value in lines(f64::from(factor)) {
                if !numbers.contains(&value) {
                    marks.push(mark(value, FAINT / decade));
                }
            }
        }
    }
    marks
}
/// The marks of a part of a decade: plain steps of the value itself.
fn close_log_marks(range: [f64; 2], near: f64) -> Option<Vec<egui_plot::GridMark>> {
    let [low, high] = range.map(|v| 10_f64.powf(v));
    if !(low.is_finite() && high.is_finite() && low > 0.) {
        return None;
    }
    // The numbers are closest at the upper end.
    let fits = |step: f64| high > step && high.log10() - (high - step).log10() >= near;
    let step = matrust::plot::number_step(high - low, fits)?;
    Some(
        matrust::plot::axis_numbers([low, high], step)
            .into_iter()
            .map(|v| egui_plot::GridMark {
                value: v.log10(),
                step_size: near,
            })
            .collect(),
    )
}

/// The number at `value`, a power of ten, on an axis over `range`. All numbers
/// of an axis are written the same way: 0.0001 to 100000 in full, and with
/// powers of ten ("1e-10") as soon as the axis goes beyond them.
pub(crate) fn log_number(value: f64, range: &std::ops::RangeInclusive<f64>) -> String {
    const SAME: f64 = 1e-6;
    // Four digits tell the marks of a hundredth of a decade apart.
    let text = format!("{:.3e}", 10_f64.powf(value));
    let Some((digits, power)) = text.split_once('e') else {
        return text;
    };
    let digits = digits.trim_end_matches('0').trim_end_matches('.');
    if *range.start() < -4. - SAME || *range.end() > 6. - SAME {
        return format!("{digits}e{power}");
    }
    let power: i32 = power.parse().unwrap_or(0);
    let decimals = digits.len().saturating_sub(2) as i32 - power;
    format!("{:.*}", decimals.max(0) as usize, 10_f64.powf(value))
}

/// Plots above each other over one horizontal axis. Their frames begin at the
/// same place: the widest vertical axis sets the width of all.
pub(crate) struct Column {
    id: egui::Id,
    width: f32,
    need: f32,
}
impl Column {
    /// `salt` also names what the plots show: with other numbers the width is
    /// found anew.
    pub(crate) fn new(ui: &egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        let id = ui.id().with(("plot_column", salt));
        Self {
            id,
            width: ui.data(|d| d.get_temp(id)).unwrap_or(0.),
            need: 0.,
        }
    }
    pub(crate) fn align<'a>(&self, plot: egui_plot::Plot<'a>) -> egui_plot::Plot<'a> {
        plot.y_axis_min_width(self.width)
    }
    /// After each plot, which began at `left`.
    pub(crate) fn settle(&mut self, left: f32, plot: &egui_plot::PlotTransform) {
        self.need = self.need.max(plot.frame().left() - left);
    }
    /// After the last plot: the widths agree in the next frame.
    pub(crate) fn finish(self, ui: &egui::Ui) {
        if (self.need - self.width).abs() > 0.1 {
            ui.data_mut(|d| d.insert_temp(self.id, self.need));
            ui.ctx().request_repaint();
        }
    }
}

/// A plot that holds a picture. The mouse draws no cross over it: the lines
/// tell where a point lies on the axes, and a picture has none.
pub(crate) fn new_picture<'a>(id: impl egui::AsId) -> egui_plot::Plot<'a> {
    new_plot(id).show_crosshair(false)
}

/// Axes numbered like those of the figure windows, at 1, 2 or 5 times a power
/// of ten and as close as the texts allow. egui_plot numbers whole powers of
/// ten only, so an axis from 140 to 216 shows 200 and nothing else. For axes
/// that show their plain values; an app that relabels an axis (a frequency in
/// decades, class names) chooses its own marks.
pub(crate) fn close_numbers<'a>(
    plot: egui_plot::Plot<'a>,
    x_label: &str,
    y_label: &str,
) -> egui_plot::Plot<'a> {
    // The marks leave the room themselves, so no number is dropped later.
    let axis = |hints: egui_plot::AxisHints<'a>, label: &str| {
        hints
            .label(label.to_owned())
            .label_spacing(0.0..=1.0)
            .formatter(|mark, _| crate::bd_scope::format_axis_tick(mark))
    };
    plot.custom_x_axes(vec![axis(egui_plot::AxisHints::new_x(), x_label)])
        .custom_y_axes(vec![axis(egui_plot::AxisHints::new_y(), y_label)])
        .x_grid_spacer(|input| number_marks(egui_plot::Axis::X, input))
        .y_grid_spacer(|input| number_marks(egui_plot::Axis::Y, input))
}

/// The numbers of [`close_numbers`] on one axis.
fn number_marks(axis: egui_plot::Axis, input: egui_plot::GridInput) -> Vec<egui_plot::GridMark> {
    /// egui_plot's closest grid lines in points; it passes them in axis units.
    const CLOSEST: f64 = 8.;
    let font = f64::from(crate::tokens::BODY);
    let range = [input.bounds.0, input.bounds.1];
    let marks = |step: f64| -> Vec<egui_plot::GridMark> {
        matrust::plot::axis_numbers(range, step)
            .into_iter()
            .map(|value| egui_plot::GridMark {
                value,
                step_size: step,
            })
            .collect()
    };
    let spaced = |lines: f64| {
        matrust::plot::number_step(range[1] - range[0], |step| {
            let need = match axis {
                egui_plot::Axis::X => {
                    let digits = marks(step)
                        .into_iter()
                        .map(|mark| crate::bd_scope::format_axis_tick(mark).len())
                        .max()
                        .unwrap_or(0);
                    (digits as f64 * 0.62 + lines / 2.) * font
                }
                egui_plot::Axis::Y => lines * font,
            };
            step / input.base_step_size * CLOSEST >= need
        })
        .map(marks)
        .unwrap_or_default()
    };
    let wide = spaced(2.);
    // A flat plot: two numbers hardly tell the scale, so they stand closer.
    if wide.len() < 3 { spaced(1.3) } else { wide }
}

/// The way back from a zoomed or moved view, over the plot's top left corner,
/// so nothing around the plot moves when it comes and goes.
fn reset_button(ui: &mut egui::Ui, id: egui::Id, plot: egui::Rect) {
    let Some(mut memory) = egui_plot::PlotMemory::load(ui.ctx(), id) else {
        return;
    };
    if memory.auto_bounds.all() {
        return;
    }
    let corner = plot.min + egui::Vec2::splat(crate::tokens::S);
    let mut over = ui.new_child(
        egui::UiBuilder::new()
            .id_salt((id, "reset_view"))
            .max_rect(egui::Rect::from_min_max(corner, plot.max)),
    );
    if over.button("Reset view").clicked() {
        memory.auto_bounds = egui::Vec2b::TRUE;
        memory.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
}

/// Each series as a line, broken where it is undefined.
pub(crate) fn curves(plot_ui: &mut egui_plot::PlotUi<'_>, series: &[Series<'_>]) {
    for s in series {
        for piece in segments(s.x, s.y) {
            plot_ui.line(
                // The crosshair stays at the pointer, where the readout is
                // taken, and does not jump to a point of the curve.
                egui_plot::Line::new(s.name, piece)
                    .color(s.color)
                    .width(1.5)
                    .allow_hover(false),
            );
        }
    }
}

/// Up to so many values are drawn as strong stems. More stand so close that
/// their lines would run together.
const FEW_STEMS: usize = 128;

/// A few values, each with a dot on a line from zero that is as strong as a
/// curve. egui_plot draws its own stems a fifth of the dot's radius wide.
pub(crate) fn strong_stems(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    name: &str,
    color: egui::Color32,
    points: Vec<[f64; 2]>,
) {
    for &[x, y] in &points {
        plot_ui.line(
            egui_plot::Line::new(name, vec![[x, 0.], [x, y]])
                .color(color)
                .width(1.5)
                .allow_hover(false),
        );
    }
    plot_ui.points(
        egui_plot::Points::new(name, points)
            .radius(2.5)
            .color(color)
            .allow_hover(false),
    );
}

/// Each series as stems from zero: strong ones for a few samples, thin ones for
/// a long filter.
pub(crate) fn stems(plot_ui: &mut egui_plot::PlotUi<'_>, series: &[Series<'_>]) {
    for s in series {
        let points: Vec<[f64; 2]> =
            s.x.iter()
                .zip(s.y)
                .filter(|(x, y)| x.is_finite() && y.is_finite())
                .map(|(x, y)| [*x, *y])
                .collect();
        if points.len() <= FEW_STEMS {
            strong_stems(plot_ui, s.name, s.color, points);
            continue;
        }
        plot_ui.points(
            egui_plot::Points::new(s.name, points)
                .stems(0.)
                .radius(2.)
                .color(s.color)
                .allow_hover(false),
        );
    }
}

/// The unit circle, then every filter's zeros (circles) and poles (crosses).
pub(crate) fn pole_zero(
    plot_ui: &mut egui_plot::PlotUi<'_>,
    circle: egui::Color32,
    roots: &[Roots<'_>],
) {
    let unit: Vec<[f64; 2]> = (0..=256)
        .map(|i| {
            let t = i as f64 / 256. * std::f64::consts::TAU;
            [t.cos(), t.sin()]
        })
        .collect();
    plot_ui.line(
        egui_plot::Line::new("Unit circle", unit)
            .color(circle)
            .width(1.),
    );
    for r in roots {
        plot_ui.points(
            egui_plot::Points::new(r.zeros_name, r.zeros.to_vec())
                .shape(egui_plot::MarkerShape::Circle)
                .filled(false)
                .radius(5.)
                .color(r.color),
        );
        plot_ui.points(
            egui_plot::Points::new(r.poles_name, r.poles.to_vec())
                .shape(egui_plot::MarkerShape::Cross)
                .radius(5.)
                .color(r.color),
        );
        for ([x, y], count) in r.marks {
            plot_ui.text(
                egui_plot::Text::new(
                    r.zeros_name,
                    egui_plot::PlotPoint::new(*x, *y),
                    format!("  {count}"),
                )
                .anchor(egui::Align2::LEFT_BOTTOM)
                .color(r.color),
            );
        }
    }
}

#[cfg(test)]
#[path = "response_plot_tests.rs"]
mod tests;
