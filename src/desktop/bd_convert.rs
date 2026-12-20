//! Stage 3 piece h1: legacy `.mrsim` (`matrust::simulation::Model`, version 1/2)
//! and `.slx` import converter into `matrust::blocksim::Diagram`.
//!
//! Format detection for `.mrsim` files:
//! - New format: JSON object with `"format": "matrust-blocksim"` (version 2) ->
//!   loaded directly via `matrust::blocksim::file::from_json`.
//! - Legacy format: JSON object without `"format"`, carrying `"version"` (1 or 2)
//!   and `"nodes"` (`crate::simulation::Model`) -> converted here to a
//!   `blocksim::Diagram`, mapping every legacy block kind to its `LIBRARY`
//!   counterpart (and `SosFilter` to a `Subsystem` of cascaded `Discrete Filter`
//!   blocks).
//! - Unmappable content (unknown block types, unrecognized fields, dangling or
//!   excess connections, invalid filter coefficients, out-of-range positions,
//!   duplicate/empty names) is never dropped silently: the diagram still opens
//!   with a visible warning list describing every dropped or adjusted item.

use matrust::BlocksimExt;
use matrust::blocksim::diagram::{
    BlockRec, Diagram, Handles, MAX_COORD as MAX_BLOCKSIM_COORD, PortKind, PortRef, escape_name,
    valid_position,
};
use matrust::blocksim::file;
use matrust::blocksim::library;
use matrust::blocksim::registry::{Registry, Snapshot, valid_model_name};
use matrust::simulation::{Block, IntegratorMethod, Model, Node, ProductInput};
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const BLOCK_WIDTH: f64 = 80.0;
const BLOCK_HEIGHT: f64 = 40.0;

/// Raw legacy wire input parsed from lenient JSON before block-index remapping.
enum RawInput {
    Index(u64),
    Unconnected,
    Invalid(String),
}

/// Resolved legacy wire input with explicit missing/dropped markers so out-of-range
/// indices never undergo wrapping arithmetic or lose their original index.
#[derive(Clone, Debug)]
enum LegacyInput {
    Node(usize),
    Unconnected,
    DroppedBlock(String),
    MissingSource(String),
}

/// Copy-rule message for imported `.mdl` models (import-only).
pub const MDL_IMPORT_STATUS: &str =
    "Imported .mdl as an unsaved model; Save As .slx or .mrsim preserves the original .mdl.";

/// Copy-rule message for legacy `.mrsim` models.
pub const LEGACY_MRSIM_STATUS: &str = "Opened legacy .mrsim in Block Diagram; Save writes the new format (Save As keeps a copy of the original).";

/// Outcome of opening a `.mrsim`, `.slx`, or `.mdl` file into the engine's Block Diagram registry.
#[derive(Clone, Debug)]
pub struct BdOpenOutcome {
    pub model: String,
    /// Handle of a newly adopted model (used to roll back a cancelled open by
    /// handle without running user `CloseFcn`); `None` when selecting an
    /// already-open model.
    pub adopted_handle: Option<f64>,
    pub snapshot: Snapshot,
    pub warnings: Vec<String>,
    pub status: String,
    pub activate: bool,
}

/// Detected `.mrsim` JSON format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MrsimFormat {
    /// New `matrust-blocksim` format (loaded by `matrust::blocksim::file::from_json`).
    BlocksimV2,
    /// Legacy `matrust::simulation::Model` format (version 1 without layout, or version 2 with layout).
    LegacyModel { version: u64 },
}

/// Result of converting a legacy model into a `blocksim::Diagram`.
#[derive(Clone, Debug)]
pub struct ConvertedModel {
    pub diagram: Diagram,
    pub warnings: Vec<String>,
}

/// Detects whether `.mrsim` JSON text is new `matrust-blocksim` format or legacy
/// `simulation::Model` format by inspecting `"format"` and `"version"`.
pub fn detect_mrsim_format(source: &str) -> matrust::Result<MrsimFormat> {
    if source.len() as u64 > file::MAX_FILE_BYTES {
        return Err("Model file exceeds its 64 MiB size limit.".into());
    }
    let root: Value =
        serde_json::from_str(source).map_err(|e| format!("it is not valid JSON ({e})"))?;
    let Some(obj) = root.as_object() else {
        return Err("it does not hold a model".into());
    };
    if let Some(fmt) = obj.get("format").and_then(Value::as_str) {
        if fmt == file::FORMAT {
            return Ok(MrsimFormat::BlocksimV2);
        }
        return Err(format!("its format is \"{fmt}\", not \"{}\"", file::FORMAT));
    }
    if obj.contains_key("nodes") || obj.contains_key("sample_time") {
        let version = obj.get("version").and_then(Value::as_u64).unwrap_or(1);
        return Ok(MrsimFormat::LegacyModel { version });
    }
    Err(format!("it has no \"format\": \"{}\" header", file::FORMAT))
}

/// Maps every legacy `simulation::Block` variant to its `blocksim::library::LIBRARY`
/// block path. Exhaustive match so adding a new legacy variant is caught at compile time.
pub fn library_path_for_old_block(block: &Block) -> &'static str {
    match block {
        Block::Constant { .. } => "simulink/Sources/Constant",
        Block::Sine { .. } => "simulink/Sources/Sine Wave",
        Block::Step { .. } => "simulink/Sources/Step",
        Block::Gain { .. } => "simulink/Math Operations/Gain",
        Block::Sum => "simulink/Math Operations/Sum",
        Block::Abs => "simulink/Math Operations/Abs",
        Block::UnaryMinus => "simulink/Math Operations/Unary Minus",
        Block::Product { .. } => "simulink/Math Operations/Product",
        Block::Switch { .. } => "simulink/Signal Routing/Switch",
        Block::Bias { .. } => "simulink/Math Operations/Bias",
        Block::Saturation { .. } => "simulink/Discontinuities/Saturation",
        Block::UnitDelay { .. } => "simulink/Discrete/Unit Delay",
        Block::DiscreteIntegrator { .. } => "simulink/Discrete/Discrete-Time Integrator",
        Block::Filter { .. } => "simulink/Discrete/Discrete Filter",
        Block::SosFilter { .. } => "simulink/Ports & Subsystems/Subsystem",
        Block::Scope => "simulink/Sinks/Scope",
    }
}

fn fmt_f64(v: f64) -> String {
    if v == 0.0 {
        "0".to_string()
    } else {
        v.to_string()
    }
}

fn fmt_vec(vals: &[f64]) -> String {
    let items: Vec<String> = vals.iter().map(|&v| fmt_f64(v)).collect();
    format!("[{}]", items.join(" "))
}

/// Sanitizes an arbitrary filename stem into a valid MATLAB model identifier
/// (starts with an ASCII letter, only ASCII alphanumeric / `_`, at most 63 bytes).
pub fn sanitize_model_name(stem: &str) -> String {
    let mut out = String::new();
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    let mut name = if trimmed.is_empty() {
        "model".to_string()
    } else if !trimmed.as_bytes()[0].is_ascii_alphabetic() {
        format!("m_{trimmed}")
    } else {
        trimmed.to_string()
    };
    if name.len() > 63 {
        name.truncate(63);
    }
    if valid_model_name(&name) {
        name
    } else {
        "model".to_string()
    }
}

/// Picks a model name that is valid and not already loaded in `reg`.
pub fn unique_model_name(reg: &Registry, base: &str) -> String {
    let clean = sanitize_model_name(base);
    if reg.model_index(&clean).is_none() {
        return clean;
    }
    let mut n = 1usize;
    loop {
        let suffix = format!("_{n}");
        let max_prefix = 63usize.saturating_sub(suffix.len());
        let prefix = &clean[..clean.len().min(max_prefix)];
        let candidate = format!("{prefix}{suffix}");
        if reg.model_index(&candidate).is_none() {
            return candidate;
        }
        n += 1;
    }
}

fn bounded_rect(x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
    let limit = MAX_BLOCKSIM_COORD;
    let l = if x.is_finite() {
        x.clamp(-limit, limit - w)
    } else {
        40.0
    };
    let t = if y.is_finite() {
        y.clamp(-limit, limit - h)
    } else {
        40.0
    };
    [l, t, l + w, t + h]
}

fn clamp_position(pos: [f64; 4], name: &str, warnings: &mut Vec<String>) -> [f64; 4] {
    if valid_position(pos) {
        return pos;
    }
    warnings.push(format!(
        "Clamped out-of-range layout position for block '{name}' to fit diagram coordinate bounds."
    ));
    bounded_rect(pos[0], pos[1], BLOCK_WIDTH, BLOCK_HEIGHT)
}

/// Computes a clean left-to-right column layout for version-1 legacy models
/// that have no saved positions, wrapping long chains into horizontal bands so
/// every generated coordinate stays inside `[-MAX_COORD, MAX_COORD]`.
fn auto_layout(nodes: &[Node], inputs: &[Vec<LegacyInput>]) -> Vec<[f64; 4]> {
    const BAND_COLS: usize = 160;
    const COL_STEP: f64 = 160.0;
    const ROW_STEP: f64 = 84.0;
    let n = nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let mut indegree = vec![0usize; n];
    let mut edges = vec![Vec::<usize>::new(); n];
    for (i, node) in nodes.iter().enumerate() {
        if matches!(
            node.block,
            Block::UnitDelay { .. } | Block::DiscreteIntegrator { .. }
        ) {
            continue;
        }
        for src in &inputs[i] {
            if let LegacyInput::Node(src) = *src
                && src < n
                && src != i
            {
                indegree[i] += 1;
                edges[src].push(i);
            }
        }
    }
    let mut col = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut visited = vec![false; n];
    while let Some(u) = q.pop_front() {
        visited[u] = true;
        for &v in &edges[u] {
            col[v] = col[v].max(col[u] + 1);
            indegree[v] = indegree[v].saturating_sub(1);
            if indegree[v] == 0 {
                q.push_back(v);
            }
        }
    }
    // Any remaining nodes (cycles or state blocks whose drivers are downstream)
    // get placed one column past their highest valid driver if available.
    for i in 0..n {
        if !visited[i] {
            let max_src = inputs[i]
                .iter()
                .filter_map(|s| match *s {
                    LegacyInput::Node(src) if src < n && src != i => Some(col[src] + 1),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            col[i] = max_src;
        }
    }
    let mut row_counts: HashMap<usize, usize> = HashMap::new();
    let mut band_max_rows: HashMap<usize, usize> = HashMap::new();
    let mut placements = Vec::with_capacity(n);
    for c in col {
        let row = *row_counts.entry(c).or_insert(0);
        *row_counts.get_mut(&c).unwrap() += 1;
        let band = c / BAND_COLS;
        let local_c = c % BAND_COLS;
        let max_r = band_max_rows.entry(band).or_insert(0);
        *max_r = (*max_r).max(row + 1);
        placements.push((band, local_c, row));
    }
    let max_band = band_max_rows.keys().copied().max().unwrap_or(0);
    let mut band_y = vec![40.0; max_band + 1];
    for b in 1..=max_band {
        let prev_rows = band_max_rows.get(&(b - 1)).copied().unwrap_or(1);
        band_y[b] = band_y[b - 1] + (prev_rows as f64) * ROW_STEP + 36.0;
    }
    placements
        .into_iter()
        .map(|(band, local_c, row)| {
            let x = 40.0 + (local_c as f64) * COL_STEP;
            let y = band_y[band] + (row as f64) * ROW_STEP;
            bounded_rect(x, y, BLOCK_WIDTH, BLOCK_HEIGHT)
        })
        .collect()
}

fn positions_for_nodes(
    nodes: &[Node],
    inputs: &[Vec<LegacyInput>],
    saved: &[[f32; 2]],
    warnings: &mut Vec<String>,
) -> Vec<[f64; 4]> {
    if saved.len() == nodes.len() && !saved.is_empty() {
        nodes
            .iter()
            .zip(saved)
            .map(|(node, &[x, y])| {
                let raw = [
                    f64::from(x),
                    f64::from(y),
                    f64::from(x) + BLOCK_WIDTH,
                    f64::from(y) + BLOCK_HEIGHT,
                ];
                clamp_position(raw, &node.name, warnings)
            })
            .collect()
    } else {
        auto_layout(nodes, inputs)
    }
}

/// Converts a typed legacy `simulation::Model` into a `blocksim::Diagram`.
pub fn from_simulation_model(
    model: &Model,
    name: &str,
    handles: &mut Handles,
) -> matrust::Result<ConvertedModel> {
    let n = model.nodes.len();
    let inputs: Vec<Vec<LegacyInput>> = model
        .nodes
        .iter()
        .map(|node| {
            node.inputs
                .iter()
                .map(|&src| {
                    if src == usize::MAX {
                        LegacyInput::Unconnected
                    } else if src < n {
                        LegacyInput::Node(src)
                    } else {
                        LegacyInput::MissingSource(format!("#{src}"))
                    }
                })
                .collect()
        })
        .collect();
    convert_nodes(
        model.sample_time,
        model.steps,
        &model.nodes,
        &inputs,
        &model.positions,
        Vec::new(),
        name,
        handles,
    )
}

#[allow(clippy::too_many_arguments)]
fn convert_nodes(
    sample_time: f64,
    steps: usize,
    nodes: &[Node],
    inputs: &[Vec<LegacyInput>],
    saved_positions: &[[f32; 2]],
    mut warnings: Vec<String>,
    name: &str,
    handles: &mut Handles,
) -> matrust::Result<ConvertedModel> {
    let model_name = if valid_model_name(name) {
        name.to_string()
    } else {
        sanitize_model_name(name)
    };
    let mut d = Diagram::new(&model_name, handles.next());

    let dt = if sample_time.is_finite() && sample_time > 0.0 {
        sample_time
    } else {
        warnings.push(format!(
            "Legacy sample_time ({sample_time}) is not positive and finite; defaulted to 0.001."
        ));
        0.001
    };
    let stop_time = if steps == 0 {
        warnings.push("Legacy model has 0 steps; set StopTime to 0.".to_string());
        0.0
    } else {
        let stop = (steps.saturating_sub(1) as f64) * dt;
        if stop.is_finite() && stop >= 0.0 {
            stop
        } else {
            warnings.push("Legacy StopTime overflowed; defaulted to 1.0.".to_string());
            1.0
        }
    };
    let dt_str = fmt_f64(dt);
    d.set_config("SolverType", "Fixed-step")?;
    d.set_config("Solver", "FixedStepDiscrete")?;
    d.set_config("FixedStep", &dt_str)?;
    d.set_config("StartTime", "0.0")?;
    d.set_config("StopTime", &fmt_f64(stop_time))?;

    let rects = positions_for_nodes(nodes, inputs, saved_positions, &mut warnings);
    let mut node_to_block: Vec<usize> = Vec::with_capacity(nodes.len());

    for (idx, node) in nodes.iter().enumerate() {
        let raw_name = node.name.trim();
        let base_name = if raw_name.is_empty() {
            let fallback = format!("{}{}", node.block.label(), idx + 1);
            warnings.push(format!(
                "Block #{idx} had an empty name; renamed to '{fallback}'."
            ));
            fallback
        } else {
            raw_name.to_string()
        };
        let actual_name = d.unique_name(&base_name);
        if actual_name != base_name {
            warnings.push(format!(
                "Renamed duplicate block '{base_name}' to '{actual_name}'."
            ));
        }

        let lib_path = library_path_for_old_block(&node.block);
        let row = library::lookup(lib_path)?;
        let mut rec = BlockRec::from_library(row, &actual_name);
        rec.position = rects[idx];
        let block_idx = d.insert_block(rec, handles)?;
        node_to_block.push(block_idx);

        match &node.block {
            Block::Constant { value } => {
                let v = finite_or(*value, 0.0, &actual_name, "value", &mut warnings);
                d.set_block_param(block_idx, "Value", &fmt_f64(v), handles)?;
                d.set_block_param(block_idx, "SampleTime", "inf", handles)?;
            }
            Block::Sine {
                amplitude,
                frequency_hz,
                phase,
            } => {
                let amp = finite_or(*amplitude, 1.0, &actual_name, "amplitude", &mut warnings);
                let freq = finite_or(
                    *frequency_hz,
                    1.0,
                    &actual_name,
                    "frequency_hz",
                    &mut warnings,
                );
                let ph = finite_or(*phase, 0.0, &actual_name, "phase", &mut warnings);
                let rad_per_s = std::f64::consts::TAU * freq;
                d.set_block_param(block_idx, "Amplitude", &fmt_f64(amp), handles)?;
                d.set_block_param(block_idx, "Bias", "0", handles)?;
                d.set_block_param(block_idx, "Frequency", &fmt_f64(rad_per_s), handles)?;
                d.set_block_param(block_idx, "Phase", &fmt_f64(ph), handles)?;
                d.set_block_param(block_idx, "SampleTime", &dt_str, handles)?;
            }
            Block::Step {
                time,
                before,
                after,
            } => {
                let t = finite_or(*time, 1.0, &actual_name, "time", &mut warnings);
                let b = finite_or(*before, 0.0, &actual_name, "before", &mut warnings);
                let a = finite_or(*after, 1.0, &actual_name, "after", &mut warnings);
                d.set_block_param(block_idx, "Time", &fmt_f64(t), handles)?;
                d.set_block_param(block_idx, "Before", &fmt_f64(b), handles)?;
                d.set_block_param(block_idx, "After", &fmt_f64(a), handles)?;
                d.set_block_param(block_idx, "SampleTime", &dt_str, handles)?;
                d.set_block_param(block_idx, "ZeroCross", "off", handles)?;
            }
            Block::Gain { gain } => {
                let g = finite_or(*gain, 1.0, &actual_name, "gain", &mut warnings);
                d.set_block_param(block_idx, "Gain", &fmt_f64(g), handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::Sum => {
                let n_inputs = inputs[idx].len().clamp(2, 32);
                let signs = "+".repeat(n_inputs);
                d.set_block_param(block_idx, "IconShape", "rectangular", handles)?;
                d.set_block_param(block_idx, "Inputs", &signs, handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::Abs => {
                d.set_block_param(block_idx, "ZeroCross", "off", handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::UnaryMinus => {
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::Product { operations } => {
                let ops = if operations.is_empty() {
                    warnings.push(format!(
                        "Product block '{actual_name}' had no operations; defaulted to '**'."
                    ));
                    "**".to_string()
                } else {
                    operations
                        .iter()
                        .take(32)
                        .map(|op| match op {
                            ProductInput::Multiply => '*',
                            ProductInput::Divide => '/',
                        })
                        .collect()
                };
                if operations.len() > 32 {
                    warnings.push(format!(
                        "Product block '{actual_name}' had {} inputs; truncated to 32.",
                        operations.len()
                    ));
                }
                d.set_block_param(block_idx, "Inputs", &ops, handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::Switch {
                criteria,
                threshold,
            } => {
                let th = finite_or(*threshold, 0.0, &actual_name, "threshold", &mut warnings);
                d.set_block_param(block_idx, "Criteria", criteria.label(), handles)?;
                d.set_block_param(block_idx, "Threshold", &fmt_f64(th), handles)?;
                d.set_block_param(block_idx, "ZeroCross", "off", handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::Bias { bias } => {
                let b = finite_or(*bias, 0.0, &actual_name, "bias", &mut warnings);
                d.set_block_param(block_idx, "Bias", &fmt_f64(b), handles)?;
            }
            Block::Saturation { lower, upper } => {
                let lo = finite_or(*lower, -1.0, &actual_name, "lower", &mut warnings);
                let hi = finite_or(*upper, 1.0, &actual_name, "upper", &mut warnings);
                d.set_block_param(block_idx, "LowerLimit", &fmt_f64(lo), handles)?;
                d.set_block_param(block_idx, "UpperLimit", &fmt_f64(hi), handles)?;
                d.set_block_param(block_idx, "ZeroCross", "off", handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
            Block::UnitDelay { initial } => {
                let ic = finite_or(*initial, 0.0, &actual_name, "initial", &mut warnings);
                d.set_block_param(block_idx, "InitialCondition", &fmt_f64(ic), handles)?;
                d.set_block_param(block_idx, "SampleTime", &dt_str, handles)?;
            }
            Block::DiscreteIntegrator {
                initial,
                gain,
                method,
            } => {
                let ic = finite_or(*initial, 0.0, &actual_name, "initial", &mut warnings);
                let g = finite_or(*gain, 1.0, &actual_name, "gain", &mut warnings);
                let method_str = match method {
                    IntegratorMethod::ForwardEuler => "Integration: Forward Euler",
                };
                d.set_block_param(block_idx, "IntegratorMethod", method_str, handles)?;
                d.set_block_param(block_idx, "gainval", &fmt_f64(g), handles)?;
                d.set_block_param(block_idx, "InitialCondition", &fmt_f64(ic), handles)?;
                d.set_block_param(block_idx, "SampleTime", &dt_str, handles)?;
            }
            Block::Filter { b, a } => {
                let valid = !b.is_empty()
                    && !a.is_empty()
                    && a[0] != 0.0
                    && b.iter().chain(a).all(|v| v.is_finite());
                if valid {
                    d.set_block_param(block_idx, "Numerator", &fmt_vec(b), handles)?;
                    d.set_block_param(block_idx, "Denominator", &fmt_vec(a), handles)?;
                } else {
                    warnings.push(format!(
                        "Discrete Filter '{actual_name}' had invalid or empty coefficients; defaulted to pass-through [1]/[1]."
                    ));
                    d.set_block_param(block_idx, "Numerator", "[1]", handles)?;
                    d.set_block_param(block_idx, "Denominator", "[1]", handles)?;
                }
                d.set_block_param(block_idx, "SampleTime", &dt_str, handles)?;
            }
            Block::SosFilter { sections } => {
                populate_sos_subsystem(
                    &mut d,
                    &actual_name,
                    sections,
                    &dt_str,
                    handles,
                    &mut warnings,
                )?;
            }
            Block::Scope => {
                d.set_block_param(block_idx, "NumInputPorts", "1", handles)?;
                d.set_block_param(block_idx, "SampleTime", "-1", handles)?;
            }
        }
    }

    // Wire top-level connections.
    for (dst_node_idx, node_inputs) in inputs.iter().enumerate() {
        let dst_block = node_to_block[dst_node_idx];
        let dst_name = d.blocks[dst_block].name.clone();
        let max_in = d.blocks[dst_block].ports.inport.len();
        for (port_zero, src_input) in node_inputs.iter().enumerate() {
            let port = port_zero + 1;
            let src_node_idx = match src_input {
                LegacyInput::Unconnected => continue,
                LegacyInput::DroppedBlock(dname) => {
                    if port > max_in {
                        warnings.push(format!(
                            "Dropped connection into '{dst_name}' port {port} (block accepts {max_in} input(s))."
                        ));
                    } else {
                        warnings.push(format!(
                            "Dropped connection into '{dst_name}' port {port} from dropped block '{dname}'."
                        ));
                    }
                    continue;
                }
                LegacyInput::MissingSource(label) => {
                    if port > max_in {
                        warnings.push(format!(
                            "Dropped connection into '{dst_name}' port {port} (block accepts {max_in} input(s))."
                        ));
                    } else {
                        warnings.push(format!(
                            "Dropped connection into '{dst_name}' port {port} from missing source block {label}."
                        ));
                    }
                    continue;
                }
                LegacyInput::Node(idx) => *idx,
            };
            if port > max_in {
                warnings.push(format!(
                    "Dropped connection into '{dst_name}' port {port} (block accepts {max_in} input(s))."
                ));
                continue;
            }
            let Some(&src_block) = node_to_block.get(src_node_idx) else {
                warnings.push(format!(
                    "Dropped connection into '{dst_name}' port {port} from missing source block #{src_node_idx}."
                ));
                continue;
            };
            if d.blocks[src_block].ports.outport.is_empty() {
                let src_name = d.blocks[src_block].name.clone();
                warnings.push(format!(
                    "Dropped connection from '{src_name}' to '{dst_name}' port {port} (source has no output port)."
                ));
                continue;
            }
            let from = PortRef {
                block: src_block,
                port: 1,
                kind: PortKind::Outport,
            };
            let to = PortRef {
                block: dst_block,
                port,
                kind: PortKind::Inport,
            };
            if let Err(err) = d.connect(from, to, handles) {
                warnings.push(format!(
                    "Dropped connection into '{dst_name}' port {port}: {err}"
                ));
            }
        }
    }

    d.dirty = false;
    Ok(ConvertedModel {
        diagram: d,
        warnings,
    })
}

fn finite_or(
    value: f64,
    fallback: f64,
    block_name: &str,
    field: &str,
    warnings: &mut Vec<String>,
) -> f64 {
    if value.is_finite() {
        value
    } else {
        warnings.push(format!(
            "Block '{block_name}' had nonfinite parameter '{field}'; defaulted to {fallback}."
        ));
        fallback
    }
}

/// Populates a `Subsystem` block representing a legacy `SosFilter` with
/// `In1 -> Section1 -> Section2 -> ... -> Out1` using `Discrete Filter` blocks.
fn populate_sos_subsystem(
    d: &mut Diagram,
    sub_name: &str,
    sections: &[[f64; 6]],
    dt_str: &str,
    handles: &mut Handles,
    warnings: &mut Vec<String>,
) -> matrust::Result<()> {
    let parent = escape_name(sub_name);
    let in_row = library::lookup("simulink/Ports & Subsystems/In1")?;
    let out_row = library::lookup("simulink/Ports & Subsystems/Out1")?;
    let filt_row = library::lookup("simulink/Discrete/Discrete Filter")?;

    let mut in_rec = BlockRec::from_library(in_row, "In1");
    in_rec.parent = parent.clone();
    in_rec.position = [40.0, 100.0, 70.0, 120.0];
    let in_idx = d.insert_block(in_rec, handles)?;

    let mut prev_idx = in_idx;
    if sections.is_empty() {
        warnings.push(format!(
            "SOS Filter '{sub_name}' had no sections; converted to a pass-through subsystem."
        ));
    } else {
        const SOS_PER_ROW: usize = 160;
        for (k, sec) in sections.iter().enumerate() {
            let sec_name = format!("Section{}", k + 1);
            let mut f_rec = BlockRec::from_library(filt_row, &sec_name);
            f_rec.parent = parent.clone();
            let x = 140.0 + ((k % SOS_PER_ROW) as f64) * 140.0;
            let y = 90.0 + ((k / SOS_PER_ROW) as f64) * 84.0;
            f_rec.position = bounded_rect(x, y, BLOCK_WIDTH, BLOCK_HEIGHT);
            let f_idx = d.insert_block(f_rec, handles)?;
            let valid = sec[3] != 0.0 && sec.iter().all(|v| v.is_finite());
            if valid {
                d.set_block_param(f_idx, "Numerator", &fmt_vec(&sec[..3]), handles)?;
                d.set_block_param(f_idx, "Denominator", &fmt_vec(&sec[3..]), handles)?;
            } else {
                warnings.push(format!(
                    "SOS Filter '{sub_name}' section {} had invalid coefficients; defaulted to pass-through [1]/[1].",
                    k + 1
                ));
                d.set_block_param(f_idx, "Numerator", "[1]", handles)?;
                d.set_block_param(f_idx, "Denominator", "[1]", handles)?;
            }
            d.set_block_param(f_idx, "SampleTime", dt_str, handles)?;
            d.connect(
                PortRef {
                    block: prev_idx,
                    port: 1,
                    kind: PortKind::Outport,
                },
                PortRef {
                    block: f_idx,
                    port: 1,
                    kind: PortKind::Inport,
                },
                handles,
            )?;
            prev_idx = f_idx;
        }
    }

    let mut out_rec = BlockRec::from_library(out_row, "Out1");
    out_rec.parent = parent;
    let out_x = 140.0 + ((sections.len() % 160) as f64) * 140.0;
    let out_y = 100.0 + ((sections.len() / 160) as f64) * 84.0;
    out_rec.position = bounded_rect(out_x, out_y, 30.0, 20.0);
    let out_idx = d.insert_block(out_rec, handles)?;
    d.connect(
        PortRef {
            block: prev_idx,
            port: 1,
            kind: PortKind::Outport,
        },
        PortRef {
            block: out_idx,
            port: 1,
            kind: PortKind::Inport,
        },
        handles,
    )?;
    Ok(())
}

/// Known JSON fields on each legacy `Block` tag variant (for lenient recovery
/// when an old file contains extra unrecognized fields).
fn known_block_fields(tag: &str) -> Option<&'static [&'static str]> {
    Some(match tag {
        "Constant" => &["type", "value"],
        "Sine" => &["type", "amplitude", "frequency_hz", "phase"],
        "Step" => &["type", "time", "before", "after"],
        "Gain" => &["type", "gain"],
        "Sum" | "Abs" | "UnaryMinus" | "Scope" => &["type"],
        "Product" => &["type", "operations"],
        "Switch" => &["type", "criteria", "threshold"],
        "Bias" => &["type", "bias"],
        "Saturation" => &["type", "lower", "upper"],
        "UnitDelay" => &["type", "initial"],
        "DiscreteIntegrator" => &["type", "initial", "gain", "method"],
        "Filter" => &["type", "b", "a"],
        "SosFilter" => &["type", "sections"],
        _ => return None,
    })
}

/// Parses legacy `.mrsim` JSON into a `blocksim::Diagram`.
///
/// Strict `simulation::Model` documents convert directly with zero warnings
/// (unless storage contains invalid values). Legacy documents with unknown block
/// types or unrecognized extra fields still open with a visible warning listing
/// every dropped item (never silent).
pub fn from_old_mrsim_json(
    source: &str,
    name: &str,
    handles: &mut Handles,
) -> matrust::Result<ConvertedModel> {
    if source.len() as u64 > file::MAX_FILE_BYTES {
        return Err("Model file exceeds its 64 MiB size limit.".into());
    }
    // Fast path: valid strict legacy Model JSON.
    if let Ok(model) = serde_json::from_str::<Model>(source)
        && model.validate_storage().is_ok()
    {
        return from_simulation_model(&model, name, handles);
    }

    // Lenient path: recover mappable blocks and record warnings for dropped content.
    let root: Value =
        serde_json::from_str(source).map_err(|e| format!("Invalid legacy .mrsim JSON: {e}"))?;
    let obj = root
        .as_object()
        .ok_or("Invalid legacy .mrsim: root is not a JSON object")?;

    let mut warnings = Vec::new();
    const KNOWN_TOP: &[&str] = &["version", "sample_time", "steps", "nodes", "positions"];
    for key in obj.keys() {
        if !KNOWN_TOP.contains(&key.as_str()) {
            warnings.push(format!("Dropped unrecognized model field '{key}'."));
        }
    }
    if let Some(v) = obj.get("version").and_then(Value::as_u64)
        && !matches!(v, 1 | 2)
    {
        warnings.push(format!(
            "Unrecognized legacy model version {v}; attempting best-effort import."
        ));
    }

    let sample_time = obj
        .get("sample_time")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            warnings.push("Missing or invalid 'sample_time'; defaulted to 0.001.".into());
            0.001
        });
    let steps = obj
        .get("steps")
        .and_then(Value::as_u64)
        .and_then(|s| usize::try_from(s).ok())
        .unwrap_or_else(|| {
            warnings.push("Missing or invalid 'steps'; defaulted to 1000.".into());
            1000
        });
    let raw_nodes = obj
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("Invalid legacy .mrsim: missing 'nodes' array")?;

    let raw_positions: Vec<[f32; 2]> = obj
        .get("positions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let pair = p.as_array()?;
                    if pair.len() == 2 {
                        Some([pair[0].as_f64()? as f32, pair[1].as_f64()? as f32])
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut kept_nodes: Vec<Node> = Vec::new();
    let mut kept_raw_inputs: Vec<Vec<RawInput>> = Vec::new();
    let mut kept_positions: Vec<[f32; 2]> = Vec::new();
    let mut old_to_new: Vec<Option<usize>> = vec![None; raw_nodes.len()];
    let mut dropped_names: HashMap<usize, String> = HashMap::new();
    let use_positions = raw_positions.len() == raw_nodes.len() && !raw_positions.is_empty();

    for (orig_idx, raw_node) in raw_nodes.iter().enumerate() {
        let Some(node_obj) = raw_node.as_object() else {
            warnings.push(format!("Dropped malformed block entry #{orig_idx}."));
            dropped_names.insert(orig_idx, format!("#{orig_idx}"));
            continue;
        };
        let node_name = node_obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Block{orig_idx}"));
        for key in node_obj.keys() {
            if !matches!(key.as_str(), "name" | "block" | "inputs") {
                warnings.push(format!(
                    "Dropped unrecognized field '{key}' on block '{node_name}'."
                ));
            }
        }
        let raw_inputs: Vec<RawInput> = node_obj
            .get("inputs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|v| match v.as_u64() {
                        Some(n) if n == usize::MAX as u64 => RawInput::Unconnected,
                        Some(n) => RawInput::Index(n),
                        None => RawInput::Invalid(v.to_string()),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let Some(block_val) = node_obj.get("block") else {
            warnings.push(format!(
                "Dropped block '{node_name}' (missing 'block' definition)."
            ));
            dropped_names.insert(orig_idx, node_name);
            continue;
        };
        let block = match serde_json::from_value::<Block>(block_val.clone()) {
            Ok(b) => b,
            Err(_) => {
                let Some(block_obj) = block_val.as_object() else {
                    warnings.push(format!(
                        "Dropped unmappable block '{node_name}' (malformed block object)."
                    ));
                    dropped_names.insert(orig_idx, node_name);
                    continue;
                };
                let tag = block_obj
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("<unknown>");
                let Some(allowed) = known_block_fields(tag) else {
                    warnings.push(format!(
                        "Dropped unmappable block '{node_name}' (unsupported block type '{tag}')."
                    ));
                    dropped_names.insert(orig_idx, node_name);
                    continue;
                };
                let mut filtered = Map::new();
                for (k, v) in block_obj {
                    if allowed.contains(&k.as_str()) {
                        filtered.insert(k.clone(), v.clone());
                    } else {
                        warnings.push(format!(
                            "Dropped unrecognized parameter '{k}' on {tag} block '{node_name}'."
                        ));
                    }
                }
                match serde_json::from_value::<Block>(Value::Object(filtered)) {
                    Ok(b) => b,
                    Err(e) => {
                        warnings.push(format!(
                            "Dropped unmappable {tag} block '{node_name}' ({e})."
                        ));
                        dropped_names.insert(orig_idx, node_name);
                        continue;
                    }
                }
            }
        };

        let new_idx = kept_nodes.len();
        old_to_new[orig_idx] = Some(new_idx);
        kept_nodes.push(Node {
            name: node_name,
            block,
            inputs: Vec::new(),
        });
        kept_raw_inputs.push(raw_inputs);
        if use_positions {
            kept_positions.push(raw_positions[orig_idx]);
        }
    }

    // Remap input indices after any dropped blocks using explicit markers so
    // huge out-of-range indices never overflow or alias a retained block.
    let resolved_inputs: Vec<Vec<LegacyInput>> = kept_raw_inputs
        .into_iter()
        .map(|raw_list| {
            raw_list
                .into_iter()
                .map(|raw| match raw {
                    RawInput::Unconnected => LegacyInput::Unconnected,
                    RawInput::Index(orig) => {
                        if let Some(mapped) = usize::try_from(orig)
                            .ok()
                            .and_then(|i| old_to_new.get(i).copied().flatten())
                        {
                            LegacyInput::Node(mapped)
                        } else if let Some(dname) = usize::try_from(orig)
                            .ok()
                            .and_then(|i| dropped_names.get(&i))
                        {
                            LegacyInput::DroppedBlock(dname.clone())
                        } else {
                            LegacyInput::MissingSource(format!("#{orig}"))
                        }
                    }
                    RawInput::Invalid(raw) => {
                        LegacyInput::MissingSource(format!("invalid index {raw}"))
                    }
                })
                .collect()
        })
        .collect();

    convert_nodes(
        sample_time,
        steps,
        &kept_nodes,
        &resolved_inputs,
        &kept_positions,
        warnings,
        name,
        handles,
    )
}

/// Opens a `.mrsim` (new or legacy format), `.slx`, or `.mdl` file into
/// `engine`, running model load lifecycle callbacks (`PreLoadFcn`,
/// `PostLoadFcn`) and marking it opened so the Block Diagram tab shows it.
pub fn open_into_registry(
    path: &Path,
    engine: &mut matrust::Engine,
    activate: bool,
    cancel: &AtomicBool,
) -> matrust::Result<BdOpenOutcome> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Model opening cancelled".into());
    }

    // If a model backed by this exact file is already loaded, select it instead
    // of loading a duplicate (applies to writable `.mrsim` and `.slx` models).
    {
        let reg = engine.blocksim_registry_mut();
        if let Some(existing) = reg.diagrams.iter().position(|d| {
            d.file
                .as_deref()
                .is_some_and(|p| matrust::document::same_path(p, path))
        }) {
            let model_name = reg.diagrams[existing].name.clone();
            reg.set_current_system(existing);
            reg.note_open(existing);
            let snapshot = reg.snapshot(Some(&model_name), 0);
            return Ok(BdOpenOutcome {
                model: model_name.clone(),
                adopted_handle: None,
                snapshot,
                warnings: Vec::new(),
                status: format!("Selected open model '{model_name}'"),
                activate,
            });
        }
    }

    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    if ext.eq_ignore_ascii_case(file::SLX_EXTENSION) {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let (d, writable) = {
            let reg = engine.blocksim_registry_mut();
            let mut d = if valid_model_name(stem) {
                file::load_with_cancel(path, &mut reg.handles, cancel)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?
            } else {
                let model_name = unique_model_name(reg, stem);
                let bytes = matrust::blocksim::slx::opc::read_archive_file(path, cancel)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
                matrust::blocksim::slx::from_slx_bytes(
                    &bytes,
                    &model_name,
                    &mut reg.handles,
                    cancel,
                )
                .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?
            };
            if cancel.load(Ordering::Relaxed) {
                return Err("Model opening cancelled".into());
            }
            if reg.model_index(&d.name).is_some() {
                d.name = unique_model_name(reg, &d.name);
            }
            let writable = valid_model_name(stem) && d.name == stem;
            if writable {
                d.file = Some(path.to_path_buf());
                d.dirty = false;
            } else {
                d.file = None;
                d.dirty = true;
            }
            (d, writable)
        };
        let (m, handle) = engine.blocksim_adopt_loaded(d, true)?;
        let model_name = engine.blocksim_registry_mut().diagrams[m].name.clone();
        let snapshot = engine.blocksim_snapshot(Some(&model_name), 0);
        let status = if writable {
            format!("Opened SLX model '{model_name}'")
        } else {
            format!("Opened SLX model as '{model_name}' (unsaved; Save As chooses a file name)")
        };
        return Ok(BdOpenOutcome {
            model: model_name,
            adopted_handle: Some(handle),
            snapshot,
            warnings: Vec::new(),
            status,
            activate,
        });
    }

    if ext.eq_ignore_ascii_case(file::MDL_EXTENSION) {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let d = {
            let reg = engine.blocksim_registry_mut();
            let mut d = if valid_model_name(stem) {
                file::load_with_cancel(path, &mut reg.handles, cancel)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?
            } else {
                let model_name = unique_model_name(reg, stem);
                let source = file::read_bounded_string(path, file::MAX_FILE_BYTES, cancel)
                    .map_err(|e| format!("{}: MDL: {e}", crate::path_label::display(path)))?;
                matrust::blocksim::mdl::from_mdl_str(&source, &model_name, &mut reg.handles, cancel)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?
            };
            if cancel.load(Ordering::Relaxed) {
                return Err("Model opening cancelled".into());
            }
            if reg.model_index(&d.name).is_some() {
                d.name = unique_model_name(reg, &d.name);
            }
            // .mdl is import-only: always open as an unsaved model so Save As .slx or .mrsim
            // preserves the original .mdl file untouched.
            d.file = None;
            d.dirty = true;
            d
        };
        let (m, handle) = engine.blocksim_adopt_loaded(d, true)?;
        let model_name = engine.blocksim_registry_mut().diagrams[m].name.clone();
        let snapshot = engine.blocksim_snapshot(Some(&model_name), 0);
        return Ok(BdOpenOutcome {
            model: model_name,
            adopted_handle: Some(handle),
            snapshot,
            warnings: Vec::new(),
            status: MDL_IMPORT_STATUS.into(),
            activate,
        });
    }

    let source = file::read_bounded_string(path, file::MAX_FILE_BYTES, cancel)
        .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Model opening cancelled".into());
    }

    let fmt = detect_mrsim_format(&source)
        .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;

    match fmt {
        MrsimFormat::BlocksimV2 => {
            let d = {
                let reg = engine.blocksim_registry_mut();
                let mut d = file::from_json(&source, &mut reg.handles)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
                if reg.model_index(&d.name).is_some() {
                    d.name = unique_model_name(reg, &d.name);
                }
                d.file = Some(path.to_path_buf());
                d.dirty = false;
                d
            };
            let (m, handle) = engine.blocksim_adopt_loaded(d, true)?;
            let model_name = engine.blocksim_registry_mut().diagrams[m].name.clone();
            let snapshot = engine.blocksim_snapshot(Some(&model_name), 0);
            Ok(BdOpenOutcome {
                model: model_name.clone(),
                adopted_handle: Some(handle),
                snapshot,
                warnings: Vec::new(),
                status: format!("Opened model '{model_name}'"),
                activate,
            })
        }
        MrsimFormat::LegacyModel { .. } => {
            let (d, warnings) = {
                let reg = engine.blocksim_registry_mut();
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
                let model_name = unique_model_name(reg, stem);
                let converted = from_old_mrsim_json(&source, &model_name, &mut reg.handles)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
                let mut d = converted.diagram;
                // When the filename stem is a valid model identifier and matches the
                // loaded model name, Save writes the new format to `path` while Save As
                // writes to another file, preserving the original old-format file.
                if valid_model_name(stem) && d.name == stem {
                    d.file = Some(path.to_path_buf());
                    d.dirty = false;
                } else {
                    d.file = None;
                    d.dirty = true;
                }
                (d, converted.warnings)
            };
            let (m, handle) = engine.blocksim_adopt_loaded(d, true)?;
            let model_name = engine.blocksim_registry_mut().diagrams[m].name.clone();
            let snapshot = engine.blocksim_snapshot(Some(&model_name), 0);
            let status = if warnings.is_empty() {
                LEGACY_MRSIM_STATUS.to_string()
            } else {
                format!(
                    "Opened legacy .mrsim with {} warning(s); Save writes the new format (Save As keeps a copy of the original).",
                    warnings.len()
                )
            };
            Ok(BdOpenOutcome {
                model: model_name,
                adopted_handle: Some(handle),
                snapshot,
                warnings,
                status,
                activate,
            })
        }
    }
}

/// Adds a filter designed in Filter Designer (`Block::Filter` or
/// `Block::SosFilter`) into `active_model` (or a new untitled model when none
/// is loaded) inside `reg`.
pub fn add_filter_into_registry(
    reg: &mut Registry,
    active_model: Option<&str>,
    block: &Block,
    summary: &str,
) -> matrust::Result<BdOpenOutcome> {
    let (m, created_new) = if let Some(name) = active_model
        && let Some(idx) = reg.model_index(name)
    {
        (idx, false)
    } else {
        let name = reg.untitled_name();
        (reg.new_model(&name)?, true)
    };
    let adopted_handle = created_new.then(|| reg.diagrams[m].handle);
    let model_name = reg.diagrams[m].name.clone();
    let mut warnings = Vec::new();
    let lib_path = library_path_for_old_block(block);
    let row = library::lookup(lib_path)?;
    const ROWS_PER_STRIP: usize = 380;
    let n_existing = reg.diagrams[m].blocks.len();
    let base_name = match block {
        Block::SosFilter { .. } => "SOS Filter",
        _ => "Discrete Filter",
    };
    let actual_name = reg.diagrams[m].unique_name(base_name);
    let mut rec = BlockRec::from_library(row, &actual_name);
    let strip = n_existing / (6 * ROWS_PER_STRIP);
    let col = (n_existing % 6) + strip * 6;
    let row_idx = (n_existing / 6) % ROWS_PER_STRIP;
    let x = 80.0 + (col as f64) * 120.0;
    let y = 80.0 + (row_idx as f64) * 80.0;
    rec.position = bounded_rect(x, y, BLOCK_WIDTH, BLOCK_HEIGHT);
    let block_idx = reg.diagrams[m].insert_block(rec, &mut reg.handles)?;
    match block {
        Block::Filter { b, a } => {
            reg.diagrams[m].set_block_param(
                block_idx,
                "Numerator",
                &fmt_vec(b),
                &mut reg.handles,
            )?;
            reg.diagrams[m].set_block_param(
                block_idx,
                "Denominator",
                &fmt_vec(a),
                &mut reg.handles,
            )?;
            reg.diagrams[m].set_block_param(block_idx, "SampleTime", "-1", &mut reg.handles)?;
        }
        Block::SosFilter { sections } => {
            populate_sos_subsystem(
                &mut reg.diagrams[m],
                &actual_name,
                sections,
                "-1",
                &mut reg.handles,
                &mut warnings,
            )?;
        }
        _ => {}
    }
    reg.diagrams[m].dirty = true;
    reg.note_open(m);
    let snapshot = reg.snapshot(Some(&model_name), 0);
    Ok(BdOpenOutcome {
        model: model_name,
        adopted_handle,
        snapshot,
        warnings,
        status: format!("Added {summary}. Connect its input and a Scope in the diagram."),
        activate: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::Engine;
    use matrust::simulation::{self, SwitchCriteria};
    use std::path::PathBuf;

    fn collect_files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect_files(&path, ext, out);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                out.push(path);
            }
        }
    }

    fn top_level_block_count(d: &Diagram) -> usize {
        d.blocks.iter().filter(|b| b.parent.is_empty()).count()
    }

    fn top_level_wire_count(d: &Diagram) -> usize {
        d.lines
            .iter()
            .filter(|l| d.blocks[l.src.block].parent.is_empty())
            .map(|l| l.dsts.len())
            .sum()
    }

    fn old_wire_count(m: &Model) -> usize {
        let n = m.nodes.len();
        m.nodes
            .iter()
            .flat_map(|node| node.inputs.iter())
            .filter(|&&src| src < n)
            .count()
    }

    /// Exhaustive discriminant tag helper so the compiler verifies every
    /// `simulation::Block` variant is covered in `bd_h1_block_kind_mapping_covers_all_old_kinds`.
    fn old_block_variant_id(block: &Block) -> usize {
        match block {
            Block::Constant { .. } => 0,
            Block::Sine { .. } => 1,
            Block::Step { .. } => 2,
            Block::Gain { .. } => 3,
            Block::Sum => 4,
            Block::Abs => 5,
            Block::UnaryMinus => 6,
            Block::Product { .. } => 7,
            Block::Switch { .. } => 8,
            Block::Bias { .. } => 9,
            Block::Saturation { .. } => 10,
            Block::UnitDelay { .. } => 11,
            Block::DiscreteIntegrator { .. } => 12,
            Block::Filter { .. } => 13,
            Block::SosFilter { .. } => 14,
            Block::Scope => 15,
        }
    }

    #[test]
    fn bd_h1_block_kind_mapping_covers_all_old_kinds() {
        let all_variants: Vec<(Block, &str)> = vec![
            (Block::Constant { value: 2.5 }, "Constant"),
            (
                Block::Sine {
                    amplitude: 1.5,
                    frequency_hz: 2.0,
                    phase: 0.25,
                },
                "Sin",
            ),
            (
                Block::Step {
                    time: 0.5,
                    before: 0.0,
                    after: 1.0,
                },
                "Step",
            ),
            (Block::Gain { gain: 3.0 }, "Gain"),
            (Block::Sum, "Sum"),
            (Block::Abs, "Abs"),
            (Block::UnaryMinus, "UnaryMinus"),
            (
                Block::Product {
                    operations: vec![ProductInput::Multiply, ProductInput::Divide],
                },
                "Product",
            ),
            (
                Block::Switch {
                    criteria: SwitchCriteria::GreaterEqual,
                    threshold: 0.5,
                },
                "Switch",
            ),
            (Block::Bias { bias: -1.0 }, "Bias"),
            (
                Block::Saturation {
                    lower: -2.0,
                    upper: 2.0,
                },
                "Saturate",
            ),
            (Block::UnitDelay { initial: 0.25 }, "UnitDelay"),
            (
                Block::DiscreteIntegrator {
                    initial: 0.5,
                    gain: 2.0,
                    method: IntegratorMethod::ForwardEuler,
                },
                "DiscreteIntegrator",
            ),
            (
                Block::Filter {
                    b: vec![0.5, 0.5],
                    a: vec![1.0, -0.25],
                },
                "DiscreteFilter",
            ),
            (
                Block::SosFilter {
                    sections: vec![[0.25, 0.5, 0.25, 1.0, -0.3, 0.1]],
                },
                "SubSystem",
            ),
            (Block::Scope, "Scope"),
        ];

        // Confirm every variant ID 0..=15 appears.
        let mut seen = [false; 16];
        for (block, expected_type) in &all_variants {
            let id = old_block_variant_id(block);
            seen[id] = true;
            let path = library_path_for_old_block(block);
            let row = library::lookup(path)
                .unwrap_or_else(|e| panic!("missing library row {path} for {block:?}: {e}"));
            assert_eq!(row.block_type, *expected_type, "for {block:?}");
        }
        assert!(
            seen.iter().all(|&ok| ok),
            "all 16 legacy block variants covered"
        );

        // Convert a model containing every variant and check zero warnings and valid blocks.
        let mut nodes = Vec::new();
        for (i, (block, _)) in all_variants.iter().enumerate() {
            let inputs = match block {
                Block::Constant { .. } | Block::Sine { .. } | Block::Step { .. } => vec![],
                Block::Sum => vec![0, 1],
                Block::Product { operations } => vec![0; operations.len()],
                Block::Switch { .. } => vec![0, 1, 2],
                _ => vec![0],
            };
            nodes.push(Node {
                name: format!("B{i}"),
                block: block.clone(),
                inputs,
            });
        }
        let model = Model {
            version: 1,
            sample_time: 0.01,
            steps: 20,
            nodes,
            positions: Vec::new(),
        };
        let mut handles = Handles::default();
        let converted = from_simulation_model(&model, "all_kinds", &mut handles).unwrap();
        assert!(
            converted.warnings.is_empty(),
            "unexpected warnings: {:?}",
            converted.warnings
        );
        assert_eq!(top_level_block_count(&converted.diagram), 16);
        assert_eq!(
            top_level_wire_count(&converted.diagram),
            old_wire_count(&model)
        );

        // Verify the converted model compiles and runs cleanly in blocksim.
        let mut engine = Engine::default();
        let mut reg_handles = engine.blocksim_registry_mut().handles.clone();
        let converted = from_simulation_model(&model, "all_kinds", &mut reg_handles).unwrap();
        engine.blocksim_registry_mut().handles = reg_handles;
        engine
            .blocksim_registry_mut()
            .adopt(converted.diagram)
            .unwrap();
        engine.execute("out = sim('all_kinds');").unwrap();
    }

    #[test]
    fn bd_h1_every_old_fixture_opens() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let slx_root = root.join("tests/fixtures/slx");
        let mrsim_root = root.join("tests/fixtures/mrsim-old");

        let mut slx_files = Vec::new();
        collect_files(&slx_root, "slx", &mut slx_files);
        assert!(
            !slx_files.is_empty(),
            "expected SLX fixtures under {}",
            slx_root.display()
        );

        let mut mrsim_files = Vec::new();
        collect_files(&mrsim_root, "mrsim", &mut mrsim_files);
        assert!(
            mrsim_files.len() >= 5,
            "expected legacy .mrsim fixtures under {}",
            mrsim_root.display()
        );

        let cancel = AtomicBool::new(false);
        let mut opened_slx = 0usize;
        for path in &slx_files {
            let old = simulation::slx::import(path, &cancel);
            let mut engine = Engine::default();
            let outcome =
                open_into_registry(path, &mut engine, true, &cancel).unwrap_or_else(|e| {
                    panic!(
                        "SLX fixture {} failed to open in Stage-4 reader: {e}",
                        path.display()
                    )
                });
            opened_slx += 1;
            let d = outcome.snapshot.diagram.as_ref().expect("diagram snapshot");
            assert!(
                d.file
                    .as_deref()
                    .is_some_and(|p| matrust::document::same_path(p, path)),
                "SLX {} with valid stem must open writable",
                path.display()
            );
            assert!(
                !d.dirty,
                "SLX {} must open clean when stem matches model name",
                path.display()
            );
            assert_eq!(
                outcome.status,
                format!("Opened SLX model '{}'", outcome.model)
            );
            match old {
                Ok(imported) => {
                    assert_eq!(
                        top_level_block_count(d),
                        imported.model.nodes.len(),
                        "block count mismatch for {}",
                        path.display()
                    );
                    assert_eq!(
                        top_level_wire_count(d),
                        old_wire_count(&imported.model),
                        "wire count mismatch for {}",
                        path.display()
                    );
                    if let Ok(old_sim) = imported.model.run(&cancel) {
                        engine
                            .execute(&format!("out = sim('{}');", outcome.model))
                            .unwrap_or_else(|e| panic!("sim failed for {}: {e}", path.display()));
                        let live = engine.blocksim_live(&outcome.model).unwrap();
                        engine
                            .blocksim_run_live(&outcome.model)
                            .unwrap_or_else(|e| {
                                panic!("live run failed for {}: {e}", path.display())
                            });
                        let live_data = live.snapshot();
                        let scopes: Vec<_> =
                            live_data.iter().filter(|t| t.kind == "Scope").collect();
                        assert_eq!(
                            scopes.len(),
                            old_sim.traces.len(),
                            "scope count mismatch for {}",
                            path.display()
                        );
                        for trace in &old_sim.traces {
                            let scope_path = format!("{}/{}", outcome.model, trace.name);
                            let scope = scopes
                                .iter()
                                .find(|s| s.name == scope_path)
                                .unwrap_or_else(|| {
                                    panic!("missing live scope {scope_path} for {}", path.display())
                                });
                            let expected = trace.values.data();
                            assert_eq!(
                                scope.values.len(),
                                expected.len(),
                                "sample count for {}",
                                path.display()
                            );
                            for (k, (&g, &e)) in scope.values.iter().zip(expected).enumerate() {
                                assert!(
                                    (g - e).abs() <= 1e-9 * (1.0 + e.abs()),
                                    "{} sample {k}: got {g}, expected {e}",
                                    path.display()
                                );
                            }
                        }
                    }
                }
                Err(_) => {
                    // Stage-4 reader admits inherited-rate fixtures (slx-import-1512/{chain,feedback}.slx)
                    // that the legacy reader rejected. Verify block/wire counts and scope values.
                    assert_eq!(
                        top_level_block_count(d),
                        4,
                        "expected 4 blocks for {}",
                        path.display()
                    );
                    let expected_wires = if outcome.model == "chain" { 3 } else { 4 };
                    assert_eq!(
                        top_level_wire_count(d),
                        expected_wires,
                        "expected {expected_wires} wires for {}",
                        path.display()
                    );
                    let live = engine.blocksim_live(&outcome.model).unwrap();
                    engine
                        .blocksim_run_live(&outcome.model)
                        .unwrap_or_else(|e| panic!("live run failed for {}: {e}", path.display()));
                    let live_data = live.snapshot();
                    let scope = live_data
                        .iter()
                        .find(|t| t.kind == "Scope")
                        .unwrap_or_else(|| panic!("missing live scope for {}", path.display()));
                    let expected: &[f64] = if outcome.model == "chain" {
                        &[5.0, -6.0, -6.0, -6.0, -6.0]
                    } else {
                        &[5.0, 7.0, 9.0, 11.0, 13.0]
                    };
                    assert_eq!(
                        scope.values.len(),
                        expected.len(),
                        "sample count for {}",
                        path.display()
                    );
                    for (k, (&g, &e)) in scope.values.iter().zip(expected).enumerate() {
                        assert!(
                            (g - e).abs() <= 1e-9 * (1.0 + e.abs()),
                            "{} sample {k}: got {g}, expected {e}",
                            path.display()
                        );
                    }
                }
            }
        }
        assert_eq!(
            opened_slx,
            slx_files.len(),
            "every SLX fixture must open cleanly"
        );
        assert!(
            opened_slx >= 5,
            "expected >= 5 admitted SLX fixtures, got {opened_slx}"
        );

        let mut ran_mrsim = 0usize;
        for path in &mrsim_files {
            let old = Model::load(path).unwrap_or_else(|e| {
                panic!(
                    "legacy fixture {} must load in old tool: {e}",
                    path.display()
                )
            });
            let mut engine = Engine::default();
            let outcome =
                open_into_registry(path, &mut engine, true, &cancel).unwrap_or_else(|e| {
                    panic!(
                        "legacy .mrsim {} failed to open in new tool: {e}",
                        path.display()
                    )
                });
            let d = outcome.snapshot.diagram.as_ref().expect("diagram snapshot");
            assert_eq!(
                top_level_block_count(d),
                old.nodes.len(),
                "block count mismatch for {}",
                path.display()
            );
            assert_eq!(
                top_level_wire_count(d),
                old_wire_count(&old),
                "wire count mismatch for {}",
                path.display()
            );
            assert!(
                outcome.warnings.is_empty(),
                "valid legacy fixture {} should have no warnings: {:?}",
                path.display(),
                outcome.warnings
            );
            if let Ok(old_sim) = old.run(&cancel) {
                ran_mrsim += 1;
                engine
                    .execute(&format!("out = sim('{}');", outcome.model))
                    .unwrap_or_else(|e| panic!("sim failed for {}: {e}", path.display()));
                let live = engine.blocksim_live(&outcome.model).unwrap();
                engine
                    .blocksim_run_live(&outcome.model)
                    .unwrap_or_else(|e| panic!("live run failed for {}: {e}", path.display()));
                let live_data = live.snapshot();
                let scopes: Vec<_> = live_data.iter().filter(|t| t.kind == "Scope").collect();
                assert_eq!(
                    scopes.len(),
                    old_sim.traces.len(),
                    "scope count mismatch for {}",
                    path.display()
                );
                for trace in &old_sim.traces {
                    let scope_path = format!("{}/{}", outcome.model, trace.name);
                    let scope = scopes
                        .iter()
                        .find(|s| s.name == scope_path)
                        .unwrap_or_else(|| {
                            panic!("missing live scope {scope_path} for {}", path.display())
                        });
                    let expected = trace.values.data();
                    assert_eq!(
                        scope.values.len(),
                        expected.len(),
                        "sample count mismatch for {}",
                        path.display()
                    );
                    for (k, (&g, &e)) in scope.values.iter().zip(expected).enumerate() {
                        assert!(
                            (g - e).abs() <= 1e-8 * (1.0 + e.abs()),
                            "{} sample {k}: got {g}, expected {e}",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(
            ran_mrsim >= 5,
            "expected >= 5 runnable legacy .mrsim fixtures, got {ran_mrsim}"
        );
    }

    #[test]
    fn bd_fxr_b_10_legacy_large_chain_and_filter_positions_save_and_reload() {
        // 1. Version-1 legacy model with a chain of 206 blocks (no saved positions).
        let mut nodes = Vec::with_capacity(206);
        nodes.push(Node {
            name: "C0".into(),
            block: Block::Constant { value: 1.0 },
            inputs: vec![],
        });
        for i in 1..206 {
            nodes.push(Node {
                name: format!("G{i}"),
                block: Block::Gain { gain: 1.0 },
                inputs: vec![i - 1],
            });
        }
        let model = Model {
            version: 1,
            sample_time: 0.01,
            steps: 10,
            nodes,
            positions: Vec::new(),
        };
        let mut handles = Handles::default();
        let converted = from_simulation_model(&model, "chain206", &mut handles).unwrap();
        for b in &converted.diagram.blocks {
            assert!(
                b.position
                    .iter()
                    .all(|x| x.is_finite() && x.abs() <= MAX_BLOCKSIM_COORD),
                "generated position {:?} for '{}' exceeds bounds",
                b.position,
                b.name
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chain206.mrsim");
        file::save(&converted.diagram, &path).unwrap();
        let mut load_handles = Handles::default();
        let reloaded = file::load(&path, &mut load_handles)
            .expect("saved converted 206-block model must reload cleanly");
        assert_eq!(reloaded.blocks.len(), 206);
        assert_eq!(reloaded.lines.len(), 205);

        // 2. Filter Designer insertion into a large diagram (>2460 blocks) stays in bounds.
        let mut reg = Registry::default();
        let m = reg.new_model("big_filt").unwrap();
        let row = library::lookup("simulink/Sources/Constant").unwrap();
        for k in 0..2500 {
            let rec = BlockRec::from_library(row, &format!("C{k}"));
            reg.diagrams[m].insert_block(rec, &mut reg.handles).unwrap();
        }
        let outcome = add_filter_into_registry(
            &mut reg,
            Some("big_filt"),
            &Block::Filter {
                b: vec![0.5, 0.5],
                a: vec![1.0],
            },
            "FIR filter",
        )
        .unwrap();
        let d_big = outcome.snapshot.diagram.unwrap();
        let filt_path = dir.path().join("big_filt.mrsim");
        file::save(&d_big, &filt_path).unwrap();
        let mut fh = Handles::default();
        let reloaded_big = file::load(&filt_path, &mut fh)
            .expect("saved large diagram after Filter Designer insertion must reload");
        assert_eq!(reloaded_big.blocks.len(), 2501);

        // 3. file::save must validate before overwriting an existing file.
        let guard_path = dir.path().join("guard.mrsim");
        std::fs::write(&guard_path, "ORIGINAL_CONTENT").unwrap();
        let mut bad = converted.diagram.clone();
        bad.name = "guard".into();
        bad.blocks[0].position = [40_000.0, 0.0, 40_080.0, 40.0];
        assert!(
            file::save(&bad, &guard_path).is_err(),
            "file::save must reject out-of-range positions before writing"
        );
        assert_eq!(
            std::fs::read_to_string(&guard_path).unwrap(),
            "ORIGINAL_CONTENT",
            "rejected save must leave existing file untouched"
        );
    }

    #[test]
    fn bd_fxr_b_11_lenient_huge_input_index_warns_without_wrap_or_panic() {
        let json = r#"{
            "version": 1,
            "sample_time": 0.01,
            "steps": 10,
            "unknown_top_field": true,
            "nodes": [
                {"name": "C", "block": {"type": "Constant", "value": 1.0}, "inputs": []},
                {"name": "G", "block": {"type": "Gain", "gain": 2.0}, "inputs": [18446744073709551613]}
            ]
        }"#;
        let mut handles = Handles::default();
        let converted = from_old_mrsim_json(json, "huge_idx", &mut handles)
            .expect("lenient import with huge out-of-range index must not fail or panic");
        assert_eq!(converted.diagram.blocks.len(), 2);
        assert!(
            converted.diagram.lines.is_empty(),
            "huge out-of-range index must not wrap to block 0: {:?}",
            converted.diagram.lines
        );
        assert!(
            converted
                .warnings
                .iter()
                .any(|w| w.contains("18446744073709551613")),
            "warning must retain original index 18446744073709551613, got: {:?}",
            converted.warnings
        );
    }
}
