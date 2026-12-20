//! Stage 2 piece e1 blocks: Stop Simulation
//! (https://www.mathworks.com/help/simulink/slref/stopsimulation.html).
use super::super::block::{Ctx, Ports, R, SampleTime, SimBlock};
use super::super::signal::Dims;

/// Stop Simulation: when any element of its input is nonzero at a major
/// step, the run completes that step and stops (tout ends at that time).
#[derive(Default)]
pub struct StopSimulation {
    stop: bool,
}

impl SimBlock for StopSimulation {
    fn ports(&self) -> Ports {
        Ports::sink(1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(Vec::new())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if c.major && c.u(0).iter().any(|v| *v != 0.) {
            self.stop = true;
        }
        Ok(())
    }
    fn stop_requested(&self) -> bool {
        self.stop
    }
}
