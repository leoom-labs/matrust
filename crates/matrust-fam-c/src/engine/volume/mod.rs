pub mod coneplot;
pub mod contourslice;
pub(super) mod data;
pub mod iso;
#[path = "iso_table.rs"]
pub(super) mod iso_table;
pub mod show;
pub mod slice;
pub mod slice_viewer;

/// `Engine::eval_outputs` branch (src/engine.rs), entry `volume` of
/// `family_registry::OUTPUTS_RUN_4`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, profiler, string_class, volume};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && (volume::iso::handles(name) || volume::slice_viewer::handles(name))
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = string_class::arguments(engine, name, args, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            if volume::slice_viewer::handles(name) {
                volume::slice_viewer::call(engine, name, &values, count, out)
            } else {
                volume::iso::call(engine, name, &values, count, out)
            }
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `volume:2` of
/// `family_registry::OUTPUTS_RUN_7`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch_2(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    _out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, volume};
    let count = targets.len();
    if let Expr::Name(name) = expression
        && name == "flow"
        && count > 1
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let outputs = volume::data::call(engine, name, &[], count)?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
