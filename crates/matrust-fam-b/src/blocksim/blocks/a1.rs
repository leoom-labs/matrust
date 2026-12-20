//! Stage 2 piece a1: the diagram side of the model API functions gcbh and
//! replace_block, and of the Simulink.Parameter / Simulink.Signal data
//! objects (https://www.mathworks.com/help/simulink/slref/gcbh.html,
//! https://www.mathworks.com/help/simulink/slref/replace_block.html,
//! https://www.mathworks.com/help/simulink/slref/simulink.parameter.html,
//! https://www.mathworks.com/help/simulink/slref/simulink.signal.html).
//! The objects themselves are engine values (`engine::blocksim_a1`); this
//! file has no simulation block.
use super::super::compile::Compiled;
use super::super::diagram::{BlockRec, Diagram, PortKind, PortRef};
use super::super::library::{self, LibBlock};
use super::super::signal::Dims;
use crate::{Array, StructArray};
use std::sync::Arc;

/// The field that marks a Simulink.Parameter stored in a model workspace:
/// the workspace holds plain arrays (saved in the .mrsim file), so the
/// object is kept as a struct with this field (its Value) and the other
/// stored properties; getVariable gives the object back.
pub const PARAMETER_FIELD: &str = "MatRustSimulinkParameter";
/// The properties stored next to [`PARAMETER_FIELD`], in this order.
pub const STORED: [&str; 5] = ["DataType", "Min", "Max", "Unit", "Description"];

/// The fields of a stored Simulink.Parameter: (Value, stored properties).
pub fn stored_parameter(a: &Array) -> Option<(&Array, Vec<&Array>)> {
    let Array::Struct(s) = a else {
        return None;
    };
    if s.len() != 1 || s.field_names().first().map(String::as_str) != Some(PARAMETER_FIELD) {
        return None;
    }
    let value = s.get(0, 0).ok()?;
    let rest = STORED
        .iter()
        .map(|n| {
            s.field_index(n)
                .and_then(|f| s.get(f, 0).ok())
                .map(|a| &**a)
        })
        .collect::<Option<Vec<_>>>()?;
    Some((value, rest))
}

/// A stored Simulink.Parameter: the struct [`stored_parameter`] reads.
pub fn store_parameter(
    value: Array,
    rest: Vec<Array>,
    cancel: &std::sync::atomic::AtomicBool,
) -> crate::Result<Array> {
    let mut names = vec![PARAMETER_FIELD.to_string()];
    names.extend(STORED.iter().map(|n| n.to_string()));
    let slots = std::iter::once(value)
        .chain(rest)
        .map(Arc::new)
        .collect::<Vec<_>>();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, cancel,
    )?))
}

/// Real values of a numeric or logical array (None for other classes).
fn reals(a: &Array) -> Option<Vec<f64>> {
    match a {
        Array::Numeric(m) => Some(m.data().to_vec()),
        Array::Logical(l) => Some(l.data().iter().map(|&b| f64::from(b)).collect()),
        Array::Typed(t) => t.to_f64_vec().ok(),
        _ => None,
    }
}

/// The Min / Max check of a Simulink.Parameter used by a run: every element
/// of Value lies in [Min, Max] (an empty bound is no bound).
pub fn check_range(name: &str, value: &Array, min: &Array, max: &Array) -> Result<(), String> {
    let bound = |b: &Array| reals(b).and_then(|v| v.first().copied());
    let Some(values) = reals(value) else {
        return Ok(());
    };
    for (bound, below) in [(bound(min), true), (bound(max), false)] {
        let Some(limit) = bound else {
            continue;
        };
        if let Some(x) = values
            .iter()
            .find(|&&x| if below { x < limit } else { x > limit })
        {
            return Err(format!(
                "The value {x} of the Simulink.Parameter '{name}' is {} its {} {limit}.",
                if below { "below" } else { "above" },
                if below { "Min" } else { "Max" }
            ));
        }
    }
    Ok(())
}

// ------------------------------------------------------------ replace_block

/// True when block `rec` is of the kind `current` names: its BlockType, its
/// MaskType, or a library path of its library row.
pub fn is_kind(rec: &BlockRec, current: &str) -> bool {
    if current.contains('/') {
        return library::lookup(current)
            .is_ok_and(|row| row.block_type == rec.block_type && row.mask_type == rec.mask_type);
    }
    rec.block_type == current || (!rec.mask_type.is_empty() && rec.mask_type == current)
}

/// The value of property `key` of block `rec` as find_system compares it.
pub fn block_text<'a>(rec: &'a BlockRec, key: &str) -> Option<&'a str> {
    if key.eq_ignore_ascii_case("Name") {
        return Some(&rec.name);
    }
    if key.eq_ignore_ascii_case("BlockType") {
        return Some(&rec.block_type);
    }
    if key.eq_ignore_ascii_case("MaskType") {
        return Some(&rec.mask_type);
    }
    rec.param(key)
        .or_else(|| rec.attr_index(key).map(|k| rec.attrs[k].1.as_str()))
}

/// Why block `rec` cannot be replaced or put in place yet; None when it can.
fn unsupported(rec: &BlockRec) -> Option<&'static str> {
    if super::p1::is_subsystem(rec) {
        return Some("subsystems");
    }
    matches!(
        rec.block_type.as_str(),
        "Inport" | "Outport" | "EnablePort" | "TriggerPort" | "ActionPort"
    )
    .then_some("port blocks")
}

/// replace_block on one block: block `i` of `d` becomes a fresh copy of the
/// library block `row` (its dialog defaults). The name, the parent, the
/// position, the handle, the signal properties and the lines on the ports
/// the new block also has stay; lines on ports it lacks are deleted.
pub fn replace(
    d: &mut Diagram,
    i: usize,
    row: &LibBlock,
    handles: &mut super::super::diagram::Handles,
) -> Result<(), String> {
    let fresh = BlockRec::from_library(row, &d.blocks[i].name);
    for (rec, what) in [(&d.blocks[i], "replace"), (&fresh, "insert")] {
        if let Some(kind) = unsupported(rec) {
            return Err(format!(
                "replace_block: {kind} cannot {what} a block yet ('{}').",
                d.block_path(i)
            ));
        }
    }
    let counts = fresh.counts()?;
    d.replace_block_with(i, fresh, counts, handles);
    Ok(())
}

// ----------------------------------------------------------- Simulink.Signal

/// A Simulink.Signal in the base workspace a run checks: its name and its
/// Dimensions (-1: inherited).
pub struct SignalObject {
    pub name: String,
    pub dims: Vec<f64>,
}

fn dims_match(declared: &[f64], have: Dims) -> bool {
    let n = have.len() as f64;
    match (declared, have) {
        ([d], Dims::Vector(_)) => *d == n,
        ([d], Dims::Matrix(r, c)) => *d == n && (r == 1 || c == 1),
        ([r, c], Dims::Matrix(hr, hc)) => *r == hr as f64 && *c == hc as f64,
        ([r, c], Dims::Vector(_)) => (*r == 1. && *c == n) || (*r == n && *c == 1.),
        _ => false,
    }
}

/// Every named signal of the compiled diagram `d` that resolves to one of
/// `objects` has the object's Dimensions (when they are not -1).
pub fn check_signals(
    d: &Diagram,
    model: &Compiled,
    objects: &[SignalObject],
) -> Result<(), String> {
    if objects.is_empty() {
        return Ok(());
    }
    for (i, rec) in d.blocks.iter().enumerate() {
        for k in 1..=rec.ports.outport.len() {
            let props = d.signal(PortRef {
                block: i,
                port: k,
                kind: PortKind::Outport,
            });
            let Some(object) = objects.iter().find(|o| o.name == props.name) else {
                continue;
            };
            if object.dims.iter().any(|&x| x == -1.) {
                continue;
            }
            let Some(&have) = model.nodes.get(i).and_then(|n| n.out_dims.get(k - 1)) else {
                continue;
            };
            if !dims_match(&object.dims, have) {
                let text = |v: &[f64]| {
                    v.iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let shown = match have {
                    Dims::Vector(n) => n.to_string(),
                    Dims::Matrix(r, c) => format!("{r} {c}"),
                };
                return Err(format!(
                    "The signal '{}' from output {k} of '{}' has dimensions [{shown}], but the Simulink.Signal object '{}' it resolves to has Dimensions [{}].",
                    props.name,
                    d.block_path(i),
                    object.name,
                    text(&object.dims)
                ));
            }
        }
    }
    Ok(())
}
