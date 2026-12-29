//! Curves drawn with all their samples when only a part of them is in view.
//! The prepared geometry of a long curve is thinned for the whole curve; a
//! zoomed view thins the samples of its own x range instead.
use egui_plot::PlotPoint;
use matrust::plot::{Axes, AxisTransform, PlotKind};

/// Samples one series may keep: enough for a line as wide as the screen. The
/// whole figure shares the second number, so many lines stay fast to draw.
const SERIES_POINTS: usize = 8192;
const FIGURE_POINTS: usize = 65536;
pub(super) fn series_budget(series: usize) -> usize {
    (FIGURE_POINTS / series.max(1)).min(SERIES_POINTS)
}

/// The curves of one frame: prepared geometry, or finer geometry for the view.
#[derive(Default)]
pub(super) struct Refined(Vec<Option<Finer>>);

/// The points of one series and, for a scatter series, their sample numbers.
type Finer = (Vec<PlotPoint>, Option<Vec<usize>>);

impl Refined {
    /// `x` holds the shown limits in data units; None shows the whole curves.
    pub fn new(
        axes: &Axes,
        prepared: &[Vec<PlotPoint>],
        transforms: [AxisTransform; 2],
        x: Option<[f64; 2]>,
    ) -> Self {
        let Some(x) = x.filter(|_| !axes.is_3d() && !axes.frame_hidden) else {
            return Self::default();
        };
        let budget = series_budget(axes.series.len());
        Self(
            axes.series
                .iter()
                .zip(prepared)
                .enumerate()
                .map(|(index, (series, whole))| {
                    let (part, indices) =
                        axes.display_series_points_in_view(index, budget, transforms, x)?;
                    let mut part: Vec<_> = part
                        .into_iter()
                        .map(|[x, y]| PlotPoint::new(x, y))
                        .collect();
                    let mut indices = indices;
                    keep_extremes(series.kind, whole, &mut part, indices.as_mut());
                    Some((part, indices))
                })
                .collect(),
        )
    }
    pub fn points<'a>(&'a self, index: usize, prepared: &'a [PlotPoint]) -> &'a [PlotPoint] {
        match self.0.get(index) {
            Some(Some((points, _))) => points,
            _ => prepared,
        }
    }
    /// The original sample numbers of a scatter series.
    pub fn indices<'a>(
        &'a self,
        index: usize,
        prepared: Option<&'a [Option<Vec<usize>>]>,
    ) -> Option<&'a [usize]> {
        match self.0.get(index) {
            Some(Some((_, indices))) => indices.as_deref(),
            _ => prepared
                .and_then(|all| all.get(index))
                .and_then(|v| v.as_deref()),
        }
    }
}

/// An axis with automatic limits still measures the whole curve: its outermost
/// samples follow as single points, outside the view and without a line.
fn keep_extremes(
    kind: PlotKind,
    whole: &[PlotPoint],
    part: &mut Vec<PlotPoint>,
    indices: Option<&mut Vec<usize>>,
) {
    if kind == PlotKind::Scatter && indices.is_none() {
        return;
    }
    let finite = || whole.iter().filter(|p| p.x.is_finite() && p.y.is_finite());
    let extremes = [
        finite().min_by(|a, b| a.x.total_cmp(&b.x)),
        finite().max_by(|a, b| a.x.total_cmp(&b.x)),
        finite().min_by(|a, b| a.y.total_cmp(&b.y)),
        finite().max_by(|a, b| a.y.total_cmp(&b.y)),
    ];
    let gap = PlotPoint::new(f64::NAN, f64::NAN);
    if let Some(indices) = indices {
        // Colors and sizes are looked up by sample number.
        let last = indices.last().copied().unwrap_or(0);
        for p in extremes.into_iter().flatten() {
            part.push(*p);
            indices.push(last);
        }
        return;
    }
    for p in extremes.into_iter().flatten() {
        match kind {
            // Stems come in threes: base, sample, gap.
            PlotKind::Stem => part.extend([gap, *p, gap]),
            // Stairs keep their samples at the even places.
            _ => part.extend([gap, *p]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::plot::Series;

    fn shake(n: usize) -> Vec<[f64; 2]> {
        (0..n)
            .map(|i| {
                let t = i as f64 / 1000.;
                [
                    t,
                    (2. * std::f64::consts::PI * 33. * t).sin() + 0.001 * i as f64,
                ]
            })
            .collect()
    }
    fn prepared(axes: &Axes) -> Vec<Vec<PlotPoint>> {
        let budget = series_budget(axes.series.len());
        axes.series
            .iter()
            .map(|s| {
                s.display_points(budget)
                    .into_iter()
                    .map(|[x, y]| PlotPoint::new(x, y))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_curve_keeps_its_share_when_a_figure_gets_more_lines() {
        for lines in 1..=8 {
            assert_eq!(series_budget(lines), 8192, "{lines} lines");
        }
        assert_eq!(series_budget(64), 1024);
    }

    #[test]
    fn a_zoomed_curve_is_drawn_with_every_sample_in_view() {
        let samples = shake(20000);
        let mut axes = Axes::default();
        axes.series
            .push(Series::new(samples.clone(), PlotKind::Line));
        let whole = prepared(&axes);
        assert!(whole[0].len() <= 8192);
        let none = Refined::new(&axes, &whole, Default::default(), None);
        assert_eq!(none.points(0, &whole[0]).len(), whole[0].len());
        let refined = Refined::new(&axes, &whole, Default::default(), Some([3., 3.1]));
        let drawn = refined.points(0, &whole[0]);
        // 101 samples in view and a neighbour on each side.
        for (p, sample) in drawn.iter().zip(&samples[2999..=3101]) {
            assert_eq!([p.x, p.y], *sample);
        }
        assert!(drawn[103].x.is_nan());
        // Automatic limits still measure the whole curve.
        let range = |points: &[PlotPoint]| {
            points
                .iter()
                .filter(|p| p.y.is_finite())
                .fold([f64::MAX, f64::MIN], |[lo, hi], p| {
                    [lo.min(p.y), hi.max(p.y)]
                })
        };
        assert_eq!(range(drawn), range(&whole[0]));
        assert!(drawn.len() < 120);
    }

    #[test]
    fn zoomed_markers_keep_their_sample_numbers() {
        let mut axes = Axes::default();
        axes.series
            .push(Series::new(shake(20000), PlotKind::Scatter));
        let whole = prepared(&axes);
        let refined = Refined::new(&axes, &whole, Default::default(), Some([3., 3.1]));
        let numbers = refined.indices(0, None).unwrap();
        assert_eq!(numbers.len(), refined.points(0, &whole[0]).len());
        assert_eq!(numbers[..101], (3000..=3100).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn zoomed_stairs_and_stems_keep_their_order() {
        let mut axes = Axes::default();
        axes.series
            .push(Series::new(shake(20000), PlotKind::Stairs));
        axes.series.push(Series::new(shake(20000), PlotKind::Stem));
        let whole = prepared(&axes);
        let refined = Refined::new(&axes, &whole, Default::default(), Some([3., 3.1]));
        // Samples of stairs sit at the even places, samples of stems second in each three.
        let stairs = refined.points(0, &whole[0]);
        assert!(stairs.iter().step_by(2).all(|p| p.x.is_finite()));
        assert_eq!(stairs[2].x, 3.);
        let stems = refined.points(1, &whole[1]);
        assert_eq!(stems.len() % 3, 0);
        assert!(stems.iter().skip(1).step_by(3).all(|p| p.x.is_finite()));
        assert_eq!([stems[0].y, stems[1].x], [0., 3.]);
    }
}
