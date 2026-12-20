//! Stage 4 piece s4g: `Enumerated Constant` (Sources) block.
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/enumeratedconstant.html
//! - https://www.mathworks.com/help/simulink/slref/simulink.intenumtype.html
use super::Params;
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::diagram::Loaded;
use crate::blocksim::signal::{DType, Dims};
use std::sync::Arc;

/// `Enumerated Constant` (Sources): outputs a resolved integer-backed
/// enumeration constant with its underlying integer `DType` and dimensions.
pub struct EnumeratedConstant {
    data: Arc<Loaded>,
    dtype: DType,
    rate: SampleTime,
}

impl EnumeratedConstant {
    pub fn new(p: &mut Params) -> R<Self> {
        let rate = p.sample_time("SampleTime")?;
        let data = p.rec.loaded.clone().ok_or_else(|| {
            "Enumerated Constant: enumeration value was not resolved before compilation".to_string()
        })?;
        let dtype = data.dtype.ok_or_else(|| {
            "Enumerated Constant: underlying integer data type was not resolved before compilation"
                .to_string()
        })?;
        if !dtype.is_integer() {
            return Err(format!(
                "Enumerated Constant: underlying data type '{}' must be an integer type",
                dtype.name()
            ));
        }
        if data.data.is_empty() || data.dims.len() != data.data.len() {
            return Err("Enumerated Constant: resolved enumeration value is empty".into());
        }
        Ok(Self { data, dtype, rate })
    }
}

impl SimBlock for EnumeratedConstant {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.data.dims])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![self.dtype]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        c.y(0).copy_from_slice(&self.data.data);
        Ok(())
    }
}
