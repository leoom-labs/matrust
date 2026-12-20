//! Stage 2 piece e2 blocks: Data Type Conversion
//! (https://www.mathworks.com/help/simulink/slref/datatypeconversion.html).
//! The data type itself is the engine's: the output port gets the type of
//! 'OutDataTypeStr' (the input's type for 'Inherit: ...') and the solver
//! rounds and saturates or wraps by 'RndMeth' and
//! 'SaturateOnIntegerOverflow' after `outputs`.
use super::super::block::{Ctx, Ports, R, SampleTime, SimBlock};
use super::super::signal::Dims;
use super::Params;

/// Data Type Conversion: the output is the input in the output data type.
/// 'Real World Value (RWV)' and 'Stored Integer (SI)' give the same values
/// for the built-in types (no scaling: the stored integer is the value);
/// fixed-point types are refused when the model compiles.
pub struct DataTypeConversion {
    rate: SampleTime,
}

impl DataTypeConversion {
    pub fn new(p: &mut Params) -> R<Self> {
        p.choice(
            "ConvertRealWorld",
            &["Real World Value (RWV)", "Stored Integer (SI)"],
        )?;
        p.flag("LockScale")?;
        p.default_only("OutMin")?;
        p.default_only("OutMax")?;
        Ok(Self {
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for DataTypeConversion {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs.first().copied().unwrap_or(Dims::SCALAR)])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let y = c.y(0);
        let n = y.len().min(u.len());
        y[..n].copy_from_slice(&u[..n]);
        Ok(())
    }
}
