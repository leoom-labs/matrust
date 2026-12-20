//! Stage 4 piece s4i: `Model` (`ModelReference`) block expansion with isolated
//! model workspaces and per-instance `ParameterArgumentNames` /
//! `ParameterArgumentValues`.
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/model.html
//! - https://www.mathworks.com/help/simulink/ug/parameterize-instances-of-a-reusable-referenced-model.html
//!
//! [`expand_model_references`] runs on the cloned run `Diagram` before input
//! resolution (`blocksim_input::resolve_inputs`) and compilation
//! (`compile::compile_scoped`), recursively replacing each `ModelReference`
//! block with an atomic `SubSystem` carrying an isolated per-subsystem
//! workspace entry in [`Diagram::scoped_workspaces`].
use super::super::block::R;
use super::super::diagram::{
    BlockRec, Diagram, Handles, MAX_BLOCKS, MAX_LINES, PortKind, PortRef, SignalProps,
};
use super::super::library::{self, PortCounts};
use super::super::registry::valid_model_name;
use super::s4_variant;
use crate::{Array, Matrix};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum nesting depth for recursive `ModelReference` expansion.
pub const MAX_MODELREF_DEPTH: usize = 16;

/// Normalizes a `ModelName` or `ModelNameDialog` value by trimming whitespace,
/// stripping any leading path directory, and stripping an optional `.slx`,
/// `.mdl`, or `.mrsim` file extension.
pub fn normalize_model_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let bytes = base.as_bytes();
    for ext in [".slx", ".mdl", ".mrsim"] {
        let eb = ext.as_bytes();
        if bytes.len() > eb.len() && bytes[bytes.len() - eb.len()..].eq_ignore_ascii_case(eb) {
            return base[..base.len() - ext.len()].to_string();
        }
    }
    base.to_string()
}

/// Returns `(raw_selector, canonical_name)` for a `ModelReference` block,
/// preserving a file extension or path qualifier from `ModelNameDialog` when
/// both parameters refer to the same canonical model.
pub fn model_name_of(b: &BlockRec) -> (String, String) {
    let model_name = b
        .param("ModelName")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let dialog = b
        .param("ModelNameDialog")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw = match (model_name, dialog) {
        (Some(m), Some(d)) => {
            let cm = normalize_model_name(m);
            let cd = normalize_model_name(d);
            if cm == cd {
                if d != cd {
                    d
                } else if m != cm {
                    m
                } else {
                    d
                }
            } else {
                m
            }
        }
        (None, Some(d)) => d,
        (Some(m), None) => m,
        (None, None) => "",
    };
    (raw.to_string(), normalize_model_name(raw))
}

/// Validates the `SimulationMode` parameter of a `ModelReference` block.
pub fn validate_simulation_mode(path: &str, mode: &str) -> R<()> {
    let m = mode.trim();
    if m.is_empty() || m.eq_ignore_ascii_case("Normal") {
        Ok(())
    } else {
        Err(format!(
            "Error in '{path}': SimulationMode '{m}' is not supported yet; use 'Normal'."
        ))
    }
}

/// Parses a bracketed `[nin, nout]` (or `[nin]`) port-count specification saved
/// in `.slx` / `.mdl` files for `ModelReference` blocks.
pub fn parse_ports_bracket(text: &str) -> Option<(usize, usize)> {
    let inner = text.trim().strip_prefix('[')?.strip_suffix(']')?;
    let nums: Vec<usize> = inner
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    match nums.as_slice() {
        [] => Some((0, 0)),
        [nin] if *nin <= library::MAX_PORTS => Some((*nin, 0)),
        [nin, nout, ..] if *nin <= library::MAX_PORTS && *nout <= library::MAX_PORTS => {
            Some((*nin, *nout))
        }
        _ => None,
    }
}

/// Parses a model's `ParameterArgumentNames` config value (comma-separated
/// valid MATLAB identifiers, no duplicates).
pub fn parse_argument_names(model_name: &str, text: &str) -> R<Vec<String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in trimmed.split(',') {
        let name = raw.trim();
        if name.is_empty() || !valid_model_name(name) {
            return Err(format!(
                "Invalid ParameterArgumentNames '{text}' on model '{model_name}': '{name}' is not a valid variable name."
            ));
        }
        if !seen.insert(name.to_string()) {
            return Err(format!(
                "Invalid ParameterArgumentNames '{text}' on model '{model_name}': duplicate argument name '{name}'."
            ));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// Splits `text` on top-level commas (outside `()`, `[]`, `{}`, `'...'`, `"..."`).
fn split_top_level_commas(text: &str) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut before = ' ';
    for c in text.chars() {
        let item = items.last_mut().unwrap();
        if let Some(q) = quote {
            item.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' if !(before.is_alphanumeric()
                || matches!(before, ')' | ']' | '}' | '\'' | '.' | '_')) =>
            {
                quote = Some(c);
            }
            '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                items.push(String::new());
                before = ' ';
                continue;
            }
            _ => {}
        }
        item.push(c);
        if !c.is_whitespace() {
            before = c;
        }
    }
    items.into_iter().map(|s| s.trim().to_string()).collect()
}

/// Finds the byte index of a top-level single `=` assignment separator in `item`
/// (excluding `==`, `~=`, `<=`, `>=` and anything inside brackets or quotes).
fn find_top_level_assign(item: &str) -> Option<usize> {
    let bytes = item.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut before = b' ';
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\''
                if !(before.is_ascii_alphanumeric()
                    || matches!(before, b')' | b']' | b'}' | b'\'' | b'.' | b'_')) =>
            {
                quote = Some(b);
            }
            b'"' => quote = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                let prev = if i > 0 { bytes[i - 1] } else { 0 };
                let next = bytes.get(i + 1).copied().unwrap_or(0);
                if next == b'=' {
                    i += 2;
                    before = b'=';
                    continue;
                }
                if !matches!(prev, b'~' | b'<' | b'>' | b'=') {
                    return Some(i);
                }
            }
            _ => {}
        }
        if !b.is_ascii_whitespace() {
            before = b;
        }
        i += 1;
    }
    None
}

/// Parsed `ParameterArgumentValues` on a `ModelReference` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamArgSpec {
    /// Named pairs `K=5, b=2` (including the empty list).
    Named(Vec<(String, String)>),
    /// Positional expressions `5, 2` matched in order to `ParameterArgumentNames`.
    Positional(Vec<String>),
}

/// Parses a `ParameterArgumentValues` string into named pairs or positional
/// expressions.
pub fn parse_argument_values(path: &str, text: &str) -> R<ParamArgSpec> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(ParamArgSpec::Named(Vec::new()));
    }
    let items = split_top_level_commas(trimmed);
    let mut named: Vec<(String, String)> = Vec::new();
    let mut positional: Vec<String> = Vec::new();
    let mut seen_names = BTreeSet::new();
    for item in items {
        if item.is_empty() {
            return Err(format!(
                "Error in '{path}': invalid ParameterArgumentValues '{text}': empty entry."
            ));
        }
        if let Some(eq) = find_top_level_assign(&item) {
            let lhs = item[..eq].trim();
            let rhs = item[eq + 1..].trim();
            if !valid_model_name(lhs) {
                return Err(format!(
                    "Error in '{path}': invalid ParameterArgumentValues '{text}': '{lhs}' is not a valid argument name."
                ));
            }
            if rhs.is_empty() {
                return Err(format!(
                    "Error in '{path}': invalid ParameterArgumentValues '{text}': missing value for argument '{lhs}'."
                ));
            }
            if !seen_names.insert(lhs.to_string()) {
                return Err(format!(
                    "Error in '{path}': invalid ParameterArgumentValues '{text}': duplicate argument '{lhs}'."
                ));
            }
            named.push((lhs.to_string(), rhs.to_string()));
        } else {
            positional.push(item);
        }
    }
    if !named.is_empty() && !positional.is_empty() {
        return Err(format!(
            "Error in '{path}': invalid ParameterArgumentValues '{text}': cannot mix positional and name=value arguments."
        ));
    }
    if !positional.is_empty() {
        Ok(ParamArgSpec::Positional(positional))
    } else {
        Ok(ParamArgSpec::Named(named))
    }
}

/// Matches parsed `ParameterArgumentValues` against a child model's formal
/// `ParameterArgumentNames`, returning `(arg_name, expr_text)` bindings.
pub fn resolve_argument_bindings(
    path: &str,
    child_name: &str,
    formal_names: &[String],
    spec: &ParamArgSpec,
) -> R<Vec<(String, String)>> {
    match spec {
        ParamArgSpec::Named(pairs) => {
            for (name, _) in pairs {
                if !formal_names.iter().any(|f| f == name) {
                    return Err(format!(
                        "Error in '{path}': parameter argument '{name}' is not declared in ParameterArgumentNames of referenced model '{child_name}'."
                    ));
                }
            }
            Ok(pairs.clone())
        }
        ParamArgSpec::Positional(exprs) => {
            if exprs.len() != formal_names.len() {
                return Err(format!(
                    "Error in '{path}': ParameterArgumentValues provides {} positional value(s), but referenced model '{child_name}' declares {} ParameterArgumentNames.",
                    exprs.len(),
                    formal_names.len()
                ));
            }
            Ok(formal_names
                .iter()
                .cloned()
                .zip(exprs.iter().cloned())
                .collect())
        }
    }
}

fn format_scalar_literal(v: f64) -> String {
    if v.is_nan() {
        "NaN".to_string()
    } else if v == f64::INFINITY {
        "Inf".to_string()
    } else if v == f64::NEG_INFINITY {
        "-Inf".to_string()
    } else if v == 0.0 {
        "0".to_string()
    } else if v.fract() == 0.0 && v.abs() <= 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v:?}")
    }
}

/// Formats a real 2-D `Matrix` as a MATLAB literal expression for storing
/// struct-supplied `ParameterArgumentValues`.
pub fn format_matrix_literal(m: &Matrix) -> R<String> {
    if m.is_nd() {
        return Err(
            "ParameterArgumentValues numeric value must have at most two dimensions.".into(),
        );
    }
    if m.is_empty() {
        return Ok("[]".to_string());
    }
    let (r, c) = (m.rows(), m.cols());
    let data = m.data();
    if r == 1 && c == 1 {
        return Ok(format_scalar_literal(data[0]));
    }
    let rows: Vec<String> = (0..r)
        .map(|i| {
            (0..c)
                .map(|j| format_scalar_literal(data[j * r + i]))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    Ok(format!("[{}]", rows.join("; ")))
}

/// Returns whether `d` contains any `ModelReference` block.
pub fn has_model_references(d: &Diagram) -> bool {
    d.blocks.iter().any(|b| b.block_type == "ModelReference")
}

/// Returns whether `d` contains any compile-time variant blocks.
fn has_variant_blocks(d: &Diagram) -> bool {
    d.blocks.iter().any(|b| {
        matches!(b.block_type.as_str(), "VariantSource" | "VariantSink")
            || (b.block_type == "SubSystem"
                && b.mask_type.is_empty()
                && b.param("Variant")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("on")))
    })
}

/// Engine callbacks used during recursive `ModelReference` expansion.
pub trait ModelRefHost {
    /// Checks cancellation.
    fn check_cancel(&self) -> R<()>;
    /// Loads a referenced model by `(raw_name, canonical_name)` without
    /// mutating the engine's loaded-model registry. Returns
    /// `Ok(Some((diagram, from_registry)))` if found, `Ok(None)` if not found.
    fn load_model(&mut self, raw_name: &str, canonical: &str) -> R<Option<(Diagram, bool)>>;
    /// Runs a referenced model's `InitFcn` in the clean base workspace.
    fn run_init_fcn(&mut self, model_name: &str, code: &str) -> R<()>;
    /// Unwraps `Simulink.Parameter` entries in a model workspace map and
    /// applies any per-model `SimulationInput` overrides for `model_name`.
    fn prepare_child_workspace(
        &mut self,
        model_name: &str,
        ws: &BTreeMap<String, Array>,
    ) -> R<BTreeMap<String, Array>>;
    /// Evaluates a numeric MATLAB expression (for variant controls) with
    /// `scope_ws` shadowing the base workspace (+ global SimulationInput vars).
    fn eval_numeric_in(&mut self, scope_ws: &BTreeMap<String, Array>, expr: &str) -> R<Matrix>;
    /// Evaluates a `ParameterArgumentValues` expression to an `Array`
    /// (unwrapping `Simulink.Parameter`) with `scope_ws` shadowing the base
    /// workspace (+ global SimulationInput vars).
    fn eval_arg_in(&mut self, scope_ws: &BTreeMap<String, Array>, expr: &str) -> R<Array>;
}

/// Recursively expands all `ModelReference` blocks in `d` (a cloned run
/// diagram), returning the set of referenced model names expanded.
pub fn expand_model_references(
    d: &mut Diagram,
    root_ws: &BTreeMap<String, Array>,
    handles: &mut Handles,
    host: &mut dyn ModelRefHost,
) -> R<BTreeSet<String>> {
    if !has_model_references(d) {
        return Ok(BTreeSet::new());
    }
    let mut stack = vec![d.name.clone()];
    let mut inited = BTreeSet::from([d.name.clone()]);
    let mut visited = BTreeSet::new();
    let display_prefix = d.name.clone();
    expand_diagram(
        d,
        root_ws,
        &mut stack,
        0,
        &mut inited,
        &mut visited,
        &display_prefix,
        handles,
        host,
    )?;
    Ok(visited)
}

#[allow(clippy::too_many_arguments)]
fn expand_diagram(
    d: &mut Diagram,
    parent_ws: &BTreeMap<String, Array>,
    stack: &mut Vec<String>,
    depth: usize,
    inited: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
    display_prefix: &str,
    handles: &mut Handles,
    host: &mut dyn ModelRefHost,
) -> R<()> {
    host.check_cancel()?;

    // Prune compile-time variants in this model's own workspace before
    // expanding any ModelReference blocks, so inactive variant choices are
    // never loaded or expanded, and variants inside referenced models evaluate
    // against that instance's isolated workspace.
    if has_variant_blocks(d) {
        let mut eval_fn = |expr: &str| host.eval_numeric_in(parent_ws, expr);
        if let Cow::Owned(pruned) = s4_variant::resolve_variants(d, &mut eval_fn)? {
            *d = pruned;
        }
    }

    let mut b_idx = 0usize;
    while b_idx < d.blocks.len() {
        if d.blocks[b_idx].block_type != "ModelReference" {
            b_idx += 1;
            continue;
        }
        host.check_cancel()?;
        let inner = d.inner_path(b_idx);
        let blk_path = format!("{display_prefix}/{inner}");

        let sim_mode = d.blocks[b_idx]
            .param("SimulationMode")
            .unwrap_or("Normal")
            .to_string();
        validate_simulation_mode(&blk_path, &sim_mode)?;

        let (raw_name, child_name) = model_name_of(&d.blocks[b_idx]);
        if child_name.is_empty() {
            return Err(format!(
                "Error in '{blk_path}': parameter 'ModelName' is empty; specify the name of the referenced model."
            ));
        }

        if let Some(pos) = stack.iter().position(|n| n == &child_name) {
            let mut chain: Vec<String> = stack[pos..].iter().map(|n| format!("'{n}'")).collect();
            chain.push(format!("'{child_name}'"));
            return Err(format!(
                "Error in '{blk_path}': cyclic model reference ({}).",
                chain.join(" -> ")
            ));
        }
        if depth >= MAX_MODELREF_DEPTH {
            return Err(format!(
                "Error in '{blk_path}': model reference nesting exceeds maximum depth of {MAX_MODELREF_DEPTH}."
            ));
        }

        let Some((mut d_child, from_registry)) = host.load_model(&raw_name, &child_name)? else {
            return Err(format!(
                "Error in '{blk_path}': referenced model '{child_name}' is not loaded and no model file was found on the path."
            ));
        };

        // Run referenced model's InitFcn once per referenced model before
        // compiling its blocks. If the child is loaded in the registry and
        // InitFcn ran, reload it so any edits made by InitFcn take effect.
        if inited.insert(child_name.clone()) {
            let init_code = d_child
                .config_key("InitFcn")
                .map(|k| d_child.config[k].clone())
                .unwrap_or_default();
            if !init_code.trim().is_empty() {
                host.run_init_fcn(&child_name, &init_code)?;
                if from_registry
                    && let Some((fresh, _)) = host.load_model(&raw_name, &child_name)?
                {
                    d_child = fresh;
                }
            }
        }
        visited.insert(child_name.clone());

        // Validate port counts against connected lines on the ModelReference block.
        let child_in = d_child.inports().len();
        let child_out = d_child.outports().len();
        let max_in = d
            .lines
            .iter()
            .flat_map(|l| l.dsts.iter())
            .filter(|p| p.block == b_idx && p.kind == PortKind::Inport)
            .map(|p| p.port)
            .max()
            .unwrap_or(0);
        let max_out = d
            .lines
            .iter()
            .filter(|l| l.src.block == b_idx && l.src.kind == PortKind::Outport)
            .map(|l| l.src.port)
            .max()
            .unwrap_or(0);
        if max_in > child_in || max_out > child_out {
            return Err(format!(
                "Error in '{blk_path}': referenced model '{child_name}' has {child_in} input port(s) and {child_out} output port(s), which cannot satisfy connected ports (input {max_in}, output {max_out})."
            ));
        }

        // Parse formal ParameterArgumentNames on child and ParameterArgumentValues
        // on this instance, evaluating argument expressions in the parent's workspace.
        let formal_text = d_child
            .config_key("ParameterArgumentNames")
            .map(|k| d_child.config[k].clone())
            .unwrap_or_default();
        let formal_names = parse_argument_names(&child_name, &formal_text)?;
        let arg_vals_text = d.blocks[b_idx]
            .param("ParameterArgumentValues")
            .unwrap_or("")
            .to_string();
        let arg_spec = parse_argument_values(&blk_path, &arg_vals_text)?;
        let bindings = resolve_argument_bindings(&blk_path, &child_name, &formal_names, &arg_spec)?;

        let mask_vars = if bindings.is_empty() || d.blocks[b_idx].parent.is_empty() {
            Vec::new()
        } else {
            let mut scoped_eval = |ws_scope: &str, text: &str| {
                if let Some(ws) = d.scoped_workspaces.get(ws_scope) {
                    host.eval_numeric_in(ws, text)
                } else {
                    host.eval_numeric_in(parent_ws, text)
                }
            };
            super::p1::ancestor_mask_vars(d, &d.blocks[b_idx].parent, &mut scoped_eval)?
        };
        let mut child_ws = host.prepare_child_workspace(&child_name, &d_child.workspace)?;
        for (arg_name, expr) in bindings {
            let eff_expr = super::p1::substitute(&expr, &mask_vars);
            let val = host.eval_arg_in(parent_ws, &eff_expr).map_err(|e| {
                format!(
                    "Error in '{blk_path}': parameter argument '{arg_name}' ('{expr}') cannot be evaluated: {e}"
                )
            })?;
            child_ws.insert(arg_name, val);
        }

        // Recursively expand any nested ModelReference blocks inside d_child
        // using child_ws as the parent workspace for that level.
        stack.push(child_name.clone());
        let nested_res = expand_diagram(
            &mut d_child,
            &child_ws,
            stack,
            depth + 1,
            inited,
            visited,
            &blk_path,
            handles,
            host,
        );
        stack.pop();
        nested_res?;

        // Check block/line bounds before splicing.
        if d.blocks.len().saturating_add(d_child.blocks.len()) > MAX_BLOCKS {
            return Err(format!(
                "Error in '{blk_path}': expanding referenced model '{child_name}' exceeds the maximum of {MAX_BLOCKS} blocks."
            ));
        }
        if d.lines.len().saturating_add(d_child.lines.len()) > MAX_LINES {
            return Err(format!(
                "Error in '{blk_path}': expanding referenced model '{child_name}' exceeds the maximum of {MAX_LINES} lines."
            ));
        }

        splice_child_into_parent(d, b_idx, d_child, child_ws, child_in, child_out, handles)?;
        b_idx += 1;
    }

    Ok(())
}

/// Replaces `d.blocks[b_idx]` (a `ModelReference` block) with an atomic
/// `SubSystem`, splices all blocks/lines/scoped workspaces of `d_child` under
/// that subsystem's `inner_path`, and preserves parent lines and output signal
/// properties.
fn splice_child_into_parent(
    d: &mut Diagram,
    b_idx: usize,
    d_child: Diagram,
    child_ws: BTreeMap<String, Array>,
    child_in: usize,
    child_out: usize,
    handles: &mut Handles,
) -> R<()> {
    let sub_scope = d.inner_path(b_idx);

    // Save any signal name / logging set on the ModelReference block's output ports.
    let saved_signals: Vec<(usize, SignalProps)> = (1..=d.blocks[b_idx].ports.outport.len())
        .filter_map(|p| {
            let props = d.signal(PortRef {
                block: b_idx,
                port: p,
                kind: PortKind::Outport,
            });
            if !props.name.is_empty() || props.logged {
                Some((p, props))
            } else {
                None
            }
        })
        .collect();

    // Replace ModelReference in-place with an atomic SubSystem, preserving
    // name, parent, position, handle, attributes, and existing parent lines.
    let atomic_row = library::lookup("simulink/Ports & Subsystems/Atomic Subsystem")?;
    let fresh = BlockRec::from_library(atomic_row, &d.blocks[b_idx].name);
    d.replace_block_with(
        b_idx,
        fresh,
        PortCounts {
            inputs: child_in,
            outputs: child_out,
            state: 0,
        },
        handles,
    );

    let base_idx = d.blocks.len();
    let child_block_count = d_child.blocks.len();
    let mut global_goto_tags: BTreeSet<String> = BTreeSet::new();
    let mut existing_root_vis: BTreeSet<String> = BTreeSet::new();

    for mut cb in d_child.blocks {
        cb.parent = if cb.parent.is_empty() {
            sub_scope.clone()
        } else {
            format!("{sub_scope}/{}", cb.parent)
        };
        cb.handle = handles.next();
        remap_port_handles(&mut cb, handles);

        // Scope global Goto blocks to the referenced model boundary so
        // multiple instances of the same child model never collide on tags.
        if cb.block_type == "Goto"
            && let Some(vk) = cb.param_index("TagVisibility")
            && cb.params[vk].1.trim().eq_ignore_ascii_case("global")
        {
            cb.params[vk].1 = "scoped".to_string();
            if let Some(tag) = cb.param("GotoTag").map(str::trim).filter(|s| !s.is_empty()) {
                global_goto_tags.insert(tag.to_string());
            }
        } else if cb.block_type == "GotoTagVisibility"
            && cb.parent == sub_scope
            && let Some(tag) = cb.param("GotoTag").map(str::trim).filter(|s| !s.is_empty())
        {
            existing_root_vis.insert(tag.to_string());
        }

        d.blocks.push(cb);
    }

    // Add synthetic GotoTagVisibility blocks at the referenced model's
    // subsystem root for any converted global Goto tags.
    if !global_goto_tags.is_empty()
        && let Ok(vis_row) = library::lookup("simulink/Signal Routing/Goto Tag Visibility")
    {
        for tag in global_goto_tags {
            if existing_root_vis.contains(&tag) {
                continue;
            }
            let name = d.unique_name_in(&sub_scope, "__modelref_vis");
            let mut vis = BlockRec::from_library(vis_row, &name);
            vis.parent = sub_scope.clone();
            if let Some(k) = vis.param_index("GotoTag") {
                vis.params[k].1 = tag;
            }
            vis.handle = handles.next();
            d.blocks.push(vis);
        }
    }

    for mut line in d_child.lines {
        line.src.block += base_idx;
        for dst in &mut line.dsts {
            dst.block += base_idx;
        }
        line.handle = handles.next();
        d.lines.push(line);
    }

    // Forward signal names / logging from the ModelReference output ports onto
    // the internal sources driving the child's root Outport blocks.
    for (port_1based, props) in saved_signals {
        let out_blk = (base_idx..base_idx + child_block_count).find(|&i| {
            d.blocks[i].parent == sub_scope
                && d.blocks[i].block_type == "Outport"
                && d.blocks[i]
                    .param("Port")
                    .and_then(|p| p.trim().parse::<usize>().ok())
                    == Some(port_1based)
        });
        if let Some(out_blk) = out_blk
            && let Some(l) = d.line_into(PortRef {
                block: out_blk,
                port: 1,
                kind: PortKind::Inport,
            })
        {
            let src = d.lines[l].src;
            let _ = d.set_signal(src, |s| {
                if props.logged {
                    s.logged = true;
                }
                if s.name.is_empty() && !props.name.is_empty() {
                    s.name = props.name.clone();
                }
            });
        }
    }

    // Prefix any nested scoped workspaces and bind this instance's workspace.
    for (nested_scope, nested_ws) in d_child.scoped_workspaces {
        let full = if nested_scope.is_empty() {
            sub_scope.clone()
        } else {
            format!("{sub_scope}/{nested_scope}")
        };
        d.scoped_workspaces.insert(full, nested_ws);
    }
    d.scoped_workspaces.insert(sub_scope, child_ws);
    Ok(())
}

/// Assigns fresh handles to all ports of `b` and updates `b.ports.signals` to
/// reference the new handles so cloned instances never share port handles.
fn remap_port_handles(b: &mut BlockRec, handles: &mut Handles) {
    let mut map = Vec::new();
    for h in &mut b.ports.inport {
        let new_h = handles.next();
        *h = new_h;
    }
    for h in &mut b.ports.outport {
        let old = *h;
        let new_h = handles.next();
        *h = new_h;
        map.push((old, new_h));
    }
    for h in &mut b.ports.state {
        let old = *h;
        let new_h = handles.next();
        *h = new_h;
        map.push((old, new_h));
    }
    for (sig_h, _) in &mut b.ports.signals {
        if let Some((_, new_h)) = map.iter().find(|(old, _)| old.to_bits() == sig_h.to_bits()) {
            *sig_h = *new_h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_model_names_and_extensions() {
        assert_eq!(normalize_model_name("plant"), "plant");
        assert_eq!(normalize_model_name(" plant.slx "), "plant");
        assert_eq!(normalize_model_name("plant.MDL"), "plant");
        assert_eq!(normalize_model_name("plant.mrsim"), "plant");
        assert_eq!(normalize_model_name(""), "");
    }

    #[test]
    fn parses_argument_names_and_values() {
        assert_eq!(
            parse_argument_names("m", "K, b, gain_2").unwrap(),
            vec!["K", "b", "gain_2"]
        );
        assert!(parse_argument_names("m", "").unwrap().is_empty());
        assert!(parse_argument_names("m", "K, K").is_err());
        assert!(parse_argument_names("m", "1bad").is_err());

        assert_eq!(
            parse_argument_values("top/M", "K = 5, b = [1, 2; 3, 4]").unwrap(),
            ParamArgSpec::Named(vec![
                ("K".into(), "5".into()),
                ("b".into(), "[1, 2; 3, 4]".into()),
            ])
        );
        assert_eq!(
            parse_argument_values("top/M", "5, [1, 2], a == 1").unwrap(),
            ParamArgSpec::Positional(vec!["5".into(), "[1, 2]".into(), "a == 1".into()])
        );
        assert!(parse_argument_values("top/M", "5, K=2").is_err());
        assert!(parse_argument_values("top/M", "K=1, K=2").is_err());
        assert!(parse_argument_values("top/M", "K=").is_err());
    }

    #[test]
    fn formats_matrix_literals() {
        assert_eq!(format_matrix_literal(&Matrix::scalar(5.0)).unwrap(), "5");
        assert_eq!(
            format_matrix_literal(&Matrix::from_column_vec(2, 2, vec![1., 3., 2., 4.]).unwrap())
                .unwrap(),
            "[1 2; 3 4]"
        );
        assert_eq!(
            format_matrix_literal(&Matrix::filled(0, 0, 0.).unwrap()).unwrap(),
            "[]"
        );
    }

    #[test]
    fn parses_ports_bracket_values() {
        assert_eq!(parse_ports_bracket("[2, 3]"), Some((2, 3)));
        assert_eq!(parse_ports_bracket("[1 2]"), Some((1, 2)));
        assert_eq!(parse_ports_bracket("[1]"), Some((1, 0)));
        assert_eq!(parse_ports_bracket("[]"), Some((0, 0)));
        assert_eq!(parse_ports_bracket("bad"), None);
    }
}
