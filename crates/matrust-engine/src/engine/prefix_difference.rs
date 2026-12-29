//! Stream the first differences of cumulative vector operations directly
//! into the result. Keep every rounded prefix, including the first sample.
use super::{Engine, Expr, Matrix, Result, core_fast_enabled, dispatch_trace};

pub(super) fn evaluate(engine: &mut Engine, args: &[Expr]) -> Result<Option<Matrix>> {
    let [Expr::Call(scan, inputs)] = args else {
        return Ok(None);
    };
    let [Expr::Name(name)] = inputs.as_slice() else {
        return Ok(None);
    };
    let product = match scan.as_str() {
        "cumsum" => false,
        "cumprod" => true,
        _ => return Ok(None),
    };
    let Some(x) = engine.variables.get(name) else {
        return Ok(None);
    };
    if x.len() < 8192
        || (x.rows() != 1 && x.cols() != 1)
        || x.is_nd()
        || x.is_gpu()
        || x.rows().checked_mul(x.cols()) != Some(x.len())
        || name == "end"
        || engine.container_variables.contains_key(name)
        || engine.logical_variables.contains_key(name)
        || engine.complex_variables.contains_key(name)
        || engine.contains_array(scan)
        || engine.evaluation_depth >= 127
        || engine.debug.armed
        || engine.debug.paused
        || engine.debug.event_naninf
        || engine.profiler.enabled
        || engine.probe_mode
        || dispatch_trace::enabled()
        || !core_fast_enabled()
    {
        return Ok(None);
    }
    // Let ordinary evaluation report budget errors at the original node.
    let x = x.clone();
    if engine
        .limits
        .evaluation_units
        .is_some_and(|limit| engine.evaluated_elements.saturating_add(2 * x.len() - 1) > limit)
    {
        return Ok(None);
    }
    for function in [scan.as_str(), "diff"] {
        if engine.lg3_builtin_only(function)
            || !matches!(engine.resolve_function(function), Ok(None))
        {
            return Ok(None);
        }
    }

    let mut prefix = x.data()[0];
    let n = x.len() - 1;
    let mut result = Vec::new();
    result
        .try_reserve_exact(n)
        .map_err(|_| "Cannot allocate transform output")?;
    for chunk in x.data()[1..].chunks(8192) {
        engine.check_cancel()?;
        prefix = if product {
            append_differences::<true>(&mut result, chunk, prefix)
        } else {
            append_differences::<false>(&mut result, chunk, prefix)
        };
    }
    engine.charge(x.len())?; // The shared read is free. eval charges diff.
    let (rows, cols) = if x.rows() == 1 { (1, n) } else { (n, 1) };
    Matrix::from_column_vec(rows, cols, result).map(Some)
}

// Pass the running value by value across chunks. A mutable capture in
// Vec::extend can spill and reload the prefix on every element. Keep one
// rounded prefix per sample, with no regrouping of additions or products.
fn append_differences<const PRODUCT: bool>(
    output: &mut Vec<f64>,
    values: &[f64],
    mut prefix: f64,
) -> f64 {
    for &value in values {
        let previous = prefix;
        if PRODUCT {
            prefix *= value;
        } else {
            prefix += value;
        }
        output.push(prefix - previous);
    }
    prefix
}
