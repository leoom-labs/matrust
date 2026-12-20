//! Discrete blocks: Unit Delay.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::signal::{Dims, Signal, at};

/// Unit Delay: outputs its state (the input of the previous sample hit,
/// `InitialCondition` at first) and stores the input at each hit.
pub struct UnitDelay {
    initial: Signal,
    width: usize,
    rate: SampleTime,
}

impl UnitDelay {
    pub fn new(p: &mut Params) -> R<Self> {
        let initial = p.finite("InitialCondition")?;
        let rate = p.sample_time("SampleTime")?;
        if matches!(rate, SampleTime::Continuous | SampleTime::Constant) {
            return Err(
                "parameter 'SampleTime' must be a discrete sample time or -1 (inherited)".into(),
            );
        }
        Ok(Self {
            width: initial.len(),
            initial,
            rate,
        })
    }
}

impl SimBlock for UnitDelay {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn n_dstates(&self) -> usize {
        self.width
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        for (i, x) in xd.iter_mut().enumerate() {
            *x = at(&self.initial.data, i);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..self.width {
            let x = at(c.xd, i);
            c.y(0)[i] = x;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, x) in c.xd.iter_mut().enumerate() {
            *x = at(u, i);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::block;
    use super::*;

    #[test]
    fn the_state_starts_at_the_initial_condition() {
        let path = "simulink/Discrete/Unit Delay";
        let mut d = block(
            path,
            &[("InitialCondition", "[1 2]"), ("SampleTime", "0.5")],
        )
        .unwrap();
        assert_eq!(d.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(2)]);
        assert_eq!(d.n_dstates(), 2);
        let mut xd = [0.; 2];
        d.init(&mut [], &mut xd);
        assert_eq!(xd, [1., 2.]);
        assert_eq!(
            d.sample_time(),
            SampleTime::Discrete {
                period: 0.5,
                offset: 0.
            }
        );
        assert_eq!(d.ports().inputs, [false]);
        let e = block(path, &[("SampleTime", "0")]).err().unwrap();
        assert!(e.contains("discrete sample time"), "{e}");
    }
}
