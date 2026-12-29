//! What the plots of the wavelet apps share: curves that keep their samples
//! and are thinned for the part in view, plots above each other whose time
//! axes line up, two or three plain numbers on a low axis, and the names of
//! the curves above the plot, where they cover nothing.
use crate::egui;
use std::sync::Arc;

/// Most points of one drawn curve.
pub const MAX_POINTS: usize = 4096;
/// The lowest plot whose axis still holds three numbers for a curve around
/// zero: their steps are 21 points or more.
pub const LEAST_FRAME: f32 = 72.;
const LEAST_STEP: f64 = 21.;
/// Views that differ by less than this share of their width are the same.
const SAME_VIEW: f64 = 1e-3;
/// egui_plot's closest grid lines; it passes them in axis units.
const CLOSEST_LINES: f64 = 8.;

/// Evenly spaced samples and the points last drawn of them.
#[derive(Clone, Debug)]
pub struct Curve {
    values: Arc<[f64]>,
    start: f64,
    step: f64,
    limits: Option<[f64; 2]>,
    drawn: Option<([f64; 2], Vec<[f64; 2]>)>,
}
impl PartialEq for Curve {
    fn eq(&self, other: &Self) -> bool {
        (&self.values, self.start, self.step) == (&other.values, other.start, other.step)
    }
}
impl Curve {
    /// Sample `k` stands at `start + k * step`.
    pub fn new(values: impl Into<Arc<[f64]>>, start: f64, step: f64) -> Self {
        let values = values.into();
        let limits =
            values
                .iter()
                .filter(|v| v.is_finite())
                .fold(None, |range: Option<[f64; 2]>, v| {
                    Some(range.map_or([*v; 2], |[a, b]| [a.min(*v), b.max(*v)]))
                });
        Self {
            values,
            start,
            step,
            limits,
            drawn: None,
        }
    }
    #[cfg(test)]
    pub fn values(&self) -> &[f64] {
        &self.values
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    fn at(&self, k: usize) -> f64 {
        self.start + k as f64 * self.step
    }
    /// Where the last sample stands.
    pub fn end(&self) -> f64 {
        self.at(self.values.len().saturating_sub(1))
    }
    /// The points between `from` and `to` and one more on each side. Where
    /// samples are closer than the plot can show, the smallest and the largest
    /// of each bucket stand for them, so every spike stays.
    pub fn points(&mut self, [from, to]: [f64; 2]) -> Vec<[f64; 2]> {
        if let Some((range, points)) = &self.drawn
            && *range == [from, to]
        {
            return points.clone();
        }
        let n = self.values.len();
        // Casting saturates: an endless range is every sample.
        let index = |x: f64| (x - self.start) / self.step;
        let first = ((index(from).floor() - 1.).max(0.) as usize).min(n);
        let last = ((index(to).ceil() + 2.).max(0.) as usize).clamp(first, n);
        let shown = &self.values[first..last];
        let finite = |k: &usize| shown[*k].is_finite();
        let point = |k: usize| [self.at(first + k), shown[k]];
        let points: Vec<[f64; 2]> = if shown.len() <= MAX_POINTS {
            (0..shown.len()).filter(finite).map(point).collect()
        } else {
            let bucket = shown.len().div_ceil(MAX_POINTS / 2);
            let mut points = Vec::with_capacity(MAX_POINTS);
            for start in (0..shown.len()).step_by(bucket) {
                let mut ends: Option<[usize; 2]> = None;
                for k in (start..(start + bucket).min(shown.len())).filter(finite) {
                    let [low, high] = ends.get_or_insert([k, k]);
                    if shown[k] < shown[*low] {
                        *low = k;
                    }
                    if shown[k] > shown[*high] {
                        *high = k;
                    }
                }
                let Some([a, b]) = ends else { continue };
                points.push(point(a.min(b)));
                if a != b {
                    points.push(point(a.max(b)));
                }
            }
            points
        };
        self.drawn = Some(([from, to], points.clone()));
        points
    }
}

/// The y limits of `curves`, whatever part of them is in view. A flat curve
/// gets an axis from zero to its value, or to one.
pub fn limits<'a>(curves: impl IntoIterator<Item = &'a Curve>) -> [f64; 2] {
    let [low, high] = curves
        .into_iter()
        .filter_map(|c| c.limits)
        .reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
        .unwrap_or([0., 0.]);
    if low < high {
        return [low, high];
    }
    let far = if low == 0. { 1. } else { low };
    [far.min(0.), far.max(0.)]
}

/// A plain step for an axis over `span` on `room` points: steps of 1, 2 or 5
/// times a power of ten, and finer ones where those leave fewer than three
/// numbers on `range`.
fn plain_step(range: [f64; 2], room: f64, least: f64) -> Option<f64> {
    let span = range[1] - range[0];
    let target = span / room * least;
    if !(target.is_finite() && target > 0.) {
        return None;
    }
    let power = target.log10().floor() as i32;
    let smallest = |factors: &[f64]| {
        (power..power + 2)
            .flat_map(|p| factors.iter().map(move |f| (p, f)))
            // Parsing gives the closest value to 1e-1; powi does not always.
            .filter_map(|(p, f)| Some(f * format!("1e{p}").parse::<f64>().ok()?))
            .find(|step| *step >= target)
    };
    let numbers = |step: f64| matrust::plot::axis_numbers(range, step).len();
    let plain = smallest(&[1., 2., 5.])?;
    if numbers(plain) >= 3 {
        return Some(plain);
    }
    let finer = smallest(&[1., 1.5, 2., 3., 4., 5., 6., 8.])?;
    Some(if numbers(finer) > numbers(plain) {
        finer
    } else {
        plain
    })
}

/// The number at `value` on an axis with numbers `step` apart; `far` is the
/// largest magnitude on the axis.
fn axis_number(value: f64, step: f64, far: f64) -> String {
    if value.abs() < step * 1e-6 {
        return "0".into();
    }
    // The power of ten of the last digit that tells two steps apart.
    let mut last = (step.log10() + 1e-9).floor();
    let factor = step / 10f64.powf(last);
    if (factor - factor.round()).abs() > 1e-6 {
        last -= 1.;
    }
    if (-4. ..=4.).contains(&last) && far < 1e6 {
        return format!("{value:.*}", (-last).max(0.) as usize);
    }
    let digits = (value.abs().log10() + 1e-9).floor() - last;
    format!("{value:.*e}", digits.clamp(0., 16.) as usize)
}

fn marks(input: egui_plot::GridInput, least: f64) -> Vec<egui_plot::GridMark> {
    let range = [input.bounds.0, input.bounds.1];
    let room = (range[1] - range[0]) / input.base_step_size * CLOSEST_LINES;
    let Some(step) = plain_step(range, room, least) else {
        return Vec::new();
    };
    matrust::plot::axis_numbers(range, step)
        .into_iter()
        .map(|value| egui_plot::GridMark {
            value,
            step_size: step,
        })
        .collect()
}
/// The least room between two numbers on an axis `room` points high: a tall
/// plot does not need a number every 21 points.
fn number_room(room: f64) -> f64 {
    (room / 8.).max(LEAST_STEP)
}
fn number(mark: egui_plot::GridMark, range: &std::ops::RangeInclusive<f64>) -> String {
    let far = range.start().abs().max(range.end().abs());
    axis_number(mark.value, mark.step_size, far)
}

/// The numbers 1, 2 and 5 of every decade on a logarithmic axis, whose values
/// are powers of ten; only 1 where a decade is lower than 70 points.
fn decades(range: [f64; 2], room: f64) -> (f64, Vec<f64>) {
    let step = 2f64.log10();
    let close = room / (range[1] - range[0]) * step < LEAST_STEP;
    let inside = |v: &f64| (range[0]..=range[1]).contains(v);
    let (first, last) = (range[0].floor(), range[1].floor());
    if !(first.is_finite() && last - first < 400.) {
        return (1., Vec::new());
    }
    let factors: &[f64] = if close { &[1.] } else { &[1., 2., 5.] };
    let values = (0..=(last - first) as usize)
        .flat_map(|d| factors.iter().map(move |f| first + d as f64 + f.log10()))
        .filter(inside)
        .collect();
    (if close { 1. } else { step * (1. + 1e-9) }, values)
}
/// A frequency on such an axis.
fn decade_number(value: f64) -> String {
    let power = (value + 1e-6).floor();
    let factor = 10f64.powf(value - power).round();
    if (-3. ..=4.).contains(&power) {
        super::short(factor * 10f64.powf(power))
    } else {
        format!("{factor}e{power}")
    }
}

/// Plots above each other over one horizontal axis: a moment stands at the
/// same place in all of them, because their vertical axes are equally wide.
pub struct Stack {
    id: egui::Id,
    width: f32,
    /// First and last x of the whole data.
    whole: [f64; 2],
    /// The x range drawn in this frame and the one the plots ended with.
    shown: [f64; 2],
    next: [f64; 2],
    /// The width of the vertical axes, and what their texts need.
    axis: f32,
    need: f32,
}
impl Stack {
    pub fn new(ui: &egui::Ui, name: &'static str, width: f32, whole: [f64; 2]) -> Self {
        let id = egui::Id::new(("wave_plots", name));
        let kept: Option<([f64; 2], f32)> = ui.data(|d| d.get_temp(id));
        let everything = [f64::NEG_INFINITY, f64::INFINITY];
        let (shown, axis) = kept.unwrap_or((everything, 0.));
        Self {
            id,
            width: width.max(120.),
            whole,
            shown,
            next: shown,
            axis,
            need: 0.,
        }
    }
    /// The x range to draw curves for: a little more than the view.
    pub fn shown(&self) -> [f64; 2] {
        let [from, to] = self.shown;
        let beside = 2. * SAME_VIEW * (to - from);
        if beside.is_finite() {
            [from - beside, to + beside]
        } else {
            self.shown
        }
    }
    /// The caption of the next plot. It begins where the frame does, so the
    /// numbers of the axis, which reach a little above the frame, do not touch it.
    pub fn caption<R>(&self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let mut room = ui.available_rect_before_wrap();
        room.min.x += self.axis;
        ui.scope_builder(egui::UiBuilder::new().max_rect(room), add)
            .inner
    }
    /// A plot of this stack that shows `y` until it is zoomed.
    pub fn plot<'a>(&self, id: impl egui::AsId, height: f32, y: [f64; 2]) -> egui_plot::Plot<'a> {
        let id = egui::Id::new(id);
        crate::response_plot::new_plot(id)
            .id(id)
            .width(self.width)
            .height(height)
            .show_background(false)
            .allow_scroll(false)
            .link_axis(self.id, [true, false])
            .include_x(self.whole[0])
            .include_x(self.whole[1])
            .include_y(y[0])
            .include_y(y[1])
            .x_grid_spacer(|input| marks(input, 64.))
            .x_axis_formatter(number)
            .y_axis_min_width(self.axis)
            .y_grid_spacer(|input| {
                let room = (input.bounds.1 - input.bounds.0) / input.base_step_size * CLOSEST_LINES;
                marks(input, number_room(room))
            })
            .y_axis_formatter(number)
    }
    /// The same for a vertical axis that shows powers of ten.
    pub fn plot_decades<'a>(
        &self,
        id: impl egui::AsId,
        height: f32,
        y: [f64; 2],
    ) -> egui_plot::Plot<'a> {
        self.plot(id, height, y)
            .y_grid_spacer(|input| {
                let range = [input.bounds.0, input.bounds.1];
                let room = (range[1] - range[0]) / input.base_step_size * CLOSEST_LINES;
                let (step_size, values) = decades(range, room);
                values
                    .into_iter()
                    .map(|value| egui_plot::GridMark { value, step_size })
                    .collect()
            })
            .y_axis_formatter(|mark, _| decade_number(mark.value))
    }
    /// After a plot with the plain numbers of [`Self::plot`].
    pub fn settle(&mut self, ui: &egui::Ui, plot: &egui_plot::PlotTransform, label: bool) {
        let (bounds, room) = (plot.bounds(), f64::from(plot.frame().height()));
        let range = [bounds.min()[1], bounds.max()[1]];
        let far = range[0].abs().max(range[1].abs());
        let step = plain_step(range, room, number_room(room));
        let numbers = step.map_or(Vec::new(), |step| {
            matrust::plot::axis_numbers(range, step)
                .into_iter()
                .map(|v| axis_number(v, step, far))
                .collect()
        });
        self.settle_texts(ui, plot, label, numbers);
    }
    /// After a plot of [`Self::plot_decades`].
    pub fn settle_decades(&mut self, ui: &egui::Ui, plot: &egui_plot::PlotTransform, label: bool) {
        let (bounds, room) = (plot.bounds(), f64::from(plot.frame().height()));
        let (_, values) = decades([bounds.min()[1], bounds.max()[1]], room);
        let numbers = values.into_iter().map(decade_number).collect();
        self.settle_texts(ui, plot, label, numbers);
    }
    fn settle_texts(
        &mut self,
        ui: &egui::Ui,
        plot: &egui_plot::PlotTransform,
        label: bool,
        numbers: Vec<String>,
    ) {
        let size = |text: String| {
            egui::WidgetText::from(text)
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Body,
                )
                .size()
        };
        // egui_plot leaves 4 points beside a number and a quarter line
        // beside the label.
        let widest = numbers.into_iter().map(|n| size(n).x).fold(0., f32::max) + 8.;
        let beside = if label { size("A".into()).y * 1.25 } else { 0. };
        self.need = self.need.max((widest + beside).ceil());
        let bounds = plot.bounds();
        let range = [bounds.min()[0], bounds.max()[0]];
        let near = SAME_VIEW * (range[1] - range[0]);
        if !(0..2).all(|k| (range[k] - self.shown[k]).abs() <= near) {
            self.next = range;
        }
    }
    /// After the last plot: what changed is right in the next frame.
    pub fn finish(self, ui: &egui::Ui) {
        if self.next != self.shown || self.need != self.axis {
            ui.data_mut(|d| d.insert_temp(self.id, (self.next, self.need)));
            ui.ctx().request_repaint();
        }
    }
}

/// How many of `rows` rows with `extra` points around a frame are in view on
/// `room` points, and how high their frames are: rows are whole, so the last
/// one in view is not cut.
pub fn whole_rows(room: f32, rows: usize, extra: f32) -> f32 {
    let fits = ((room / (LEAST_FRAME + extra)).floor() as usize).clamp(1, rows.max(1));
    (room / fits as f32 - extra)
        .clamp(LEAST_FRAME, 160.)
        .floor()
}

/// The names of the curves with their colours in one line; a click hides a
/// curve or shows it again. Returns which are shown.
pub fn names<const N: usize>(
    ui: &mut egui::Ui,
    salt: &'static str,
    curves: [(&str, egui::Color32); N],
) -> [bool; N] {
    let id = egui::Id::new(("wave_plots_names", salt));
    let mut hidden: [bool; N] = [false; N];
    for (k, hidden) in hidden.iter_mut().enumerate() {
        *hidden = ui.data(|d| d.get_temp(id.with(k))).unwrap_or(false);
    }
    let muted = crate::tokens::palette(ui.ctx()).text_disabled;
    for (k, (name, color)) in curves.into_iter().enumerate() {
        let text = egui::RichText::new(name);
        let text = if hidden[k] { text.color(muted) } else { text };
        let line = ui
            .allocate_exact_size(
                egui::vec2(crate::tokens::L, crate::tokens::L),
                egui::Sense::click(),
            )
            .0;
        ui.painter().hline(
            line.x_range(),
            line.center().y,
            egui::Stroke::new(2., if hidden[k] { muted } else { color }),
        );
        let label = ui
            .add(
                egui::Label::new(text)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            )
            .on_hover_text("Click to hide or show this curve");
        if label.clicked() {
            hidden[k] = !hidden[k];
            ui.data_mut(|d| d.insert_temp(id.with(k), hidden[k]));
        }
    }
    hidden.map(|h| !h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fault 201: where fewer samples than points are in view, every
    /// one of them is drawn; the whole view keeps the spikes.
    #[test]
    fn a_zoomed_curve_shows_every_sample() {
        let mut values: Vec<f64> = (0..100_000).map(|k| (k as f64 * 0.9).sin()).collect();
        values[70_001] = 9.;
        let mut curve = Curve::new(values.clone(), 0.5, 0.25);
        let all = curve.points([f64::NEG_INFINITY, f64::INFINITY]);
        assert!(all.len() <= MAX_POINTS);
        assert!(all.contains(&[0.5 + 70_001. * 0.25, 9.]));
        assert!(all.windows(2).all(|w| w[0][0] < w[1][0]));
        let part = curve.points([curve.at(5000), curve.at(5100)]);
        let expected: Vec<[f64; 2]> = (4999..=5101)
            .map(|k| [0.5 + k as f64 * 0.25, values[k]])
            .collect();
        assert_eq!(part, expected);
        // Nothing in view, and one gap in the samples.
        assert!(curve.points([-9., -8.]).len() <= 1);
        let mut gap = Curve::new(vec![1., f64::NAN, 3.], 0., 1.);
        assert_eq!(gap.points([0., 2.]), [[0., 1.], [2., 3.]]);
        let [low, high] = limits([&curve, &gap]);
        assert!((-1. ..-0.999).contains(&low) && high == 9.);
    }
    /// Fault 202: a curve around zero has its zero and a number on each
    /// side, on the lowest frame and for every size of the curve.
    #[test]
    fn low_axes_have_three_plain_numbers() {
        for k in 0..400 {
            let far = 1.234e-7 * 1.1_f64.powi(k);
            let range = [-1.1 * far, 1.1 * far];
            for room in [f64::from(LEAST_FRAME), 100., 160.] {
                let step = plain_step(range, room, number_room(room)).unwrap();
                let numbers = matrust::plot::axis_numbers(range, step);
                assert!(numbers.len() >= 3, "{far} on {room}: {numbers:?}");
                let below = numbers.iter().any(|v| *v < 0.);
                let above = numbers.iter().any(|v| *v > 0.);
                assert!(below && above && numbers.contains(&0.), "{numbers:?}");
                assert!(step / (range[1] - range[0]) * room >= LEAST_STEP);
                // The text says the number, in a few characters.
                for v in numbers {
                    let text = axis_number(v, step, range[1]);
                    let read: f64 = text.parse().unwrap();
                    assert!((read - v).abs() <= 1e-9 * step, "{text} for {v}");
                    assert!(text.len() <= 8, "{text}");
                }
            }
        }
    }
    #[test]
    fn a_logarithmic_axis_counts_one_two_five() {
        let texts = |range: [f64; 2], room| -> Vec<String> {
            let (_, values) = decades(range.map(f64::log10), room);
            values.into_iter().map(decade_number).collect()
        };
        assert_eq!(texts([0.9, 60.], 200.), ["1", "2", "5", "10", "20", "50"]);
        assert_eq!(texts([1500., 6000.], 200.), ["2000", "5000"]);
        assert_eq!(texts([3e-4, 0.5], 200.), ["0.001", "0.01", "0.1"]);
        assert_eq!(texts([9e-5, 3e-4], 200.), ["1e-4", "2e-4"]);
    }
    #[test]
    fn a_flat_curve_has_an_axis_from_zero() {
        let flat = |v: f64| limits([&Curve::new(vec![v; 4], 0., 1.)]);
        assert_eq!(flat(0.), [0., 1.]);
        assert_eq!(flat(-3.), [-3., 0.]);
        assert_eq!(limits([]), [0., 1.]);
    }
    #[test]
    fn rows_are_whole() {
        for (room, rows) in [(420_f32, 11), (300., 5), (900., 4), (50., 3)] {
            let height = whole_rows(room, rows, 24.);
            assert!((LEAST_FRAME..=160.).contains(&height));
            let shown = room / (height + 24.);
            // Whole rows fill the room, or every row is there.
            let filled = (shown - shown.round()).abs() < 0.05;
            assert!(
                filled || shown >= rows as f32 || shown < 1.,
                "{room}: {shown}"
            );
        }
    }
}
