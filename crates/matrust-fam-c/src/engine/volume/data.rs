//! Entry for the bare `flow` statement with several outputs (engine.rs); the
//! volume data functions are in `sci_more::volume_data` (interp3 sampling for
//! coneplot and slice too).
pub(super) use super::super::sci_more::volume_data::interp;
use super::super::{Engine, Value};
use crate::Result;

pub(in crate::engine) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    super::super::sci_more::volume_data::call(e, name, args, count)
}
