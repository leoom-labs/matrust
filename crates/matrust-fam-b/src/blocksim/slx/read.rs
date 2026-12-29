//! `.slx` (OPC ZIP + Simulink XML) reader for [`crate::blocksim::Diagram`].
//!
//! Imports ISO/IEC 29500-2 OPC packages following `docs/ref/blocksim-s4-slx-format.md`:
//! - Optional `[Content_Types].xml` (validated when present; omitted in legacy authored fixtures)
//! - `_rels/.rels` -> `blockDiagram`, `configSetInfo`, and optional `modelWorkspace`
//! - `simulink/configSetInfo.xml` -> active `ConfigSet` (flat or nested `<Object>`/`<Array>`)
//! - `simulink/blockdiagram.xml` -> model callbacks, `BlockDefaults`, `BlockParameterDefaults`,
//!   and inline or external `<System Ref="..."/>`
//! - Optional `simulink/modelworkspace.xml` (`blocksim::workspace::decode` + `validate`)
use super::common::{
    self, DecodedBudget, LayeredProps, MAX_DECODED_MODEL_BYTES, OwnedTierMap, SystemPortNumbers,
    TierMap,
};
use super::opc::{
    self, CONTENT_TYPES_NS, Element, MAX_PART_BYTES, MAX_XML_DEPTH, Package, REL_BLOCK_DIAGRAM,
    REL_CONFIG_SET_INFO, REL_MODEL_WORKSPACE, RELS_NS,
};
use crate::blocksim::stateflow::{model::ChartModel, slx as sf};
use crate::blocksim::{
    blocks::p1,
    diagram::{BlockRec, Diagram, Handles, MAX_LINES, PortKind, PortRef, Result},
    library::{self, PortCounts},
    registry::valid_model_name,
    workspace,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::AtomicBool,
};

/// Maximum allowed subsystem nesting depth (root system = depth 0).
const MAX_SUBSYSTEM_DEPTH: usize = 32;

struct ReadCtx<'a, 'bd> {
    charts: BTreeMap<String, Box<ChartModel>>,
    pkg: Package<'a>,
    bd_rels: BTreeMap<String, String>,
    block_defaults: TierMap<'bd>,
    param_defaults: BTreeMap<&'bd str, TierMap<'bd>>,
    visited_refs: BTreeSet<String>,
    global_sids: BTreeSet<String>,
    budget: DecodedBudget,
    cancel: &'a AtomicBool,
    foreign: common::ForeignBlocks,
}

fn strip_leading_slash(path: &str) -> &str {
    path.strip_prefix('/').unwrap_or(path)
}

fn validate_content_types(pkg: &mut Package<'_>, cancel: &AtomicBool) -> Result<()> {
    let bytes = pkg.part("[Content_Types].xml")?;
    let root = opc::parse_xml(&bytes, cancel)?;
    if root.name != "Types" {
        return Err(format!(
            "SLX [Content_Types].xml: expected root <Types>, found <{}>",
            root.name
        ));
    }
    if let Some(ns) = root.attr("xmlns")
        && ns != CONTENT_TYPES_NS
    {
        return Err(format!("SLX [Content_Types].xml: unexpected xmlns '{ns}'"));
    }
    let mut defaults = BTreeSet::new();
    let mut overrides = BTreeSet::new();
    for child in &root.children {
        match child.name.as_str() {
            "Default" => {
                let ext = child.required_attr("Extension")?.trim();
                let ctype = child.required_attr("ContentType")?.trim();
                if ext.is_empty() || ctype.is_empty() {
                    return Err(
                        "SLX [Content_Types].xml: <Default> requires non-empty Extension and ContentType"
                            .into(),
                    );
                }
                defaults.insert(ext.to_ascii_lowercase());
            }
            "Override" => {
                let part = child.required_attr("PartName")?;
                let ctype = child.required_attr("ContentType")?.trim();
                if !part.starts_with('/') || ctype.is_empty() {
                    return Err(format!(
                        "SLX [Content_Types].xml: invalid <Override PartName='{part}'>"
                    ));
                }
                let rel = &part[1..];
                opc::part_name(rel)?;
                if !pkg.has_part(rel) {
                    return Err(format!(
                        "SLX [Content_Types].xml: <Override PartName='{part}'> does not exist in archive"
                    ));
                }
                if !overrides.insert(rel.to_ascii_lowercase()) {
                    return Err(format!(
                        "SLX [Content_Types].xml: duplicate <Override PartName='{part}'>"
                    ));
                }
            }
            other => {
                return Err(format!(
                    "SLX [Content_Types].xml: unexpected element <{other}>"
                ));
            }
        }
    }
    for name in pkg.part_names() {
        if name.eq_ignore_ascii_case("[Content_Types].xml") {
            continue;
        }
        if overrides.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        let base = name.rsplit('/').next().unwrap_or(name);
        let ext = base
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext.is_empty() || !defaults.contains(&ext) {
            return Err(format!(
                "SLX [Content_Types].xml: part '{name}' is not covered by any <Default> extension or <Override> part name"
            ));
        }
    }
    Ok(())
}

struct RelEntry {
    id: String,
    rel_type: String,
    target: String,
}

fn parse_rels(
    bytes: &[u8],
    pkg: &Package<'_>,
    base_dir: &str,
    part_label: &str,
    cancel: &AtomicBool,
) -> Result<Vec<RelEntry>> {
    let root = opc::parse_xml(bytes, cancel)?;
    if root.name != "Relationships" {
        return Err(format!(
            "SLX {part_label}: expected root <Relationships>, found <{}>",
            root.name
        ));
    }
    if let Some(ns) = root.attr("xmlns")
        && ns != RELS_NS
    {
        return Err(format!("SLX {part_label}: unexpected xmlns '{ns}'"));
    }
    let mut seen_ids = BTreeSet::new();
    let mut entries = Vec::new();
    for child in &root.children {
        if child.name != "Relationship" {
            return Err(format!(
                "SLX {part_label}: unexpected element <{}>",
                child.name
            ));
        }
        let id = child.required_attr("Id")?.trim();
        let rel_type = child.required_attr("Type")?.trim();
        let raw_target = child.required_attr("Target")?;
        if id.is_empty() || rel_type.is_empty() {
            return Err(format!(
                "SLX {part_label}: <Relationship> requires non-empty Id and Type"
            ));
        }
        if !seen_ids.insert(id.to_owned()) {
            return Err(format!(
                "SLX {part_label}: duplicate Relationship Id '{id}'"
            ));
        }
        if let Some(mode) = child.attr("TargetMode")
            && mode != "Internal"
        {
            return Err(format!(
                "SLX {part_label}: Relationship '{id}' has unsupported TargetMode '{mode}'"
            ));
        }
        let target = if let Some(stripped) = raw_target.strip_prefix('/') {
            stripped.to_owned()
        } else if !base_dir.is_empty() && !raw_target.starts_with(&format!("{base_dir}/")) {
            format!("{base_dir}/{raw_target}")
        } else {
            raw_target.to_owned()
        };
        opc::part_name(&target)?;
        if !pkg.has_part(&target) {
            return Err(format!(
                "SLX {part_label}: Relationship '{id}' target '{raw_target}' does not exist in archive"
            ));
        }
        entries.push(RelEntry {
            id: id.to_owned(),
            rel_type: rel_type.to_owned(),
            target,
        });
    }
    Ok(entries)
}

fn rels_path_for(part: &str) -> (String, String) {
    match part.rsplit_once('/') {
        Some((dir, file)) => (dir.to_owned(), format!("{dir}/_rels/{file}.rels")),
        None => (String::new(), format!("_rels/{part}.rels")),
    }
}

fn read_active_config_part(
    pkg: &mut Package<'_>,
    csi_part: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    let bytes = pkg.part(csi_part)?;
    let root = opc::parse_xml(&bytes, cancel)?;
    if root.name != "ConfigSetInfo" {
        return Err(format!(
            "SLX {csi_part}: expected root <ConfigSetInfo>, found <{}>",
            root.name
        ));
    }
    let mut active = None;
    for child in root.children_named("ConfigSet") {
        let is_active = child
            .attr("Active")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        if !is_active {
            continue;
        }
        let part_attr = child.required_attr("PartName")?;
        let norm = strip_leading_slash(part_attr);
        opc::part_name(norm)?;
        if !pkg.has_part(norm) {
            return Err(format!(
                "SLX {csi_part}: active ConfigSet part '{part_attr}' does not exist in archive"
            ));
        }
        if active.replace(norm.to_owned()).is_some() {
            return Err(format!(
                "SLX {csi_part}: multiple active <ConfigSet> entries"
            ));
        }
    }
    active.ok_or_else(|| format!("SLX {csi_part}: missing active <ConfigSet>"))
}

fn collect_config_recursive(
    el: &Element,
    d: &mut Diagram,
    seen: &mut BTreeMap<String, String>,
    solver_name: &mut Option<String>,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<()> {
    opc::check_cancel(cancel)?;
    if depth > MAX_XML_DEPTH {
        return Err("SLX ConfigSet: XML depth limit exceeded".into());
    }
    if el.name == "P"
        && let Some(key) = el.attr("Name")
    {
        let key_is_solver_name = key.eq_ignore_ascii_case("SolverName");
        let canonical = d.config_key(key).map(str::to_owned);
        if key_is_solver_name || canonical.is_some() {
            if !el.children.is_empty() {
                return Err(format!(
                    "SLX ConfigSet: structured parameter '{key}' is unsupported"
                ));
            }
            let val = el.text.trim();
            if key_is_solver_name {
                if let Some(prev) = solver_name.as_deref()
                    && prev != val
                {
                    return Err(format!(
                        "SLX ConfigSet: conflicting values for 'SolverName' ('{prev}' vs '{val}')"
                    ));
                }
                *solver_name = Some(val.to_owned());
            } else if let Some(canon) = canonical {
                if let Some(prev) = seen.get(&canon)
                    && prev != val
                {
                    return Err(format!(
                        "SLX ConfigSet: conflicting values for '{canon}' ('{prev}' vs '{val}')"
                    ));
                }
                seen.insert(canon.clone(), val.to_owned());
                d.set_config(&canon, val)?;
            }
        }
        return Ok(());
    }
    for child in &el.children {
        collect_config_recursive(child, d, seen, solver_name, cancel, depth + 1)?;
    }
    Ok(())
}

fn read_config_set(
    pkg: &mut Package<'_>,
    cs_part: &str,
    d: &mut Diagram,
    cancel: &AtomicBool,
) -> Result<()> {
    let bytes = pkg.part(cs_part)?;
    let root = opc::parse_xml(&bytes, cancel)?;
    let valid_root = root.name == "ConfigSet"
        || (root.name == "Object" && root.attr("ClassName") == Some("Simulink.ConfigSet"));
    if !valid_root {
        return Err(format!(
            "SLX {cs_part}: expected root <ConfigSet>, found <{}>",
            root.name
        ));
    }
    let mut seen = BTreeMap::new();
    let mut solver_name = None;
    collect_config_recursive(&root, d, &mut seen, &mut solver_name, cancel, 0)?;
    if !seen.contains_key("Solver")
        && let Some(sn) = solver_name
        && !sn.is_empty()
    {
        d.set_config("Solver", &sn)?;
    }
    Ok(())
}

/// Direct leaf `<P Name="...">value</P>` properties on an element; ignores
/// structured `<P>` children (e.g. visual/codegen `<Array>` or `<Object>` blobs).
fn direct_leaf_properties(el: &Element) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for p in el.children_named("P") {
        let name = p.required_attr("Name")?;
        if !p.children.is_empty() {
            continue;
        }
        if out.insert(name.to_owned(), p.text.clone()).is_some() {
            return Err(format!("SLX: duplicate parameter '{name}'"));
        }
    }
    Ok(out)
}

/// Direct leaf `<P Name="...">value</P>` properties borrowed into a case-insensitive
/// [`TierMap`]; rejects exact duplicate `<P Name="...">` and records case-variant
/// duplicates as ambiguous.
fn direct_leaf_tier(el: &Element) -> Result<TierMap<'_>> {
    let mut out = TierMap::default();
    for p in el.children_named("P") {
        let name = p.required_attr("Name")?;
        if !p.children.is_empty() {
            continue;
        }
        out.insert(name, &p.text, true)?;
    }
    Ok(out)
}

fn mask_type_from_block<'a>(
    block_el: &'a Element,
    props: &LayeredProps<'a>,
    block_label: &str,
) -> Result<&'a str> {
    if let Some(v) = props
        .own_props
        .get("MaskType", block_label, "block properties")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(v);
    }
    if let Some(mask) = block_el.child("Mask")
        && let Some(t) = mask.child("Type")
        && !t.text.trim().is_empty()
    {
        return Ok(t.text.trim());
    }
    Ok(props
        .get("MaskType", block_label)?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(""))
}

fn collect_mask_parameters(block_el: &Element, mask_props: &mut OwnedTierMap) {
    let Some(mask) = block_el.child("Mask") else {
        return;
    };
    for mp in mask.children_named("MaskParameter") {
        let Some(name) = mp.attr("Name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let value = if let Some(v) = mp.attr("Value") {
            v.to_owned()
        } else if let Some(v_el) = mp.child("Value") {
            v_el.text.clone()
        } else {
            String::new()
        };
        mask_props.insert(name, value);
    }
}

/// Reconstructs user-subsystem mask parameters (`Mask`, `MaskType`,
/// `MaskInitialization`, `MaskVariables`, `MaskValueString`, `MaskPromptString`)
/// from a structured `<Mask>` element into `mask_props` (below `own_props` so
/// explicit `<P>` values on `<Block>` always take precedence).
fn apply_user_mask(
    block_el: &Element,
    sid: &str,
    name: &str,
    mask_props: &mut OwnedTierMap,
) -> Result<()> {
    let Some(mask_el) = block_el.child("Mask") else {
        return Ok(());
    };
    mask_props.insert("Mask", "on".to_owned());
    if let Some(t) = mask_el.child("Type") {
        mask_props.insert("MaskType", t.text.clone());
    }
    if let Some(init) = mask_el.child("Initialization") {
        mask_props.insert("MaskInitialization", init.text.clone());
    }

    let mut vars = Vec::new();
    let mut vals = Vec::new();
    let mut prompts = Vec::new();
    for (idx, mp) in mask_el.children_named("MaskParameter").enumerate() {
        let pname = mp.required_attr("Name")?.trim();
        if pname.is_empty() {
            return Err(format!(
                "SLX block SID {sid} ('{name}'): <MaskParameter> requires non-empty Name"
            ));
        }
        let eval_off = mp
            .attr("Evaluate")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
        let sigil = if eval_off { '&' } else { '@' };
        vars.push(format!("{pname}={sigil}{};", idx + 1));

        let val = if let Some(v) = mp.attr("Value") {
            v.to_owned()
        } else if let Some(v_el) = mp.child("Value") {
            v_el.text.clone()
        } else {
            String::new()
        };
        vals.push(val);

        let prompt = if let Some(p_el) = mp.child("Prompt") {
            p_el.text.clone()
        } else if let Some(p) = mp.attr("Prompt") {
            p.to_owned()
        } else {
            String::new()
        };
        prompts.push(prompt);
    }

    if !vars.is_empty() {
        mask_props.insert("MaskVariables", vars.concat());
        let val_str = if vals.iter().all(|s| s.is_empty()) {
            String::new()
        } else {
            vals.join("|")
        };
        mask_props.insert("MaskValueString", val_str);
        let prompt_str = if prompts.iter().all(|s| s.is_empty()) {
            String::new()
        } else {
            prompts.join("|")
        };
        mask_props.insert("MaskPromptString", prompt_str);
    }

    Ok(())
}

fn resolve_system_ref(ctx: &ReadCtx<'_, '_>, ref_id: &str) -> Result<String> {
    if let Some(target) = ctx.bd_rels.get(ref_id) {
        return Ok(target.clone());
    }
    let candidate = format!("simulink/systems/{ref_id}.xml");
    if ctx.pkg.has_part(&candidate) {
        return Ok(candidate);
    }
    if ref_id.ends_with(".xml") {
        let candidate2 = format!("simulink/systems/{ref_id}");
        if ctx.pkg.has_part(&candidate2) {
            return Ok(candidate2);
        }
    }
    Err(format!(
        "SLX: external <System Ref='{ref_id}'/> target not found in archive"
    ))
}

fn parse_endpoint(text: &str) -> Result<(&str, &str, usize)> {
    let bad = || format!("SLX: invalid line endpoint '{text}'");
    let (sid, rest) = text.trim().split_once('#').ok_or_else(bad)?;
    let (kind, idx_str) = rest.split_once(':').ok_or_else(bad)?;
    if sid.is_empty() || kind.is_empty() {
        return Err(bad());
    }
    let port: usize = idx_str.parse().map_err(|_| bad())?;
    if port == 0 {
        return Err(bad());
    }
    Ok((sid, kind, port))
}

/// Resolves a line endpoint SID against the current `<System>`'s local SID map,
/// supporting both exact matches and local (`"1"`) <-> colon-qualified (`"12:1"`)
/// forms used in split `simulink/systems/system_N.xml` parts.
fn resolve_local_sid(
    sid: &str,
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
) -> Option<usize> {
    if let Some(&blk) = local_sids.get(sid) {
        return Some(blk);
    }
    if let Some(ps) = parent_sid {
        if !sid.contains(':') {
            let qualified = format!("{ps}:{sid}");
            if let Some(&blk) = local_sids.get(&qualified) {
                return Some(blk);
            }
        } else if let Some(local) = sid.strip_prefix(ps).and_then(|rest| rest.strip_prefix(':'))
            && let Some(&blk) = local_sids.get(local)
        {
            return Some(blk);
        }
    }
    let sid_has_colon = sid.contains(':');
    let suffix = sid.rsplit(':').next().unwrap_or(sid);
    let mut matched = None;
    for (k, &blk) in local_sids {
        if (sid_has_colon || k.contains(':')) && k.rsplit(':').next() == Some(suffix) {
            if matched.is_some() {
                return None;
            }
            matched = Some(blk);
        }
    }
    matched
}

fn resolve_src_port(
    text: &str,
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
) -> Result<PortRef> {
    let (sid, kind_str, port) = parse_endpoint(text)?;
    let block = resolve_local_sid(sid, local_sids, parent_sid)
        .ok_or_else(|| format!("SLX: line Src '{text}' references unknown SID '{sid}'"))?;
    let kind = match kind_str {
        "out" => PortKind::Outport,
        "state" => PortKind::State,
        other => {
            return Err(format!(
                "SLX: line Src '{text}' has unsupported port kind '{other}'"
            ));
        }
    };
    Ok(PortRef { block, port, kind })
}

fn resolve_dst_port(
    d: &Diagram,
    text: &str,
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
) -> Result<PortRef> {
    let (sid, kind_str, index) = parse_endpoint(text)?;
    let block = resolve_local_sid(sid, local_sids, parent_sid)
        .ok_or_else(|| format!("SLX: line Dst '{text}' references unknown SID '{sid}'"))?;
    let [en, tr, act] = p1::control_ranges(d, block);
    let port = match kind_str {
        "in" => index,
        "enable" => {
            if index > en.len() {
                return Err(format!(
                    "SLX: line Dst '{text}' targets Enable port {index} on block '{}' which has {}",
                    d.blocks[block].name,
                    en.len()
                ));
            }
            en.start + index
        }
        "trigger" => {
            if index > tr.len() {
                return Err(format!(
                    "SLX: line Dst '{text}' targets Trigger port {index} on block '{}' which has {}",
                    d.blocks[block].name,
                    tr.len()
                ));
            }
            tr.start + index
        }
        "ifaction" => {
            if index > act.len() {
                return Err(format!(
                    "SLX: line Dst '{text}' targets Action port {index} on block '{}' which has {}",
                    d.blocks[block].name,
                    act.len()
                ));
            }
            act.start + index
        }
        other => {
            return Err(format!(
                "SLX: line Dst '{text}' has unsupported port kind '{other}'"
            ));
        }
    };
    Ok(PortRef {
        block,
        port,
        kind: PortKind::Inport,
    })
}

#[allow(clippy::too_many_arguments)]
fn wire_line_dsts(
    d: &mut Diagram,
    el: &Element,
    src: PortRef,
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
    handles: &mut Handles,
    cancel: &AtomicBool,
    depth: usize,
) -> Result<usize> {
    opc::check_cancel(cancel)?;
    if depth > MAX_XML_DEPTH {
        return Err("SLX: <Branch> nesting exceeds XML depth limit".into());
    }
    let props = direct_leaf_properties(el)?;
    if depth > 0 && props.contains_key("Src") {
        return Err("SLX: <Branch> cannot override line Src".into());
    }
    if let Some(sig_name) = props.get("Name")
        && !sig_name.is_empty()
        && d.signal(src).name.is_empty()
    {
        d.set_signal(src, |s| s.name = sig_name.clone())?;
    }
    let mut count = 0usize;
    if let Some(dst_text) = props.get("Dst") {
        let dst = resolve_dst_port(d, dst_text, local_sids, parent_sid)?;
        if d.lines.len() >= MAX_LINES {
            return Err(format!("SLX: model exceeds {MAX_LINES} lines"));
        }
        d.connect(src, dst, handles)?;
        count += 1;
    }
    for branch in el.children_named("Branch") {
        let sub = wire_line_dsts(
            d,
            branch,
            src,
            local_sids,
            parent_sid,
            handles,
            cancel,
            depth + 1,
        )?;
        if sub == 0 {
            return Err("SLX: <Branch> has no Dst or nested <Branch>".into());
        }
        count += sub;
    }
    Ok(count)
}

fn apply_block_ports(d: &mut Diagram, block_idx: usize, block_el: &Element) -> Result<()> {
    let block_label = format!("SLX block '{}'", d.blocks[block_idx].name);
    for port_el in block_el.children_named("Port") {
        let props = direct_leaf_properties(port_el)?;
        common::apply_port_signal_props(d, block_idx, &props, &block_label, "<Port>", |e| e)?;
    }
    Ok(())
}

fn scan_inferred_modelref_dsts(
    el: &Element,
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
    inferred: &BTreeSet<usize>,
    counts: &mut BTreeMap<usize, (usize, usize)>,
    depth: usize,
) {
    if depth > MAX_XML_DEPTH {
        return;
    }
    for p in el.children_named("P") {
        if p.children.is_empty()
            && p.attr("Name") == Some("Dst")
            && let Ok((sid, kind, port)) = parse_endpoint(&p.text)
            && kind == "in"
            && port <= library::MAX_PORTS
            && let Some(blk) = resolve_local_sid(sid, local_sids, parent_sid)
            && inferred.contains(&blk)
        {
            let entry = counts.entry(blk).or_default();
            entry.0 = entry.0.max(port);
        }
    }
    for branch in el.children_named("Branch") {
        scan_inferred_modelref_dsts(branch, local_sids, parent_sid, inferred, counts, depth + 1);
    }
}

/// Sizes `ModelReference` blocks that lacked explicit `Ports` metadata to the
/// minimum `(inputs, outputs)` referenced by `<Port>` metadata and `<Line>` /
/// `<Branch>` endpoints in this `<System>`, so wiring succeeds and the engine
/// load fallback can subsequently verify endpoints against the child model.
fn infer_modelref_ports(
    d: &mut Diagram,
    sys_el: &Element,
    pending_ports: &[(usize, &Element)],
    local_sids: &BTreeMap<String, usize>,
    parent_sid: Option<&str>,
    inferred: &BTreeSet<usize>,
    handles: &mut Handles,
) {
    if inferred.is_empty() {
        return;
    }
    let mut counts: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for &(at, block_el) in pending_ports {
        if !inferred.contains(&at) {
            continue;
        }
        for port_el in block_el.children_named("Port") {
            if let Ok(props) = direct_leaf_properties(port_el)
                && let Some(num_str) = props.get("PortNumber")
                && let Ok(port) = num_str.trim().parse::<usize>()
                && (1..=library::MAX_PORTS).contains(&port)
            {
                let pt = props.get("PortType").map(|s| s.trim()).unwrap_or("out");
                if pt.eq_ignore_ascii_case("out") {
                    let entry = counts.entry(at).or_default();
                    entry.1 = entry.1.max(port);
                }
            }
        }
    }
    for line_el in sys_el.children_named("Line") {
        for p in line_el.children_named("P") {
            if p.children.is_empty()
                && p.attr("Name") == Some("Src")
                && let Ok((sid, kind, port)) = parse_endpoint(&p.text)
                && kind == "out"
                && port <= library::MAX_PORTS
                && let Some(blk) = resolve_local_sid(sid, local_sids, parent_sid)
                && inferred.contains(&blk)
            {
                let entry = counts.entry(blk).or_default();
                entry.1 = entry.1.max(port);
            }
        }
        scan_inferred_modelref_dsts(line_el, local_sids, parent_sid, inferred, &mut counts, 0);
    }
    for (at, (nin, nout)) in counts {
        d.set_block_port_counts(
            at,
            PortCounts {
                inputs: nin,
                outputs: nout,
                state: 0,
            },
            handles,
        );
    }
}

/// Reads one `<System>` (inline or external `<System Ref="..."/>`) into `d`
/// under `parent_scope` (`""` for the root system, or the enclosing subsystem's
/// `inner_path`).
#[allow(clippy::too_many_arguments)]
fn read_system(
    d: &mut Diagram,
    sys_el: &Element,
    parent_scope: &str,
    parent_sid: Option<&str>,
    handles: &mut Handles,
    ctx: &mut ReadCtx<'_, '_>,
    subsystem_depth: usize,
    is_external: bool,
) -> Result<()> {
    opc::check_cancel(ctx.cancel)?;
    if subsystem_depth > MAX_SUBSYSTEM_DEPTH {
        return Err(format!(
            "SLX: subsystem nesting exceeds maximum depth of {MAX_SUBSYSTEM_DEPTH}"
        ));
    }
    if let Some(ref_id) = sys_el.attr("Ref") {
        let target = resolve_system_ref(ctx, ref_id)?;
        let key = target.to_ascii_lowercase();
        if !ctx.visited_refs.insert(key.clone()) {
            return Err(format!(
                "SLX: cyclic <System Ref='{ref_id}'/> (target '{target}')"
            ));
        }
        if ctx.visited_refs.len() > MAX_SUBSYSTEM_DEPTH + 2 {
            ctx.visited_refs.remove(&key);
            return Err(format!(
                "SLX: subsystem nesting exceeds maximum depth of {MAX_SUBSYSTEM_DEPTH}"
            ));
        }
        let ext_bytes = ctx.pkg.part(&target)?;
        let ext_root = opc::parse_xml(&ext_bytes, ctx.cancel)?;
        if ext_root.name != "System" {
            ctx.visited_refs.remove(&key);
            return Err(format!(
                "SLX {target}: expected root <System>, found <{}>",
                ext_root.name
            ));
        }
        let res = read_system(
            d,
            &ext_root,
            parent_scope,
            parent_sid,
            handles,
            ctx,
            subsystem_depth,
            true,
        );
        ctx.visited_refs.remove(&key);
        return res;
    }

    let mut local_sids: BTreeMap<String, usize> = BTreeMap::new();
    let mut pending_ports: Vec<(usize, &Element)> = Vec::new();
    let mut port_nums = SystemPortNumbers::default();
    let mut inferred_modelrefs: BTreeSet<usize> = BTreeSet::new();

    // Pass 1: insert all blocks in this system (and recurse into user subsystems)
    // before wiring lines, since <Line> elements may precede or interleave with <Block>s.
    for block_el in sys_el.children_named("Block") {
        opc::check_cancel(ctx.cancel)?;
        let block_type = block_el.required_attr("BlockType")?.trim();
        let name = block_el.required_attr("Name")?;
        let sid = block_el.required_attr("SID")?.trim();
        if block_type.is_empty() || name.is_empty() || sid.is_empty() {
            return Err(format!(
                "SLX: <Block> requires non-empty BlockType, Name, and SID (got BlockType='{block_type}', Name='{name}', SID='{sid}')"
            ));
        }
        if local_sids.contains_key(sid) {
            return Err(format!("SLX: duplicate block SID '{sid}' on '{name}'"));
        }
        let global_sid = if is_external
            && !sid.contains(':')
            && let Some(ps) = parent_sid
        {
            format!("{ps}:{sid}")
        } else {
            sid.to_owned()
        };
        if !ctx.global_sids.insert(global_sid.clone()) {
            return Err(format!("SLX: duplicate block SID '{sid}' on '{name}'"));
        }

        let own_props = direct_leaf_tier(block_el)?;
        let bt_defaults = ctx.param_defaults.get(block_type);
        let base_props = LayeredProps {
            block_defaults: &ctx.block_defaults,
            param_defaults: bt_defaults,
            mask_props: None,
            own_props: &own_props,
        };
        let block_label = format!("SLX block SID {sid} ('{name}')");
        let mask_type = mask_type_from_block(block_el, &base_props, &block_label)?;
        let Some(row) =
            common::resolve_library_row(block_type, mask_type, &block_label, &base_props, false)?
        else {
            let path = common::path_in_model(parent_scope, name);
            ctx.foreign
                .add(&path, block_type, mask_type, &base_props, &block_label)?;
            continue;
        };
        let mut rec = BlockRec::from_library(row, name);
        rec.parent = parent_scope.to_owned();

        // For masked library blocks stored as <Block BlockType="SubSystem"|"S-Function">
        // with <Mask><MaskParameter .../>, collect mask parameter values below own_props.
        let mut mask_props = OwnedTierMap::default();
        let has_mask_props = if !row.mask_type.is_empty() {
            collect_mask_parameters(block_el, &mut mask_props);
            true
        } else if p1::is_subsystem(&rec) && block_el.child("Mask").is_some() {
            apply_user_mask(block_el, sid, name, &mut mask_props)?;
            true
        } else {
            false
        };
        let props = LayeredProps {
            block_defaults: &ctx.block_defaults,
            param_defaults: bt_defaults,
            mask_props: has_mask_props.then_some(&mask_props),
            own_props: &own_props,
        };

        if let Some(pos_str) = props.get("Position", &block_label)? {
            rec.position = common::parse_position(pos_str, &block_label)?;
        }

        const SLX_SKIP_KEYS: &[&str] = &[
            "Position",
            "Ports",
            "SourceBlock",
            "SourceType",
            "BlockMirror",
            "BlockRotation",
            "SFBlockType",
            "MatRustUserSubSystem",
        ];
        common::apply_block_props_and_mirror(
            &mut rec,
            &props,
            SLX_SKIP_KEYS,
            &block_label,
            &mut ctx.budget,
        )?;

        let explicit_port = if matches!(rec.block_type.as_str(), "Inport" | "Outport") {
            own_props.get("Port", &block_label, "block properties")?
        } else {
            None
        };

        let chart = rec.is_stateflow_chart();
        if chart {
            rec.chart = Some(
                ctx.charts
                    .remove(&global_sid)
                    .ok_or_else(|| format!("SLX: missing Stateflow chart SID {global_sid}"))?,
            );
        }
        let at = d.insert_block(rec, handles)?;
        if chart {
            d.sync_chart_ports(at, handles);
        }
        common::finalize_msfcn(d, at, &props, handles, &block_label)?;
        if common::finalize_model_reference(d, at, &props, handles, &block_label)? {
            inferred_modelrefs.insert(at);
        }
        port_nums.record(d, at, explicit_port, &block_label)?;
        local_sids.insert(sid.to_owned(), at);

        // User SubSystem: recurse into child <System> without calling p1::populate,
        // and always synchronize port counts (even when the child <System> is empty).
        if p1::is_subsystem(&d.blocks[at]) {
            let mut child_systems = block_el.children_named("System");
            let child_sys = child_systems.next();
            if child_systems.next().is_some() {
                return Err(format!(
                    "SLX block SID {sid} ('{name}'): SubSystem has multiple <System> elements"
                ));
            }
            let child_scope = d.inner_path(at);
            if let Some(child_sys) = child_sys {
                read_system(
                    d,
                    child_sys,
                    &child_scope,
                    Some(&global_sid),
                    handles,
                    ctx,
                    subsystem_depth + 1,
                    false,
                )?;
            }
            d.sync_subsystem_ports(&child_scope, handles);
        }

        if block_el.children_named("Port").next().is_some() {
            pending_ports.push((at, block_el));
        }
    }

    if !ctx.foreign.is_empty() {
        // The file will not be opened; its lines may end at a missing block.
        return Ok(());
    }

    let system_label = if parent_scope.is_empty() {
        format!("SLX model '{}'", d.name)
    } else {
        format!("SLX subsystem '{}/{parent_scope}'", d.name)
    };
    port_nums.finish(d, &system_label)?;

    infer_modelref_ports(
        d,
        sys_el,
        &pending_ports,
        &local_sids,
        parent_sid,
        &inferred_modelrefs,
        handles,
    );

    // Apply <Port> signal metadata after blocks and any child subsystems have finalized ports.
    for (at, block_el) in pending_ports {
        apply_block_ports(d, at, block_el)?;
    }

    // Pass 2: wire <Line> and nested <Branch> elements in this system.
    for line_el in sys_el.children_named("Line") {
        opc::check_cancel(ctx.cancel)?;
        let props = direct_leaf_properties(line_el)?;
        let src_text = props
            .get("Src")
            .ok_or("SLX: <Line> missing <P Name=\"Src\">")?;
        let src = resolve_src_port(src_text, &local_sids, parent_sid)?;
        let count = wire_line_dsts(
            d,
            line_el,
            src,
            &local_sids,
            parent_sid,
            handles,
            ctx.cancel,
            0,
        )?;
        if count == 0 {
            return Err(format!(
                "SLX: <Line> from '{src_text}' has no Dst or <Branch> destinations"
            ));
        }
    }

    Ok(())
}

fn read_model_workspace(
    pkg: &mut Package<'_>,
    mw_part: &str,
    d: &mut Diagram,
    cancel: &AtomicBool,
) -> Result<()> {
    let bytes = pkg.part(mw_part)?;
    let root = opc::parse_xml_with_text_limit(&bytes, MAX_PART_BYTES, cancel)?;
    if root.name != "ModelWorkspace" {
        return Err(format!(
            "SLX {mw_part}: expected root <ModelWorkspace>, found <{}>",
            root.name
        ));
    }
    if let Some(fmt) = root.attr("Format")
        && fmt != "matrust-workspace"
    {
        return Err(format!(
            "SLX {mw_part}: unsupported ModelWorkspace Format '{fmt}'"
        ));
    }
    if let Some(ver) = root.attr("Version")
        && ver != "1"
    {
        return Err(format!(
            "SLX {mw_part}: unsupported ModelWorkspace Version '{ver}'"
        ));
    }
    let vars: Vec<&Element> = root.children_named("Variable").collect();
    if vars.len() > workspace::MAX_VARIABLES {
        return Err("SLX: ModelWorkspace exceeds variable count limit".into());
    }
    for var_el in vars {
        opc::check_cancel(cancel)?;
        let name = var_el.required_attr("Name")?;
        if d.workspace.contains_key(name) {
            return Err(format!(
                "SLX {mw_part}: duplicate ModelWorkspace variable '{name}'"
            ));
        }
        let stored: workspace::StoredArray = serde_json::from_str(&var_el.text)
            .map_err(|e| format!("SLX {mw_part}: invalid variable '{name}': {e}"))?;
        let array = workspace::decode(stored, cancel)?;
        d.workspace.insert(name.to_owned(), array);
    }
    workspace::validate(&d.workspace, workspace::MAX_BYTES)?;
    Ok(())
}

/// Parses an `.slx` OPC ZIP archive from raw bytes into a [`Diagram`].
pub fn from_slx_bytes(
    bytes: &[u8],
    model_name: &str,
    handles: &mut Handles,
    cancel: &AtomicBool,
) -> Result<Diagram> {
    opc::check_cancel(cancel)?;
    if !valid_model_name(model_name) {
        return Err(format!("SLX: '{model_name}' is not a valid model name"));
    }
    let mut pkg = Package::new(bytes, cancel)?;
    if pkg.has_part("[Content_Types].xml") {
        validate_content_types(&mut pkg, cancel)?;
    }

    let rels_bytes = pkg.part("_rels/.rels")?;
    let rels = parse_rels(&rels_bytes, &pkg, "", "_rels/.rels", cancel)?;
    let mut bd_part: Option<String> = None;
    let mut csi_part: Option<String> = None;
    let mut sf_part = None;
    let mut mw_part: Option<String> = None;
    for r in rels {
        if r.rel_type == REL_BLOCK_DIAGRAM {
            if bd_part.replace(r.target).is_some() {
                return Err("SLX _rels/.rels: duplicate blockDiagram relationship".into());
            }
        } else if r.rel_type == REL_CONFIG_SET_INFO {
            if csi_part.replace(r.target).is_some() {
                return Err("SLX _rels/.rels: duplicate configSetInfo relationship".into());
            }
        } else if r.rel_type == sf::REL {
            if sf_part.replace(r.target).is_some() {
                return Err("SLX: duplicate Stateflow relationship".into());
            }
        } else if r.rel_type == REL_MODEL_WORKSPACE && mw_part.replace(r.target).is_some() {
            return Err("SLX _rels/.rels: duplicate modelWorkspace relationship".into());
        }
    }
    let bd_part = bd_part.ok_or("SLX _rels/.rels: missing blockDiagram relationship")?;
    let csi_part = csi_part.ok_or("SLX _rels/.rels: missing configSetInfo relationship")?;

    let mut bd_rels = BTreeMap::new();
    let (bd_dir, bd_rels_path) = rels_path_for(&bd_part);
    if pkg.has_part(&bd_rels_path) {
        let bytes = pkg.part(&bd_rels_path)?;
        for r in parse_rels(&bytes, &pkg, &bd_dir, &bd_rels_path, cancel)? {
            bd_rels.insert(r.id, r.target);
        }
    }

    let mut d = Diagram::new(model_name, handles.next());

    let cs_part = read_active_config_part(&mut pkg, &csi_part, cancel)?;
    read_config_set(&mut pkg, &cs_part, &mut d, cancel)?;

    let bd_bytes = pkg.part(&bd_part)?;
    let bd_root = opc::parse_xml(&bd_bytes, cancel)?;
    if bd_root.name != "ModelInformation" {
        return Err(format!(
            "SLX {bd_part}: expected root <ModelInformation>, found <{}>",
            bd_root.name
        ));
    }
    let model = bd_root.one("Model")?;
    for (k, v) in direct_leaf_properties(model)? {
        if let Some(canon) = d.config_key(&k).map(str::to_owned) {
            d.set_config(&canon, &v)?;
        }
    }

    let block_defaults = match model.child("BlockDefaults") {
        Some(el) => direct_leaf_tier(el)?,
        None => TierMap::default(),
    };
    let mut param_defaults: BTreeMap<&str, TierMap<'_>> = BTreeMap::new();
    if let Some(bpd) = model.child("BlockParameterDefaults") {
        for blk in bpd.children_named("Block") {
            let bt = blk.required_attr("BlockType")?.trim();
            if bt.is_empty() {
                return Err(
                    "SLX BlockParameterDefaults: <Block> missing non-empty BlockType".into(),
                );
            }
            let entry = param_defaults.entry(bt).or_default();
            for p in blk.children_named("P") {
                let pname = p.required_attr("Name")?;
                if !p.children.is_empty() {
                    continue;
                }
                entry.insert(pname, &p.text, true)?;
            }
        }
    }

    let mut budget = DecodedBudget::new(MAX_DECODED_MODEL_BYTES);
    for v in d.config.values() {
        budget.charge(v.len(), "SLX config")?;
    }

    let root_sys = model.one("System")?;
    let charts = if let Some(path) = sf_part {
        let data = pkg.part(&path)?;
        budget.charge(data.len(), "Stateflow part")?;
        sf::read(&data, cancel)?
    } else {
        BTreeMap::new()
    };
    let mut ctx = ReadCtx {
        charts,
        pkg,
        bd_rels,
        block_defaults,
        param_defaults,
        visited_refs: BTreeSet::new(),
        global_sids: BTreeSet::new(),
        budget,
        cancel,
        foreign: Default::default(),
    };
    read_system(&mut d, root_sys, "", None, handles, &mut ctx, 0, false)?;
    if !ctx.foreign.is_empty() {
        return Err(ctx.foreign.message());
    }

    if !ctx.charts.is_empty() {
        return Err("SLX: unlinked Stateflow chart records".into());
    }
    if let Some(mw_part) = mw_part {
        read_model_workspace(&mut ctx.pkg, &mw_part, &mut d, cancel)?;
    }

    d.dirty = false;
    Ok(d)
}

/// Reads and parses an `.slx` file from disk into a [`Diagram`].
pub fn load_file(path: &Path, handles: &mut Handles, cancel: &AtomicBool) -> Result<Diagram> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !valid_model_name(stem) {
        return Err(format!(
            "SLX: '{stem}' is not a valid model name (a letter followed by letters, digits or underscores)"
        ));
    }
    let bytes = opc::read_archive_file(path, cancel)?;
    let mut d = from_slx_bytes(&bytes, stem, handles, cancel)?;
    d.file = Some(path.to_path_buf());
    d.dirty = false;
    Ok(d)
}
