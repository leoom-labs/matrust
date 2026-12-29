use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum AxisScale {
    #[default]
    Linear,
    Log,
}
impl AxisScale {
    pub fn validate_limits(self, range: [f64; 2]) -> Result<()> {
        super::validate_limits(range)?;
        if self == Self::Log && !(range[0] > 0. || range[1] < 0.) {
            return Err("Logarithmic limits must have the same nonzero sign".into());
        }
        if self == Self::Log && range[0].abs().log10() == range[1].abs().log10() {
            return Err("Logarithmic limits are too close to represent".into());
        }
        Ok(())
    }
    pub fn validate_axis_limits(self, range: [f64; 2]) -> Result<()> {
        super::validate_axis_limits(range)?;
        if range[0].is_finite() && range[1].is_finite() {
            return self.validate_limits(range);
        }
        if self == Self::Log {
            if range[0].is_finite() && range[0] <= 0. && range[1] == f64::INFINITY {
                return Err("Logarithmic limits must have the same nonzero sign".into());
            }
            if range[1].is_finite() && range[1] >= 0. && range[0] == f64::NEG_INFINITY {
                return Err("Logarithmic limits must have the same nonzero sign".into());
            }
        }
        Ok(())
    }
}

/// Monotonic display transform. Negative-only logarithmic axes retain data order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisTransform {
    pub scale: AxisScale,
    pub negative: bool,
}
impl AxisTransform {
    pub fn accepts(self, value: f64) -> bool {
        value.is_finite()
            && (self.scale == AxisScale::Linear
                || if self.negative {
                    value < 0.
                } else {
                    value > 0.
                })
    }
    pub fn forward(self, value: f64) -> f64 {
        if !self.accepts(value) {
            return f64::NAN;
        }
        match (self.scale, self.negative) {
            (AxisScale::Linear, _) => value,
            (_, false) => value.log10(),
            (_, true) => -(-value).log10(),
        }
    }
    pub fn inverse(self, value: f64) -> f64 {
        if self.scale == AxisScale::Linear {
            return value;
        }
        let exponent = if self.negative { -value } else { value };
        let result = 10_f64
            .powf(exponent.clamp(f64::from_bits(1).log10(), f64::MAX.log10()))
            .clamp(f64::from_bits(1), f64::MAX);
        if self.negative { -result } else { result }
    }
    pub fn label(self, display: f64) -> String {
        let value = self.inverse(display);
        if value.abs() >= 1e5 || (value != 0. && value.abs() < 1e-3) {
            if self.scale == AxisScale::Log && (display - display.round()).abs() < 1e-10 {
                format!(
                    "{}1e{:.0}",
                    if self.negative { "-" } else { "" },
                    if self.negative { -display } else { display }
                )
            } else {
                format!("{value:.3e}")
            }
        } else {
            format!("{value:.5}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned()
        }
    }
    /// Bounded logarithmic ticks in display coordinates, including narrow zooms.
    pub fn ticks(self, range: [f64; 2]) -> Vec<f64> {
        if !range.iter().all(|x| x.is_finite()) || range[0] >= range[1] {
            return Vec::new();
        }
        let span = range[1] - range[0];
        if !span.is_finite() {
            return Vec::new();
        }
        if span < 1. {
            return (0..=5).map(|i| range[0] + span * i as f64 / 5.).collect();
        }
        let step = (span / 8.).ceil().max(1.);
        let first = (range[0] / step).ceil() * step;
        (0..=9)
            .map(|i| first + i as f64 * step)
            .filter(|x| *x <= range[1] + step * 1e-9)
            .collect()
    }
}

/// Step between the numbers of a linear axis: the smallest 1, 2 or 5 times a
/// power of ten that leaves at most ten intervals on `span` and that `fits`
/// accepts (room for the text of each number).
pub fn number_step(span: f64, fits: impl Fn(f64) -> bool) -> Option<f64> {
    if !(span.is_finite() && span > 0.) {
        return None;
    }
    // The slack keeps ten intervals of 50 on a span of 500.00000001.
    let target = span / 10. * (1. - 1e-9);
    let exponent = target.log10().floor();
    if !exponent.is_finite() {
        return None;
    }
    (0..30)
        .map(|i| {
            let factor = [1., 2., 5.][i % 3];
            // Parsing gives the closest value to 1e-1; powf does not always.
            let power = format!("1e{}", exponent as i64 + (i / 3) as i64);
            factor * power.parse::<f64>().unwrap_or(0.)
        })
        .find(|step| *step > 0. && step.is_finite() && *step >= target && fits(*step))
}

/// `count` steps of [`number_step`] as the closest double: 3 x 0.2 is 0.6.
fn step_multiple(count: f64, step: f64) -> f64 {
    let digits = -step.log10().floor();
    let value = if (1. ..=22.).contains(&digits) {
        let power = 10_f64.powi(digits as i32);
        count * (step * power).round() / power
    } else {
        count * step
    };
    value + 0. // no negative zero
}

/// Automatic limits that go on to the next number of the axis on both sides
/// (MATLAB `XLimitMethod` 'tickaligned'): 0.4 to 9.7 becomes 0 to 10. The step
/// is the one an axis with enough room shows, so both ends carry a number.
/// `range` is increasing and finite; it is never made smaller.
pub fn tick_aligned_limits(range: [f64; 2], axis: AxisTransform) -> [f64; 2] {
    let [low, high] = range;
    let result = if axis.scale == AxisScale::Log {
        let shown = range.map(|v| axis.forward(v));
        let Some(ends) = aligned_decades(shown) else {
            return range;
        };
        ends.map(|exponent| {
            let magnitude = if axis.negative { -exponent } else { exponent };
            let value = format!("1e{magnitude}").parse().unwrap_or(f64::NAN);
            if axis.negative { -value } else { value }
        })
    } else {
        // The slack keeps an end that rounding puts just past a number.
        let count = |value: f64, step: f64, up: f64| {
            let exact = value / step * up;
            (exact - (exact.abs() * 1e-15).max(1e-9)).ceil() * up
        };
        let counts = |step| [count(low, step, -1.), count(high, step, 1.)];
        let fits = |step: f64| {
            let [first, last] = counts(step);
            last - first <= 10.
        };
        let Some(step) = number_step(high - low, fits) else {
            return range;
        };
        let counts = counts(step);
        if counts.iter().any(|count| count.abs() > 1e13) {
            return range;
        }
        counts.map(|count| step_multiple(count, step))
    };
    let accepted = |value: f64, fallback: f64| if axis.accepts(value) { value } else { fallback };
    [
        accepted(result[0], low).min(low),
        accepted(result[1], high).max(high),
    ]
}

/// Whole decades around a logarithmic range in display coordinates, on the
/// decade step of [`AxisTransform::ticks`]. None keeps a range that would
/// fill less than a tenth of them.
fn aligned_decades([low, high]: [f64; 2]) -> Option<[f64; 2]> {
    if !(low.is_finite() && high.is_finite() && low < high) {
        return None;
    }
    let mut ends = [(low + 1e-9).floor(), (high - 1e-9).ceil()];
    for _ in 0..4 {
        let step = ((ends[1] - ends[0]) / 8.).ceil().max(1.);
        ends = [
            (ends[0] / step).floor() * step + 0.,
            (ends[1] / step).ceil() * step + 0.,
        ];
    }
    (high - low >= 0.1 * (ends[1] - ends[0])).then_some(ends)
}

/// The multiples of `step` on `range`. A multiple that rounding puts just
/// outside an end still counts, so an axis from 24 to 26 keeps its 26.
pub fn axis_numbers(range: [f64; 2], step: f64) -> Vec<f64> {
    let first = (range[0] / step - 1e-6).ceil();
    let last = (range[1] / step + 1e-6).floor();
    if !(first.is_finite() && last.is_finite()) || last < first || last - first > 1000. {
        return Vec::new();
    }
    (0..=(last - first) as usize)
        .map(|i| (first + i as f64) * step)
        .collect()
}

/// Most minor grid lines one axis draws; a denser request draws none.
pub const MAX_MINOR_TICKS: usize = 512;
/// MATLAB's default `MinorGridAlpha` (the major `GridAlpha` default is 0.15).
pub const MINOR_GRID_ALPHA: f64 = 0.25;

/// Minor tick positions in display coordinates, major positions excluded.
/// Octave's rule (`calc_ticks_and_lims`): four minor ticks per linear major
/// interval, i.e. every `major_step / 5`, continued to both axis ends; on a
/// logarithmic axis 2..9 x each decade, or the skipped integer decades when
/// the major step spans several decades. `major_step` is the linear major
/// spacing; logarithmic axes take their decade step from
/// [`AxisTransform::ticks`] and ignore it.
pub fn minor_ticks(axis: AxisTransform, display: [f64; 2], major_step: f64) -> Vec<f64> {
    let [low, high] = display;
    if !(low.is_finite() && high.is_finite() && low < high) {
        return Vec::new();
    }
    let multiples = |step: f64, every: f64| -> Vec<f64> {
        // Indices i * step inside the range; i a multiple of `every` is major.
        // The slack keeps an end position that rounding puts just outside.
        let first = (low / step - 1e-9).ceil();
        let last = (high / step + 1e-9).floor();
        if !(first.is_finite() && last.is_finite()) || last - first > MAX_MINOR_TICKS as f64 {
            return Vec::new();
        }
        (0..=(last - first).max(-1.) as i64)
            .map(|k| first + k as f64)
            .filter(|i| i.rem_euclid(every) != 0.)
            .map(|i| i * step)
            .collect()
    };
    if axis.scale == AxisScale::Linear {
        let step = major_step / 5.;
        return if step.is_finite() && step > 0. {
            multiples(step, 5.)
        } else {
            Vec::new()
        };
    }
    let span = high - low;
    let decades = if span < 1. {
        1.
    } else {
        (span / 8.).ceil().max(1.)
    };
    if decades > 1. {
        return multiples(1., decades);
    }
    // Display is +-log10|v|; walk magnitudes upward and mirror back.
    let (a, b) = if axis.negative {
        (-high, -low)
    } else {
        (low, high)
    };
    let mut values: Vec<f64> = (a.floor() as i64..=b.floor() as i64)
        .flat_map(|e| (2..=9).map(move |k| e as f64 + f64::from(k).log10()))
        .filter(|m| (a..=b).contains(m))
        .map(|m| if axis.negative { -m } else { m })
        .collect();
    values.sort_by(f64::total_cmp);
    values
}
