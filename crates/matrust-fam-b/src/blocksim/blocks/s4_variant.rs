//! Stage 4 piece s4h: compile-time variant resolution for `Variant Subsystem`,
//! `Variant Source`, and `Variant Sink`.
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/variantsubsystem.html
//! - https://www.mathworks.com/help/simulink/slref/variantsource.html
//! - https://www.mathworks.com/help/simulink/slref/variantsink.html
//!
//! [`resolve_variants`] runs at the start of `compile::flatten_iterators`,
//! before iterator preparation (`p2::prepare`), subsystem flattening
//! (`p1::flatten`), Goto/From resolution (`r2::resolve_tags`), and block
//! compilation, so inactive choices are pruned before any of their parameters
//! or nested blocks are evaluated.
use super::super::block::R;
use super::super::diagram::{BlockRec, Diagram, Line, PortHandles, PortKind, PortRef, SignalProps};
use super::p1::{ancestor_mask_vars, is_subsystem, substitute};
use super::{Eval, ScopedEval};
use std::borrow::Cow;
use std::collections::VecDeque;

/// Maximum number of variant control entries accepted in `VariantControls`.
pub const MAX_VARIANT_CONTROLS: usize = 64;

/// Parses a `VariantControls` literal such as `{'V == 1', 'V == 2'}`.
/// Supports single-quoted entries, comma/semicolon/whitespace separators, and
/// `''` escaped single quotes inside entries, with `1..=64` non-empty entries.
pub fn parse_variant_controls(text: &str) -> Result<Vec<String>, String> {
    let bad = |why: &str| {
        format!(
            "Invalid setting '{text}' for parameter 'VariantControls': {why} (use a cell array literal such as {{'V == 1', 'V == 2'}})."
        )
    };
    let trimmed = text.trim();
    let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return Err(bad("expected braces '{...}'"));
    };
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0;
    let mut entries = Vec::new();
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    while i < chars.len() {
        if chars[i] != '\'' {
            return Err(bad("each entry must be a single-quoted character vector"));
        }
        i += 1;
        let mut entry = String::new();
        let mut closed = false;
        while i < chars.len() {
            if chars[i] == '\'' {
                if chars.get(i + 1) == Some(&'\'') {
                    entry.push('\'');
                    i += 2;
                } else {
                    i += 1;
                    closed = true;
                    break;
                }
            } else {
                entry.push(chars[i]);
                i += 1;
            }
        }
        if !closed {
            return Err(bad("unterminated single-quoted entry"));
        }
        if entry.trim().is_empty() {
            return Err(bad("variant control entries cannot be empty"));
        }
        entries.push(entry);
        if entries.len() > MAX_VARIANT_CONTROLS {
            return Err(bad(&format!(
                "at most {MAX_VARIANT_CONTROLS} variant controls are supported"
            )));
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i == chars.len() {
            break;
        }
        if matches!(chars[i], ',' | ';') {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i == chars.len() {
                return Err(bad("trailing separator without another entry"));
            }
        } else if chars[i] != '\'' {
            return Err(bad("unexpected separator between entries"));
        }
    }
    if entries.is_empty() {
        return Err(bad("must contain at least 1 entry"));
    }
    Ok(entries)
}

/// Formats variant control entries as a MATLAB cell-array literal
/// `{'expr1', 'expr2'}` with `''` escaping for embedded single quotes.
pub fn format_variant_controls(entries: &[String]) -> String {
    let mut out = String::from("{");
    for (idx, item) in entries.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push('\'');
        for ch in item.chars() {
            if ch == '\'' {
                out.push_str("''");
            } else {
                out.push(ch);
            }
        }
        out.push('\'');
    }
    out.push('}');
    out
}

/// Parsed `Variant` parameter on a `SubSystem` block.
enum VariantFlag<'a> {
    Off,
    On,
    Invalid(&'a str),
}

fn variant_flag(b: &BlockRec) -> VariantFlag<'_> {
    if !is_subsystem(b) {
        return VariantFlag::Off;
    }
    let v = b.param("Variant").unwrap_or("off").trim();
    if v.eq_ignore_ascii_case("on") {
        VariantFlag::On
    } else if v.eq_ignore_ascii_case("off") || v.is_empty() {
        VariantFlag::Off
    } else {
        VariantFlag::Invalid(v)
    }
}

fn validate_variant_flags(d: &Diagram) -> R<()> {
    for (i, b) in d.blocks.iter().enumerate() {
        if let VariantFlag::Invalid(v) = variant_flag(b) {
            return Err(format!(
                "Error in '{}': parameter 'Variant' must be 'on' or 'off', not '{v}'.",
                d.block_path(i)
            ));
        }
    }
    Ok(())
}

fn is_variant_source(b: &BlockRec) -> bool {
    b.block_type == "VariantSource" && b.mask_type.is_empty()
}

fn is_variant_sink(b: &BlockRec) -> bool {
    b.block_type == "VariantSink" && b.mask_type.is_empty()
}

/// Evaluates variant conditions for one variant block.
/// `choices` holds `(control_text, label_fallback_or_display)` pairs.
/// For a Variant Subsystem, `is_subsystem_block` is true so an empty
/// `VariantControl` falls back to the child block name in label mode.
fn select_active_choice(
    path: &str,
    mode_text: &str,
    label_target: &str,
    allow_zero_text: &str,
    choices: &[(String, String)],
    is_subsystem_block: bool,
    eval: &mut Eval,
) -> R<Option<usize>> {
    let allow_zero = match allow_zero_text.trim().to_ascii_lowercase().as_str() {
        "on" => true,
        "off" | "" => false,
        other => {
            return Err(format!(
                "Error in '{path}': parameter 'AllowZeroActiveVariantControls' must be 'on' or 'off', not '{other}'."
            ));
        }
    };
    let mode = mode_text.trim().to_ascii_lowercase();
    let mut active: Vec<usize> = Vec::new();
    match mode.as_str() {
        "expression" | "" => {
            let mut defaults: Vec<usize> = Vec::new();
            for (idx, (ctrl, disp)) in choices.iter().enumerate() {
                let c = ctrl.trim();
                if c.eq_ignore_ascii_case("(default)") {
                    defaults.push(idx);
                } else if c.is_empty() {
                    return Err(format!(
                        "Error in '{path}': variant control for '{disp}' is empty."
                    ));
                } else {
                    let m = eval(c).map_err(|e| {
                        format!("Error in '{path}': variant control '{c}' cannot be evaluated: {e}")
                    })?;
                    match m.data() {
                        [x] if x.is_finite() => {
                            if *x != 0.0 {
                                active.push(idx);
                            }
                        }
                        _ => {
                            return Err(format!(
                                "Error in '{path}': variant control '{c}' must evaluate to a finite scalar."
                            ));
                        }
                    }
                }
            }
            if active.is_empty() {
                active = defaults;
            }
        }
        "label" => {
            let target = label_target.trim();
            if !target.is_empty() {
                for (idx, (ctrl, disp)) in choices.iter().enumerate() {
                    let candidate = if is_subsystem_block && ctrl.trim().is_empty() {
                        disp.trim()
                    } else {
                        ctrl.trim()
                    };
                    if !candidate.eq_ignore_ascii_case("(default)") && candidate == target {
                        active.push(idx);
                    }
                }
            }
        }
        _ => {
            return Err(format!(
                "Error in '{path}': invalid setting '{}' for parameter 'VariantControlMode': use 'expression' or 'label'.",
                mode_text.trim()
            ));
        }
    }

    if active.len() > 1 {
        let names: Vec<String> = active
            .iter()
            .map(|&i| {
                let c = choices[i].0.trim();
                if c.is_empty() {
                    format!("'{}'", choices[i].1)
                } else {
                    format!("'{c}'")
                }
            })
            .collect();
        return Err(format!(
            "Error in '{path}': more than one active variant choice ({}).",
            names.join(", ")
        ));
    }
    if active.is_empty() {
        if allow_zero {
            return Ok(None);
        }
        return Err(format!("Error in '{path}': no active variant choice."));
    }
    Ok(Some(active[0]))
}

fn port_order(b: &BlockRec) -> usize {
    b.param("Port")
        .and_then(|p| p.trim().parse::<usize>().ok())
        .unwrap_or(usize::MAX)
}

fn merge_signal_props(d: &mut Diagram, src: PortRef, extra: &SignalProps) {
    if !extra.logged && extra.name.is_empty() {
        return;
    }
    let _ = d.set_signal(src, |p| {
        if extra.logged {
            p.logged = true;
        }
        if p.name.is_empty() && !extra.name.is_empty() {
            p.name = extra.name.clone();
        }
    });
}

fn append_dsts_to_source(d: &mut Diagram, src: PortRef, dsts: &[PortRef]) {
    if dsts.is_empty() {
        return;
    }
    if let Some(l) = d.line_from(src) {
        for &dst in dsts {
            if !d.lines[l].dsts.contains(&dst) {
                d.lines[l].dsts.push(dst);
            }
        }
    } else {
        d.lines.push(Line {
            src,
            dsts: dsts.to_vec(),
            handle: f64::NAN,
        });
    }
}

fn insert_synthetic_ground(d: &mut Diagram, scope: &str) -> usize {
    let name = d.unique_name_in(scope, "__variant_ground");
    let rec = BlockRec {
        name,
        block_type: "Ground".to_string(),
        mask_type: String::new(),
        params: Vec::new(),
        attrs: Vec::new(),
        position: [0., 0., 30., 30.],
        handle: 0.0,
        ports: PortHandles {
            inport: Vec::new(),
            outport: vec![f64::NAN],
            state: Vec::new(),
            signals: Vec::new(),
        },
        parent: scope.to_string(),
        loaded: None,
        chart: None,
    };
    let idx = d.blocks.len();
    d.blocks.push(rec);
    idx
}

fn is_side_effect_block(b: &BlockRec) -> bool {
    matches!(
        b.block_type.as_str(),
        "Inport"
            | "Outport"
            | "ToWorkspace"
            | "ToFile"
            | "Scope"
            | "Display"
            | "XYGraph"
            | "StopSimulation"
            | "Terminator"
            | "Goto"
            | "GotoTagVisibility"
            | "DataStoreMemory"
            | "DataStoreWrite"
            | "EnablePort"
            | "TriggerPort"
            | "ActionPort"
            | "ForIterator"
            | "WhileIterator"
    )
}

fn path_below(path: &str, below: &str) -> bool {
    let Some(rest) = path.strip_prefix(below) else {
        return false;
    };
    let run = 1 + rest.bytes().take_while(|&c| c == b'/').count();
    run % 2 == 1
}

fn has_side_effects(d: &Diagram, idx: usize) -> bool {
    let b = &d.blocks[idx];
    if is_side_effect_block(b) {
        return true;
    }
    if is_subsystem(b) {
        let inner = d.inner_path(idx);
        let below = format!("{inner}/");
        return d.blocks.iter().any(|child| {
            (child.parent == inner || path_below(&child.parent, &below))
                && !matches!(child.block_type.as_str(), "Inport" | "Outport")
                && is_side_effect_block(child)
        });
    }
    false
}

/// Prunes pure upstream blocks that exclusively fed inactive Variant Source
/// input ports (leaving no remaining outgoing lines).
fn prune_upstream_inactive(d: &mut Diagram, candidate_handles: Vec<f64>) {
    let mut queue: VecDeque<f64> = candidate_handles.into_iter().collect();
    while let Some(h) = queue.pop_front() {
        let Some(b) = d.block_by_handle(h) else {
            continue;
        };
        if has_side_effects(d, b) {
            continue;
        }
        let has_outgoing = d
            .lines
            .iter()
            .any(|l| l.src.block == b && !l.dsts.is_empty());
        if has_outgoing {
            continue;
        }
        let upstream: Vec<f64> = d
            .lines
            .iter()
            .filter(|l| {
                l.dsts
                    .iter()
                    .any(|p| p.block == b && p.kind == PortKind::Inport)
            })
            .map(|l| d.blocks[l.src.block].handle)
            .collect();
        queue.extend(upstream);
        d.delete_block(b);
    }
}

/// Prunes blocks downstream of inactive Variant Sink output ports whose inputs
/// are now completely unconnected (except subsystem interface Outports, which
/// are grounded to preserve the enclosing subsystem's port count).
fn prune_downstream_inactive(d: &mut Diagram, candidate_handles: Vec<f64>) {
    let mut queue: VecDeque<f64> = candidate_handles.into_iter().collect();
    while let Some(h) = queue.pop_front() {
        let Some(b) = d.block_by_handle(h) else {
            continue;
        };
        if d.blocks[b].ports.inport.is_empty() {
            continue;
        }
        let has_any_input = d.lines.iter().any(|l| {
            l.dsts
                .iter()
                .any(|p| p.block == b && p.kind == PortKind::Inport)
        });
        if has_any_input {
            continue;
        }
        if d.blocks[b].block_type == "Outport" && !d.blocks[b].parent.is_empty() {
            let scope = d.blocks[b].parent.clone();
            let g = insert_synthetic_ground(d, &scope);
            d.lines.push(Line {
                src: PortRef {
                    block: g,
                    port: 1,
                    kind: PortKind::Outport,
                },
                dsts: vec![PortRef {
                    block: b,
                    port: 1,
                    kind: PortKind::Inport,
                }],
                handle: f64::NAN,
            });
            continue;
        }
        let downstream: Vec<f64> = d
            .lines
            .iter()
            .filter(|l| l.src.block == b)
            .flat_map(|l| l.dsts.iter().map(|p| d.blocks[p.block].handle))
            .collect();
        queue.extend(downstream);
        d.delete_block(b);
    }
}

/// Resolves one Variant Subsystem at `vs_idx`.
fn resolve_variant_subsystem(d: &mut Diagram, vs_idx: usize, eval: &mut ScopedEval) -> R<()> {
    let path = d.block_path(vs_idx);
    let scope = d.inner_path(vs_idx);
    let mask_vars = ancestor_mask_vars(d, &scope, eval)?;
    let ws_scope = d.workspace_scope_for(&scope).to_string();
    let mut scoped_eval = |text: &str| {
        let subst = substitute(text, &mask_vars);
        eval(&ws_scope, &subst)
    };
    let mode_text = d.blocks[vs_idx]
        .param("VariantControlMode")
        .unwrap_or("expression")
        .to_string();
    let label_target = d.blocks[vs_idx]
        .param("LabelModeActiveChoice")
        .unwrap_or("")
        .to_string();
    let allow_zero_text = d.blocks[vs_idx]
        .param("AllowZeroActiveVariantControls")
        .unwrap_or("off")
        .to_string();

    let mut inports: Vec<usize> = Vec::new();
    let mut outports: Vec<usize> = Vec::new();
    let mut choices: Vec<usize> = Vec::new();
    for (i, b) in d.blocks.iter().enumerate() {
        if b.parent != scope {
            continue;
        }
        match b.block_type.as_str() {
            "Inport" => inports.push(i),
            "Outport" => outports.push(i),
            _ => choices.push(i),
        }
    }
    inports.sort_by_key(|&i| (port_order(&d.blocks[i]), i));
    outports.sort_by_key(|&i| (port_order(&d.blocks[i]), i));

    let choice_specs: Vec<(String, String)> = choices
        .iter()
        .map(|&c| {
            let ctrl = d.blocks[c]
                .attr_index("VariantControl")
                .map(|k| d.blocks[c].attrs[k].1.clone())
                .unwrap_or_default();
            (ctrl, d.blocks[c].name.clone())
        })
        .collect();

    let active_pos = select_active_choice(
        &path,
        &mode_text,
        &label_target,
        &allow_zero_text,
        &choice_specs,
        true,
        &mut scoped_eval,
    )?;

    let vs_handle = d.blocks[vs_idx].handle;
    let inport_handles: Vec<f64> = inports.iter().map(|&i| d.blocks[i].handle).collect();
    let outport_handles: Vec<f64> = outports.iter().map(|&i| d.blocks[i].handle).collect();

    match active_pos {
        Some(pos) => {
            let active_idx = choices[pos];
            let c_in = d.blocks[active_idx].ports.inport.len();
            let c_out = d.blocks[active_idx].ports.outport.len();
            if c_in != inports.len() || c_out != outports.len() {
                return Err(format!(
                    "Error in '{path}': active variant choice '{}' has {c_in} input(s) and {c_out} output(s), expected {} input(s) and {} output(s).",
                    d.block_path(active_idx),
                    inports.len(),
                    outports.len()
                ));
            }
            let active_handle = d.blocks[active_idx].handle;
            let inactive_handles: Vec<f64> = choices
                .iter()
                .enumerate()
                .filter(|&(k, _)| k != pos)
                .map(|(_, &i)| d.blocks[i].handle)
                .collect();

            for h in inactive_handles {
                if let Some(i) = d.block_by_handle(h) {
                    d.delete_block(i);
                }
            }
            // Clear any pre-existing internal lines directly inside the Variant
            // Subsystem (such as the default In1 -> Out1 template line) so we
            // rewire strictly by port order 1..n.
            d.lines.retain(|l| d.blocks[l.src.block].parent != scope);

            let active_idx = d.block_by_handle(active_handle).ok_or_else(|| {
                format!("Error in '{path}': active variant choice disappeared during resolution.")
            })?;
            for (k, h) in inport_handles.iter().enumerate() {
                if let Some(in_idx) = d.block_by_handle(*h) {
                    d.lines.push(Line {
                        src: PortRef {
                            block: in_idx,
                            port: 1,
                            kind: PortKind::Outport,
                        },
                        dsts: vec![PortRef {
                            block: active_idx,
                            port: k + 1,
                            kind: PortKind::Inport,
                        }],
                        handle: f64::NAN,
                    });
                }
            }
            for (k, h) in outport_handles.iter().enumerate() {
                if let Some(out_idx) = d.block_by_handle(*h) {
                    d.lines.push(Line {
                        src: PortRef {
                            block: active_idx,
                            port: k + 1,
                            kind: PortKind::Outport,
                        },
                        dsts: vec![PortRef {
                            block: out_idx,
                            port: 1,
                            kind: PortKind::Inport,
                        }],
                        handle: f64::NAN,
                    });
                }
            }
        }
        None => {
            let all_choice_handles: Vec<f64> =
                choices.iter().map(|&i| d.blocks[i].handle).collect();
            for h in all_choice_handles {
                if let Some(i) = d.block_by_handle(h) {
                    d.delete_block(i);
                }
            }
            d.lines.retain(|l| d.blocks[l.src.block].parent != scope);
            for h in outport_handles {
                if let Some(out_idx) = d.block_by_handle(h) {
                    let g = insert_synthetic_ground(d, &scope);
                    d.lines.push(Line {
                        src: PortRef {
                            block: g,
                            port: 1,
                            kind: PortKind::Outport,
                        },
                        dsts: vec![PortRef {
                            block: out_idx,
                            port: 1,
                            kind: PortKind::Inport,
                        }],
                        handle: f64::NAN,
                    });
                }
            }
        }
    }

    if let Some(vs_idx) = d.block_by_handle(vs_handle)
        && let Some(k) = d.blocks[vs_idx].param_index("Variant")
    {
        d.blocks[vs_idx].params[k].1 = "off".to_string();
    }
    Ok(())
}

/// Resolves one Variant Source block at `vs_idx`.
fn resolve_variant_source(d: &mut Diagram, vs_idx: usize, eval: &mut ScopedEval) -> R<()> {
    let path = d.block_path(vs_idx);
    let parent_scope = d.blocks[vs_idx].parent.clone();
    let mask_vars = ancestor_mask_vars(d, &parent_scope, eval)?;
    let ws_scope = d.workspace_scope_for(&parent_scope).to_string();
    let mut scoped_eval = |text: &str| {
        let subst = substitute(text, &mask_vars);
        eval(&ws_scope, &subst)
    };
    let controls_text = d.blocks[vs_idx]
        .param("VariantControls")
        .unwrap_or("")
        .to_string();
    let controls =
        parse_variant_controls(&controls_text).map_err(|e| format!("Error in '{path}': {e}"))?;
    let n_in = d.blocks[vs_idx].ports.inport.len();
    let n_out = d.blocks[vs_idx].ports.outport.len();
    if controls.len() != n_in || n_out != 1 {
        return Err(format!(
            "Error in '{path}': VariantControls has {} entries, but block has {n_in} input(s) and {n_out} output(s).",
            controls.len()
        ));
    }
    let mode_text = d.blocks[vs_idx]
        .param("VariantControlMode")
        .unwrap_or("expression")
        .to_string();
    let label_target = d.blocks[vs_idx]
        .param("LabelModeActiveChoice")
        .unwrap_or("")
        .to_string();
    let allow_zero_text = d.blocks[vs_idx]
        .param("AllowZeroActiveVariantControls")
        .unwrap_or("off")
        .to_string();
    let choice_specs: Vec<(String, String)> = controls
        .iter()
        .enumerate()
        .map(|(i, c)| (c.clone(), format!("input port {}", i + 1)))
        .collect();

    let active_pos = select_active_choice(
        &path,
        &mode_text,
        &label_target,
        &allow_zero_text,
        &choice_specs,
        false,
        &mut scoped_eval,
    )?;

    match active_pos {
        Some(pos) => {
            let active_port = pos + 1;
            let active_src = d
                .line_into(PortRef {
                    block: vs_idx,
                    port: active_port,
                    kind: PortKind::Inport,
                })
                .map(|l| d.lines[l].src);
            if active_src.is_some_and(|s| s.block == vs_idx) {
                return Err(format!(
                    "Error in '{path}': active input port {active_port} is driven by its own output."
                ));
            }
            let out_port = PortRef {
                block: vs_idx,
                port: 1,
                kind: PortKind::Outport,
            };
            let vs_sig = d.signal(out_port);
            let out_dsts: Vec<PortRef> = d
                .line_from(out_port)
                .map(|l| d.lines[l].dsts.clone())
                .unwrap_or_default();

            let inactive_upstream: Vec<f64> = (1..=n_in)
                .filter(|&p| p != active_port)
                .filter_map(|p| {
                    d.line_into(PortRef {
                        block: vs_idx,
                        port: p,
                        kind: PortKind::Inport,
                    })
                    .map(|l| d.blocks[d.lines[l].src.block].handle)
                })
                .collect();

            if let Some(src) = active_src {
                merge_signal_props(d, src, &vs_sig);
                if let Some(l) = d.line_from(out_port) {
                    d.lines.remove(l);
                }
                append_dsts_to_source(d, src, &out_dsts);
            }
            d.delete_block(vs_idx);
            prune_upstream_inactive(d, inactive_upstream);
        }
        None => {
            let all_upstream: Vec<f64> = (1..=n_in)
                .filter_map(|p| {
                    d.line_into(PortRef {
                        block: vs_idx,
                        port: p,
                        kind: PortKind::Inport,
                    })
                    .map(|l| d.blocks[d.lines[l].src.block].handle)
                })
                .collect();
            // Drop all incoming branches to the Variant Source and turn it
            // in-place into a Ground block so its output port handle, signal
            // logging, and downstream lines remain cleanly connected to 0.
            d.lines.retain_mut(|line| {
                line.dsts
                    .retain(|dst| !(dst.block == vs_idx && dst.kind == PortKind::Inport));
                !line.dsts.is_empty()
            });
            let rec = &mut d.blocks[vs_idx];
            rec.block_type = "Ground".to_string();
            rec.mask_type.clear();
            rec.params.clear();
            rec.ports.inport.clear();
            rec.handle = 0.0;
            prune_upstream_inactive(d, all_upstream);
        }
    }
    Ok(())
}

/// Resolves one Variant Sink block at `vs_idx`.
fn resolve_variant_sink(d: &mut Diagram, vs_idx: usize, eval: &mut ScopedEval) -> R<()> {
    let path = d.block_path(vs_idx);
    let parent_scope = d.blocks[vs_idx].parent.clone();
    let mask_vars = ancestor_mask_vars(d, &parent_scope, eval)?;
    let ws_scope = d.workspace_scope_for(&parent_scope).to_string();
    let mut scoped_eval = |text: &str| {
        let subst = substitute(text, &mask_vars);
        eval(&ws_scope, &subst)
    };
    let controls_text = d.blocks[vs_idx]
        .param("VariantControls")
        .unwrap_or("")
        .to_string();
    let controls =
        parse_variant_controls(&controls_text).map_err(|e| format!("Error in '{path}': {e}"))?;
    let n_in = d.blocks[vs_idx].ports.inport.len();
    let n_out = d.blocks[vs_idx].ports.outport.len();
    if controls.len() != n_out || n_in != 1 {
        return Err(format!(
            "Error in '{path}': VariantControls has {} entries, but block has {n_in} input(s) and {n_out} output(s).",
            controls.len()
        ));
    }
    let mode_text = d.blocks[vs_idx]
        .param("VariantControlMode")
        .unwrap_or("expression")
        .to_string();
    let label_target = d.blocks[vs_idx]
        .param("LabelModeActiveChoice")
        .unwrap_or("")
        .to_string();
    let allow_zero_text = d.blocks[vs_idx]
        .param("AllowZeroActiveVariantControls")
        .unwrap_or("off")
        .to_string();
    let choice_specs: Vec<(String, String)> = controls
        .iter()
        .enumerate()
        .map(|(i, c)| (c.clone(), format!("output port {}", i + 1)))
        .collect();

    let active_pos = select_active_choice(
        &path,
        &mode_text,
        &label_target,
        &allow_zero_text,
        &choice_specs,
        false,
        &mut scoped_eval,
    )?;

    let in_src = d
        .line_into(PortRef {
            block: vs_idx,
            port: 1,
            kind: PortKind::Inport,
        })
        .map(|l| d.lines[l].src);
    if in_src.is_some_and(|s| s.block == vs_idx) {
        return Err(format!(
            "Error in '{path}': input port 1 is driven by its own output."
        ));
    }

    match active_pos {
        Some(pos) => {
            let active_port = pos + 1;
            let active_out = PortRef {
                block: vs_idx,
                port: active_port,
                kind: PortKind::Outport,
            };
            let vs_sig = d.signal(active_out);
            let active_dsts: Vec<PortRef> = d
                .line_from(active_out)
                .map(|l| d.lines[l].dsts.clone())
                .unwrap_or_default();

            let inactive_downstream: Vec<f64> = (1..=n_out)
                .filter(|&p| p != active_port)
                .filter_map(|p| {
                    d.line_from(PortRef {
                        block: vs_idx,
                        port: p,
                        kind: PortKind::Outport,
                    })
                })
                .flat_map(|l| d.lines[l].dsts.iter().map(|dst| d.blocks[dst.block].handle))
                .collect();

            if let Some(src) = in_src {
                merge_signal_props(d, src, &vs_sig);
                if let Some(l) = d.line_from(active_out) {
                    d.lines.remove(l);
                }
                append_dsts_to_source(d, src, &active_dsts);
            }
            d.delete_block(vs_idx);
            prune_downstream_inactive(d, inactive_downstream);
        }
        None => {
            let all_downstream: Vec<f64> = (1..=n_out)
                .filter_map(|p| {
                    d.line_from(PortRef {
                        block: vs_idx,
                        port: p,
                        kind: PortKind::Outport,
                    })
                })
                .flat_map(|l| d.lines[l].dsts.iter().map(|dst| d.blocks[dst.block].handle))
                .collect();
            d.delete_block(vs_idx);
            prune_downstream_inactive(d, all_downstream);
        }
    }
    Ok(())
}

fn scope_depth(parent: &str) -> usize {
    if parent.is_empty() {
        0
    } else {
        1 + parent.replace("//", "").matches('/').count()
    }
}

/// Resolves all `Variant Subsystem`, `Variant Source`, and `Variant Sink`
/// blocks in `d` at compile time. Returns `Cow::Borrowed(d)` unchanged if the
/// diagram contains no variant blocks.
pub fn resolve_variants<'d>(d: &'d Diagram, eval: &mut Eval) -> R<Cow<'d, Diagram>> {
    resolve_variants_scoped(d, &mut |_scope, text| eval(text))
}

/// [`resolve_variants`] with per-subsystem workspace and enclosing mask scope
/// evaluation.
pub fn resolve_variants_scoped<'d>(d: &'d Diagram, eval: &mut ScopedEval) -> R<Cow<'d, Diagram>> {
    let has_active_variant = d.blocks.iter().any(|b| {
        matches!(variant_flag(b), VariantFlag::On) || is_variant_source(b) || is_variant_sink(b)
    });
    if !has_active_variant {
        validate_variant_flags(d)?;
        return Ok(Cow::Borrowed(d));
    }

    let mut out = d.clone();
    let max_passes = out.blocks.len().saturating_add(1);
    for _ in 0..max_passes {
        // 1. Resolve Variant Subsystems outermost-first so inactive choices
        //    (and any nested Variant blocks or invalid Variant flags inside
        //    them) are pruned before they are validated or evaluated.
        let mut next_sub: Option<(usize, usize)> = None;
        for (i, b) in out.blocks.iter().enumerate() {
            if matches!(variant_flag(b), VariantFlag::On) {
                let depth = scope_depth(&b.parent);
                if next_sub.is_none_or(|(best_d, _)| depth < best_d) {
                    next_sub = Some((depth, i));
                }
            }
        }
        if let Some((_, idx)) = next_sub {
            resolve_variant_subsystem(&mut out, idx, eval)?;
            continue;
        }

        // 2. Resolve Variant Sources (downstream-first when chained so an
        //    upstream Variant Source feeding only an inactive port is pruned).
        let sources: Vec<usize> = (0..out.blocks.len())
            .filter(|&i| is_variant_source(&out.blocks[i]))
            .collect();
        if !sources.is_empty() {
            let pick = sources
                .iter()
                .copied()
                .find(|&s| {
                    !out.lines.iter().any(|l| {
                        l.src.block == s
                            && l.dsts
                                .iter()
                                .any(|dst| is_variant_source(&out.blocks[dst.block]))
                    })
                })
                .unwrap_or(sources[0]);
            resolve_variant_source(&mut out, pick, eval)?;
            continue;
        }

        // 3. Resolve Variant Sinks (upstream-first when chained so a downstream
        //    Variant Sink fed only by an inactive output is pruned).
        let sinks: Vec<usize> = (0..out.blocks.len())
            .filter(|&i| is_variant_sink(&out.blocks[i]))
            .collect();
        if !sinks.is_empty() {
            let pick = sinks
                .iter()
                .copied()
                .find(|&s| {
                    !out.lines.iter().any(|l| {
                        is_variant_sink(&out.blocks[l.src.block])
                            && l.dsts.iter().any(|dst| dst.block == s)
                    })
                })
                .unwrap_or(sinks[0]);
            resolve_variant_sink(&mut out, pick, eval)?;
            continue;
        }

        validate_variant_flags(&out)?;
        return Ok(Cow::Owned(out));
    }

    Err(format!(
        "Variant resolution in '{}' did not converge.",
        d.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_variant_controls_handles_quotes_and_separators() {
        assert_eq!(
            parse_variant_controls("{'V == 1', 'V == 2'}").unwrap(),
            vec!["V == 1", "V == 2"]
        );
        assert_eq!(
            parse_variant_controls("{ 'A == 1'; 'B == 2' 'C == 3' }").unwrap(),
            vec!["A == 1", "B == 2", "C == 3"]
        );
        assert_eq!(
            parse_variant_controls("{'strcmp(M,''fast'')', '(default)'}").unwrap(),
            vec!["strcmp(M,'fast')", "(default)"]
        );
        let formatted = format_variant_controls(&["a'b".into(), "c".into()]);
        assert_eq!(formatted, "{'a''b', 'c'}");
        assert_eq!(
            parse_variant_controls(&formatted).unwrap(),
            vec!["a'b", "c"]
        );
    }

    #[test]
    fn parse_variant_controls_rejects_malformed_and_overlong() {
        assert!(parse_variant_controls("").is_err());
        assert!(parse_variant_controls("{}").is_err());
        assert!(parse_variant_controls("V == 1").is_err());
        assert!(parse_variant_controls("{V == 1}").is_err());
        assert!(parse_variant_controls("{'V == 1'").is_err());
        assert!(parse_variant_controls("{'V == 1',}").is_err());
        assert!(parse_variant_controls("{'', 'V == 2'}").is_err());
        let too_many =
            format_variant_controls(&(0..65).map(|i| format!("V == {i}")).collect::<Vec<_>>());
        assert!(parse_variant_controls(&too_many).is_err());
    }
}
