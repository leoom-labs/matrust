//! eSFR sharpness plot: plotSFR.
//! Behaviour from the public MathWorks Image Processing Toolbox reference
//! page; built on the existing figure/subplot/plot/legend/label calls.
//!
//! Without Parent, plotSFR opens a new figure and tiles selected SFR rows or
//! aggregate orientations in a near-square subplot grid (at most 16 axes).

use super::image_basic as basic;
use super::image_color::{bounded, nums};
use super::{Engine, Execution, Value};
use crate::{Array, CellArray, Matrix, Result, TableArray};
use std::collections::HashSet;
use std::sync::Arc;

pub fn handles(name: &str) -> bool {
    name == "plotSFR"
}

/// Statement-level calls that run with no output (no `ans`).
pub fn statement(name: &str) -> bool {
    handles(name)
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    with_restore(e, |e| match name {
        "plotSFR" => plot_sfr(e, a, out),
        _ => Err(format!("{name}: unknown function")),
    })?;
    Ok(if count == 1 {
        vec![Value::Void]
    } else {
        vec![]
    })
}

/// Undo figure changes when drawing fails part-way.
fn with_restore<T>(e: &mut Engine, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let old = (e.current_figure, e.figure.clone(), e.other_figures.clone());
    let r = f(e);
    if r.is_err() {
        (e.current_figure, e.figure, e.other_figures) = old;
    }
    r
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn scalar(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}

fn row_vec(v: &[f64]) -> Value {
    Value::Matrix(Matrix::from_column_vec(1, v.len(), v.to_vec()).expect("row"))
}

fn lower(e: &Engine, name: &str, v: &Value) -> Result<String> {
    basic::text(e, v)
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| format!("{name}: expected a parameter name or option text"))
}

fn pairs<'a>(e: &Engine, name: &str, a: &'a [Value]) -> Result<Vec<(String, &'a Value)>> {
    if !a.len().is_multiple_of(2) {
        return Err(format!("{name}: expected name-value pairs"));
    }
    let mut out = Vec::with_capacity(a.len() / 2);
    for pair in a.as_chunks::<2>().0 {
        out.push((lower(e, name, &pair[0])?, &pair[1]));
    }
    Ok(out)
}

fn table_arg<'a>(name: &str, v: &'a Value, expected: &str) -> Result<&'a TableArray> {
    match v {
        Value::Container(Array::Table(t)) if !t.is_timetable() => {
            if t.height() > 4096 {
                return Err(format!(
                    "{name}: at most 4096 measurement rows are supported"
                ));
            }
            Ok(t)
        }
        _ => Err(format!("{name}: expected a {expected}")),
    }
}

fn numeric_col<'a>(name: &str, t: &'a TableArray, col: &str, expected: &str) -> Result<&'a [f64]> {
    let Some(idx) = t.index_of(col) else {
        return Err(format!("{name}: expected a {expected} (missing '{col}')"));
    };
    match t.column(idx) {
        Array::Numeric(m) if m.cols() == 1 && m.dims().len() == 2 => Ok(m.data()),
        _ => Err(format!(
            "{name}: expected column '{col}' to be a numeric column vector"
        )),
    }
}

fn cell_col<'a>(name: &str, t: &'a TableArray, col: &str, expected: &str) -> Result<&'a CellArray> {
    let Some(idx) = t.index_of(col) else {
        return Err(format!("{name}: expected a {expected} (missing '{col}')"));
    };
    match t.column(idx) {
        Array::Cell(c) => Ok(c),
        _ => Err(format!(
            "{name}: expected column '{col}' to be a cell array"
        )),
    }
}

fn string_col(name: &str, t: &TableArray, col: &str, expected: &str) -> Result<Vec<String>> {
    let Some(idx) = t.index_of(col) else {
        return Err(format!("{name}: expected a {expected} (missing '{col}')"));
    };
    match t.column(idx) {
        // One string per row: a 1-by-0 column must not reach the row lookups.
        Array::Str(s) if s.data().len() == t.height() => Ok(s
            .data()
            .iter()
            .map(|item| item.as_deref().unwrap_or("").to_owned())
            .collect()),
        _ => Err(format!(
            "{name}: expected column '{col}' to be a string array"
        )),
    }
}

fn subplot(
    e: &mut Engine,
    out: &mut Execution,
    rows: usize,
    cols: usize,
    idx: usize,
) -> Result<()> {
    e.call(
        "subplot",
        vec![scalar(rows as f64), scalar(cols as f64), scalar(idx as f64)],
        out,
    )?;
    Ok(())
}

fn labels(e: &mut Engine, out: &mut Execution, title: &str, x: &str, y: &str) -> Result<()> {
    e.call("title", vec![text(title)], out)?;
    e.call("xlabel", vec![text(x)], out)?;
    e.call("ylabel", vec![text(y)], out)?;
    Ok(())
}

fn plot_series_set(
    e: &mut Engine,
    out: &mut Execution,
    series: &[(&[f64], &[f64], &str, &str)],
    display_legend: bool,
) -> Result<()> {
    let mut handles = Vec::with_capacity(series.len());
    let mut names = Vec::with_capacity(series.len());
    for (k, &(x, y, spec, label)) in series.iter().enumerate() {
        e.check_cancel()?;
        if k > 0 {
            e.call("hold", vec![text("on")], out)?;
        }
        let h = e.call(
            "plot",
            vec![
                row_vec(x),
                row_vec(y),
                text(spec),
                text("DisplayName"),
                text(label),
            ],
            out,
        )?;
        handles.push(h);
        names.push(text(label));
    }
    if series.len() > 1 {
        e.call("hold", vec![text("off")], out)?;
    }
    if !display_legend {
        return Ok(());
    }
    let h = e.call("horzcat", handles, out)?;
    let cell_names = Value::Container(Array::Cell(CellArray::from_shared(
        1,
        names.len(),
        names
            .into_iter()
            .map(|v| match v {
                Value::Text(s) => Ok(Arc::new(Array::Character(crate::CharacterRow::from_text(
                    &s, &e.cancel,
                )?))),
                _ => unreachable!(),
            })
            .collect::<Result<Vec<_>>>()?,
        &e.cancel,
    )?));
    e.call(
        "legend",
        vec![h, cell_names, text("AutoUpdate"), text("off")],
        out,
    )?;
    Ok(())
}

// ----- plotSFR -----

fn parse_roi_indices(name: &str, v: &Value, table_rois: &[f64]) -> Result<Vec<usize>> {
    let dims = v.dims();
    if dims.iter().product::<usize>() == 0 {
        return Err(format!(
            "{name}: ROIIndex must be a non-empty vector of positive integers"
        ));
    }
    if dims.len() != 2 || (dims[0] != 1 && dims[1] != 1) || dims.iter().product::<usize>() > 4096 {
        return Err(format!(
            "{name}: ROIIndex must be a vector with at most 4096 entries"
        ));
    }
    let data = nums(name, v)?;
    if data.is_empty() {
        return Err(format!(
            "{name}: ROIIndex must be a non-empty vector of positive integers"
        ));
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(data.len());
    for raw in data {
        if !raw.is_finite() || raw < 1. || raw.fract() != 0. {
            return Err(format!(
                "{name}: ROIIndex must contain positive integer values"
            ));
        }
        let idx = raw as usize;
        if !seen.insert(idx) {
            continue;
        }
        let Some(pos) = table_rois.iter().position(|&r| r == idx as f64) else {
            return Err(format!(
                "{name}: ROIIndex {idx} not found in sharpness table"
            ));
        };
        rows.push(pos);
    }
    Ok(rows)
}

fn plot_sfr(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<()> {
    const F: &str = "plotSFR";
    const EXPECTED: &str = "sharpness table from measureSharpness";
    if a.is_empty() {
        return Err(format!("{F}: not enough input arguments"));
    }
    let t = table_arg(F, &a[0], EXPECTED)?;
    if t.height() == 0 {
        return Err(format!("{F}: sharpness table has no rows to plot"));
    }
    let sfr_cell = cell_col(F, t, "SFR", EXPECTED)?;
    let has_roi = t.index_of("ROI").is_some();
    let has_orientation = t.index_of("Orientation").is_some();
    if !has_roi && !has_orientation {
        return Err(format!(
            "{F}: expected a {EXPECTED} (missing 'ROI' or 'Orientation')"
        ));
    }

    let rois = if has_roi {
        Some(numeric_col(F, t, "ROI", EXPECTED)?)
    } else {
        None
    };
    let orientations = if !has_roi {
        Some(string_col(F, t, "Orientation", EXPECTED)?)
    } else {
        None
    };

    let mut roi_arg: Option<&Value> = None;
    let mut display_legend = true;
    let mut display_title = true;
    for (key, val) in pairs(e, F, &a[1..])? {
        match key.as_str() {
            "roiindex" => roi_arg = Some(val),
            "displaylegend" => display_legend = boolean(F, "displayLegend", val)?,
            "displaytitle" => display_title = boolean(F, "displayTitle", val)?,
            "parent" => return Err(format!("{F}: Parent is not supported yet")),
            _ => return Err(format!("{F}: unsupported option '{key}'")),
        }
    }

    let row_indices: Vec<usize> = match (rois, roi_arg) {
        (Some(table_rois), Some(v)) => parse_roi_indices(F, v, table_rois)?,
        (Some(_), None) => vec![0],
        _ => (0..t.height()).collect(),
    };

    let n = row_indices.len();
    if n > 16 {
        return Err(format!(
            "{F}: at most 16 ROI axes per call; select fewer ROIIndex values"
        ));
    }
    // Validate every curve and the cumulative drawing budget before opening a figure.
    let mut points = 0usize;
    for &row in &row_indices {
        e.check_cancel()?;
        let cell = sfr_cell.get_linear(row)?;
        let Array::Table(sub) = cell.as_ref() else {
            return Err(format!("{F}: expected SFR column entries to be tables"));
        };
        let freq = numeric_col(F, sub, "F", "SFR sub-table")?;
        if freq.is_empty() {
            return Err(format!("{F}: SFR sub-table has no frequency samples"));
        }
        let channels: &[&str] = if sub.index_of("SFR_R").is_some() {
            &["SFR_R", "SFR_G", "SFR_B", "SFR_Y"]
        } else if sub.index_of("SFR_I").is_some() {
            &["SFR_I"]
        } else {
            return Err(format!(
                "{F}: SFR sub-table must contain SFR_R/G/B/Y or SFR_I"
            ));
        };
        for col in channels {
            numeric_col(F, sub, col, "SFR sub-table")?;
        }
        points = points.saturating_add(freq.len().saturating_mul(channels.len()));
    }
    plot_budget(e, F, points)?;
    e.call("figure", vec![], out)?;
    let cols = (n as f64).sqrt().ceil() as usize;
    let rows = n.div_ceil(cols);

    for (k, &row_idx) in row_indices.iter().enumerate() {
        e.check_cancel()?;
        subplot(e, out, rows, cols, k + 1)?;
        let cell_val = sfr_cell.get_linear(row_idx)?;
        let Array::Table(sub) = cell_val.as_ref() else {
            return Err(format!("{F}: expected SFR column entries to be tables"));
        };
        let freq = numeric_col(F, sub, "F", "SFR sub-table")?;
        let channels: &[(&str, &str, &str)] = if sub.index_of("SFR_R").is_some() {
            &[
                ("SFR_R", "r", "Red Channel"),
                ("SFR_G", "g", "Green Channel"),
                ("SFR_B", "b", "Blue Channel"),
                ("SFR_Y", "k", "Luminance Channel"),
            ]
        } else {
            &[("SFR_I", "k", "Intensity Channel")]
        };
        let split = freq.iter().position(|&f| f > 0.5).unwrap_or(freq.len());
        let dashed: Vec<_> = channels
            .iter()
            .map(|(_, c, label)| (format!("{c}--"), format!("{label} Beyond Nyquist")))
            .collect();
        let mut series = Vec::with_capacity(2 * channels.len());
        for &(col, colour, label) in channels.iter().filter(|_| split > 0) {
            let y = numeric_col(F, sub, col, "SFR sub-table")?;
            series.push((&freq[..split], &y[..split], colour, label));
        }
        for (&(col, _, _), (spec, label)) in
            channels.iter().zip(&dashed).filter(|_| split < freq.len())
        {
            let y = numeric_col(F, sub, col, "SFR sub-table")?;
            series.push((&freq[split..], &y[split..], spec.as_str(), label.as_str()));
        }
        plot_series_set(e, out, &series, display_legend)?;

        let title = if let Some(rois) = rois {
            format!("ROI {}", rois[row_idx] as i64)
        } else {
            let orient = &orientations.as_ref().expect("orientations")[row_idx];
            let orientation = match orient.as_str() {
                "vertical" => "Vertical",
                "horizontal" => "Horizontal",
                _ => orient,
            };
            format!("Average {orientation} SFR")
        };
        labels(
            e,
            out,
            if display_title { &title } else { "" },
            "Spatial Frequency (Line pairs per pixel)",
            "SFR (Spatial Frequency Response)",
        )?;
    }
    Ok(())
}

fn boolean(name: &str, option: &str, v: &Value) -> Result<bool> {
    if v.dims().iter().product::<usize>() != 1 {
        return Err(format!(
            "{name}: {option} must be logical or numeric scalar 0 or 1"
        ));
    }
    let data = nums(name, v)?;
    match data.as_slice() {
        [x] if *x == 0. || *x == 1. => Ok(*x == 1.),
        _ => Err(format!(
            "{name}: {option} must be logical or numeric scalar 0 or 1"
        )),
    }
}

fn plot_budget(e: &Engine, name: &str, points: usize) -> Result<()> {
    if points > crate::plot::MAX_POINTS {
        return Err(format!(
            "{name}: at most {} plotted points per call",
            crate::plot::MAX_POINTS
        ));
    }
    // Retained x/y points plus temporary numeric vectors and drawing data.
    bounded(e, name, points, 8)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_esfr_plot` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_esfr_plot, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_esfr_plot::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_esfr_plot::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
