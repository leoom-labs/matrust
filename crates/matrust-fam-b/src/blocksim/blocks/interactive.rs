//! Interactive blocks (stage 3 g): Slider Gain and Manual Switch.
//! Behaviour follows the public Simulink block reference pages:
//! - Slider Gain (Math Operations): `y = Gain .* u`, element-wise, with dialog
//!   parameters `Gain` (default 1), `Low` (0), `High` (2).
//! - Manual Switch (Signal Routing): 2 direct-feedthrough inputs, 1 output,
//!   parameter `sw` `'1'` (top input passes, default) or `'0'` (bottom), no
//!   zero crossing.
use super::Params;
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::live::Tune;
use crate::blocksim::signal::{Dims, Signal, at, expand};

/// Slider Gain: element-wise `y = Gain .* u`, live-tunable `Gain`.
pub struct SliderGain {
    k: Signal,
    low: f64,
    high: f64,
}

impl SliderGain {
    pub fn new(p: &mut Params) -> R<Self> {
        let low = p.scalar("Low")?;
        let high = p.scalar("High")?;
        if !low.is_finite() {
            return Err("parameter 'Low' must be a finite scalar".into());
        }
        if !high.is_finite() {
            return Err("parameter 'High' must be a finite scalar".into());
        }
        if low > high {
            return Err(format!(
                "parameter 'Low' ({low}) must be less than or equal to 'High' ({high})"
            ));
        }
        let k = p.finite("Gain")?;
        Ok(Self { k, low, high })
    }
}

impl SimBlock for SliderGain {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs[0];
        let k_dims = Dims::of_param(self.k.rows, self.k.cols, true);
        let out =
            expand(k_dims, u).map_err(|e| format!("{e} (the gain has dimensions {k_dims})"))?;
        Ok(vec![out])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![inputs.first().copied().unwrap_or(false)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, u_im) = (c.u(0), c.u_im(0));
        let (y, y_im) = c.y_parts(0);
        for (i, y) in y.iter_mut().enumerate() {
            *y = at(&self.k.data, i) * at(u, i);
        }
        if !y_im.is_empty() {
            for (i, y) in y_im.iter_mut().enumerate() {
                *y = at(&self.k.data, i) * at(u_im, i);
            }
        }
        Ok(())
    }
    fn tune(&mut self, tune: &Tune) -> R<Option<String>> {
        if !tune.param.eq_ignore_ascii_case("Gain") {
            return Err(format!(
                "parameter '{}' of Slider Gain cannot be tuned while the simulation is running",
                tune.param
            ));
        }
        let (rows, cols, data) = tune.value.as_real_numeric()?;
        if rows != self.k.rows || cols != self.k.cols {
            return Err(format!(
                "cannot tune 'Gain' from {}x{} to {rows}x{cols}: parameter size cannot change during a run",
                self.k.rows, self.k.cols
            ));
        }
        self.k.data.copy_from_slice(&data);
        for &v in &data {
            if v < self.low {
                self.low = v;
            }
            if v > self.high {
                self.high = v;
            }
        }
        Ok(None)
    }
}

/// Manual Switch: selects input 1 (`sw == '1'`, top, default) or input 2
/// (`sw == '0'`, bottom). Direct feedthrough, no zero crossing, live-tunable `sw`.
pub struct ManualSwitch {
    /// True when `sw == '1'` (top input 0 passes); false when `sw == '0'` (bottom input 1).
    top: bool,
    rate: SampleTime,
}

/// Validates and canonicalizes Manual Switch's `sw` dialog setting (`'0'` or
/// `'1'`), shared between compile (`ManualSwitch::new`) and live tuning so a
/// live tune never persists text that compile would reject.
fn parse_sw_text(raw: &str) -> R<(bool, &'static str)> {
    match raw.trim() {
        "0" => Ok((false, "0")),
        "1" => Ok((true, "1")),
        other => Err(format!(
            "invalid setting '{other}' for parameter 'sw': use '0' or '1'"
        )),
    }
}

impl ManualSwitch {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("varsize")?;
        let (top, _) = parse_sw_text(p.text("sw")?)?;
        let rate = p.sample_time("SampleTime")?;
        Ok(Self { top, rate })
    }
}

impl SimBlock for ManualSwitch {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let out = expand(inputs[0], inputs[1])?;
        Ok(vec![out])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![inputs.iter().any(|&c| c)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let idx = usize::from(!self.top);
        let (u, u_im) = (c.u(idx), c.u_im(idx));
        let (y, y_im) = c.y_parts(0);
        for (i, dst) in y.iter_mut().enumerate() {
            *dst = at(u, i);
        }
        if !y_im.is_empty() {
            if u_im.is_empty() {
                y_im.fill(0.0);
            } else {
                for (i, dst) in y_im.iter_mut().enumerate() {
                    *dst = at(u_im, i);
                }
            }
        }
        Ok(())
    }
    fn tune(&mut self, tune: &Tune) -> R<Option<String>> {
        if !tune.param.eq_ignore_ascii_case("sw") {
            return Err(format!(
                "parameter '{}' of Manual Switch cannot be tuned while the simulation is running",
                tune.param
            ));
        }
        let (next, canonical) = parse_sw_text(&tune.text)?;
        self.top = next;
        Ok(Some(canonical.to_string()))
    }
}
