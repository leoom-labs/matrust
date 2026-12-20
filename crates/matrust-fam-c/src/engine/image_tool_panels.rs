//! Image display tool panels and interactive view tools.
//!
//! Shared dispatch module for Stage 4 panel pieces:
//! - `views`: `imscrollpanel`, `imoverview`, `imoverviewpanel`, `imcontrast`,
//!   `imcolormaptool`, `iptgetapi`.
//! - `pixels`: `impixelinfo`, `impixelinfoval`, `impixelregion`,
//!   `impixelregionpanel`, `immagbox`.
use super::{Engine, Execution, Value};
use crate::Result;

mod pixels;
mod views;

pub use pixels::{has_active_pixel_tools, update_pixel_tools_at, update_pixel_tools_for_axes};

/// Per-engine state for image tool panels.
#[derive(Clone, Default)]
pub struct State {
    views: views::ViewsState,
    pixels: pixels::PixelsState,
}

fn state(e: &Engine) -> &State {
    e.ext_ref::<State>()
}

fn state_mut(e: &mut Engine) -> &mut State {
    e.ext_or_default::<State>()
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "imscrollpanel"
            | "imoverview"
            | "imoverviewpanel"
            | "imcontrast"
            | "imcolormaptool"
            | "iptgetapi"
            | "impixelinfo"
            | "impixelinfoval"
            | "impixelregion"
            | "impixelregionpanel"
            | "immagbox"
    )
}

/// Statement-level calls that may run with zero outputs (setting no `ans`).
pub fn statement(name: &str) -> bool {
    matches!(
        name,
        "imscrollpanel"
            | "imoverview"
            | "imoverviewpanel"
            | "imcontrast"
            | "imcolormaptool"
            | "impixelinfo"
            | "impixelinfoval"
            | "impixelregion"
            | "impixelregionpanel"
            | "immagbox"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if matches!(
        name,
        "impixelinfo" | "impixelinfoval" | "impixelregion" | "impixelregionpanel" | "immagbox"
    ) {
        return pixels::call(e, name, args, count, out);
    }
    views::call(e, name, args, count, out)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_tool_panels` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_tool_panels, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_tool_panels::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_tool_panels::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
