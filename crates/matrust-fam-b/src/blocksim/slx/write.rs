//! `.slx` (OPC ZIP + Simulink XML) writer for [`crate::blocksim::Diagram`].
//!
//! Emits ISO/IEC 29500-2 OPC packages following `docs/ref/blocksim-s4-slx-format.md`:
//! - `[Content_Types].xml`
//! - `_rels/.rels`
//! - `simulink/blockdiagram.xml`
//! - `simulink/configSetInfo.xml`
//! - `simulink/configSet0.xml`
//! - `simulink/modelworkspace.xml` (only when `d.workspace` is non-empty)
use super::opc::{
    self, CONTENT_TYPES_NS, CT_BLOCK_DIAGRAM, CT_CONFIG_SET, CT_CONFIG_SET_INFO,
    CT_MODEL_WORKSPACE, CT_RELS, CT_XML, MAX_PART_BYTES, MAX_XML_DEPTH, MAX_XML_EVENTS,
    MAX_XML_VALUE_BYTES, REL_BLOCK_DIAGRAM, REL_CONFIG_SET_INFO, REL_MODEL_WORKSPACE, RELS_NS,
    XmlWriter,
};
use crate::blocksim::stateflow::slx as sf;
use crate::blocksim::{
    blocks::p1,
    diagram::{BLOCK_ATTRIBUTES, BlockRec, Diagram, PortKind, PortRef, Result},
    file, workspace,
};
use std::path::Path;

const MASK_PARAMS: &[&str] = &[
    "Mask",
    "MaskType",
    "MaskVariables",
    "MaskValueString",
    "MaskPromptString",
    "MaskInitialization",
];

fn is_callback_key(key: &str) -> bool {
    key.ends_with("Fcn")
}

fn is_mask_param(key: &str) -> bool {
    MASK_PARAMS.iter().any(|k| k.eq_ignore_ascii_case(key))
}

fn format_coord(x: f64) -> String {
    let x = if x == 0.0 { 0.0 } else { x };
    if x.fract() == 0.0 && x.abs() <= 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn format_position(p: [f64; 4]) -> String {
    format!(
        "[{}, {}, {}, {}]",
        format_coord(p[0]),
        format_coord(p[1]),
        format_coord(p[2]),
        format_coord(p[3])
    )
}

fn format_ports(d: &Diagram, idx: usize) -> String {
    let b = &d.blocks[idx];
    let out = b.ports.outport.len();
    let state = b.ports.state.len();
    if p1::is_subsystem(b) {
        let [en, tr, act] = p1::control_ranges(d, idx);
        let enable = en.len();
        let trigger = tr.len();
        let action = act.len();
        let data_in = b
            .ports
            .inport
            .len()
            .saturating_sub(enable + trigger + action);
        let mut counts = vec![data_in, out, enable, trigger, state, 0, 0, action];
        while counts.len() > 2 && counts.last() == Some(&0) {
            counts.pop();
        }
        let body: Vec<String> = counts.iter().map(usize::to_string).collect();
        format!("[{}]", body.join(", "))
    } else if state > 0 {
        format!("[{}, {}, 0, 0, {}]", b.ports.inport.len(), out, state)
    } else {
        format!("[{}, {}]", b.ports.inport.len(), out)
    }
}

fn default_attr_value(key: &str) -> Option<&'static str> {
    BLOCK_ATTRIBUTES
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| *v)
}

fn emit_non_default_attrs(w: &mut XmlWriter, b: &BlockRec) -> Result<()> {
    for (k, v) in &b.attrs {
        if default_attr_value(k) != Some(v.as_str()) {
            w.text_tag("P", &[("Name", k)], v)?;
        }
    }
    Ok(())
}

fn emit_block_ports(w: &mut XmlWriter, b: &BlockRec) -> Result<()> {
    for kind in [PortKind::Outport, PortKind::State] {
        for (i, handle) in b.ports.of(kind).iter().enumerate() {
            let Some((_, props)) = b.ports.signals.iter().find(|(h, _)| h == handle) else {
                continue;
            };
            if props.name.is_empty() && !props.logged {
                continue;
            }
            w.open_tag("Port", &[])?;
            let num = (i + 1).to_string();
            w.text_tag("P", &[("Name", "PortNumber")], &num)?;
            if kind == PortKind::State {
                w.text_tag("P", &[("Name", "PortType")], "state")?;
            }
            if !props.name.is_empty() {
                w.text_tag("P", &[("Name", "Name")], &props.name)?;
            }
            if props.logged {
                w.text_tag("P", &[("Name", "DataLogging")], "on")?;
            }
            w.close_tag("Port");
        }
    }
    Ok(())
}

struct MaskEntry {
    idx: usize,
    order: usize,
    name: String,
    evaluate: &'static str,
    value: String,
    prompt: String,
}

fn parse_mask_entries(d: &Diagram, b: &BlockRec) -> Result<Vec<MaskEntry>> {
    let vars_str = b.param("MaskVariables").unwrap_or("");
    let values: Vec<&str> = match b.param("MaskValueString").unwrap_or("") {
        "" => Vec::new(),
        s => s.split('|').collect(),
    };
    let prompts: Vec<&str> = match b.param("MaskPromptString").unwrap_or("") {
        "" => Vec::new(),
        s => s.split('|').collect(),
    };
    let mut entries = Vec::new();
    for (order, raw) in vars_str.split(';').enumerate() {
        let item = raw.trim();
        if item.is_empty() {
            continue;
        }
        let bad = || {
            format!(
                "Cannot save '{}': invalid MaskVariables entry '{item}' on subsystem '{}'.",
                d.name, b.name
            )
        };
        let (name, spec) = item.split_once('=').ok_or_else(bad)?;
        let name = name.trim();
        let spec = spec.trim();
        if name.is_empty() || spec.is_empty() {
            return Err(bad());
        }
        let (evaluate, num_str) = if let Some(rest) = spec.strip_prefix('@') {
            ("on", rest)
        } else if let Some(rest) = spec.strip_prefix('&') {
            ("off", rest)
        } else {
            return Err(bad());
        };
        let idx: usize = num_str.parse().map_err(|_| bad())?;
        if idx == 0 {
            return Err(bad());
        }
        let value = values.get(idx - 1).copied().unwrap_or("").to_string();
        let prompt = prompts.get(idx - 1).copied().unwrap_or("").to_string();
        entries.push(MaskEntry {
            idx,
            order,
            name: name.to_string(),
            evaluate,
            value,
            prompt,
        });
    }
    entries.sort_by_key(|e| (e.idx, e.order));
    Ok(entries)
}

fn is_user_subsystem_masked(b: &BlockRec) -> bool {
    b.param("Mask")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
        || b.param("MaskType").is_some_and(|v| !v.is_empty())
        || b.param("MaskVariables").is_some_and(|v| !v.is_empty())
        || b.param("MaskValueString").is_some_and(|v| !v.is_empty())
        || b.param("MaskPromptString").is_some_and(|v| !v.is_empty())
        || b.param("MaskInitialization").is_some_and(|v| !v.is_empty())
}

fn emit_subsystem_mask(w: &mut XmlWriter, d: &Diagram, b: &BlockRec) -> Result<()> {
    if !is_user_subsystem_masked(b) {
        return Ok(());
    }
    let mask_type = b.param("MaskType").unwrap_or("");
    let mask_init = b.param("MaskInitialization").unwrap_or("");
    let entries = parse_mask_entries(d, b)?;
    if mask_type.is_empty() && mask_init.is_empty() && entries.is_empty() {
        w.empty_tag("Mask", &[])?;
        return Ok(());
    }
    w.open_tag("Mask", &[])?;
    if !mask_type.is_empty() {
        w.text_tag("Type", &[], mask_type)?;
    }
    if !mask_init.is_empty() {
        w.text_tag("Initialization", &[], mask_init)?;
    }
    for entry in &entries {
        w.open_tag(
            "MaskParameter",
            &[
                ("Name", &entry.name),
                ("Type", "edit"),
                ("Evaluate", entry.evaluate),
                ("Value", &entry.value),
            ],
        )?;
        w.text_tag("Prompt", &[], &entry.prompt)?;
        w.close_tag("MaskParameter");
    }
    w.close_tag("Mask");
    Ok(())
}

fn src_endpoint(src: PortRef) -> Result<String> {
    let sid = src.block + 1;
    let kind = match src.kind {
        PortKind::Outport => "out",
        PortKind::State => "state",
        PortKind::Inport => return Err("SLX: line source cannot be an input port".into()),
    };
    Ok(format!("{sid}#{kind}:{}", src.port))
}

fn dst_endpoint(d: &Diagram, dst: PortRef) -> Result<String> {
    if dst.kind != PortKind::Inport || dst.port == 0 {
        return Err("SLX: line destination must be a 1-based input port".into());
    }
    let sid = dst.block + 1;
    let [en, tr, act] = p1::control_ranges(d, dst.block);
    let zero = dst.port - 1;
    if en.contains(&zero) {
        Ok(format!("{sid}#enable:{}", zero - en.start + 1))
    } else if tr.contains(&zero) {
        Ok(format!("{sid}#trigger:{}", zero - tr.start + 1))
    } else if act.contains(&zero) {
        Ok(format!("{sid}#ifaction:{}", zero - act.start + 1))
    } else {
        Ok(format!("{sid}#in:{}", dst.port))
    }
}

fn emit_system(w: &mut XmlWriter, d: &Diagram, scope: &str, depth: usize) -> Result<()> {
    if depth >= MAX_XML_DEPTH.saturating_sub(4) {
        return Err("SLX: subsystem nesting exceeds XML depth limit".into());
    }
    w.open_tag("System", &[])?;
    for (idx, b) in d.blocks.iter().enumerate() {
        if b.parent != scope {
            continue;
        }
        let sid = (idx + 1).to_string();
        let row = b
            .library_row()
            .ok_or_else(|| format!("SLX: block '{}' is not in the block library", b.name))?;
        let pos = format_position(b.position);
        let ports = format_ports(d, idx);

        if b.is_stateflow_chart() {
            w.open_tag(
                "Block",
                &[("BlockType", "SubSystem"), ("Name", &b.name), ("SID", &sid)],
            )?;
            w.text_tag("P", &[("Name", "SFBlockType")], "Chart")?;
            w.text_tag("P", &[("Name", "Position")], &pos)?;
            w.text_tag("P", &[("Name", "Ports")], &ports)?;
            for (k, v) in &b.params {
                if k != "SFBlockType" {
                    w.text_tag("P", &[("Name", k)], v)?;
                }
            }
            emit_non_default_attrs(w, b)?;
            emit_block_ports(w, b)?;
            w.close_tag("Block");
        } else if !b.mask_type.is_empty() {
            // Masked library block -> BlockType="Reference".
            w.open_tag(
                "Block",
                &[("BlockType", "Reference"), ("Name", &b.name), ("SID", &sid)],
            )?;
            w.text_tag("P", &[("Name", "Position")], &pos)?;
            w.text_tag("P", &[("Name", "Ports")], &ports)?;
            let source_block = row.path();
            w.text_tag("P", &[("Name", "SourceBlock")], &source_block)?;
            w.text_tag("P", &[("Name", "SourceType")], &b.mask_type)?;
            for (k, v) in &b.params {
                w.text_tag("P", &[("Name", k)], v)?;
            }
            emit_non_default_attrs(w, b)?;
            emit_block_ports(w, b)?;
            w.close_tag("Block");
        } else if p1::is_subsystem(b) {
            // User subsystem with optional <Mask> and inline <System>.
            w.open_tag(
                "Block",
                &[("BlockType", "SubSystem"), ("Name", &b.name), ("SID", &sid)],
            )?;
            w.text_tag("P", &[("Name", "Position")], &pos)?;
            w.text_tag("P", &[("Name", "Ports")], &ports)?;
            w.text_tag("P", &[("Name", "MatRustUserSubSystem")], "on")?;
            if is_user_subsystem_masked(b) {
                w.text_tag("P", &[("Name", "Mask")], b.param("Mask").unwrap_or("off"))?;
            }
            for (k, v) in &b.params {
                if is_mask_param(k) {
                    continue;
                }
                let default = row
                    .params
                    .iter()
                    .find(|(rk, _)| rk.eq_ignore_ascii_case(k))
                    .map(|(_, rv)| *rv);
                if default != Some(v.as_str()) {
                    w.text_tag("P", &[("Name", k)], v)?;
                }
            }
            emit_non_default_attrs(w, b)?;
            emit_block_ports(w, b)?;
            emit_subsystem_mask(w, d, b)?;
            let child_scope = d.inner_path(idx);
            emit_system(w, d, &child_scope, depth + 2)?;
            w.close_tag("Block");
        } else {
            // Primitive unmasked block.
            w.open_tag(
                "Block",
                &[
                    ("BlockType", &b.block_type),
                    ("Name", &b.name),
                    ("SID", &sid),
                ],
            )?;
            w.text_tag("P", &[("Name", "Position")], &pos)?;
            w.text_tag("P", &[("Name", "Ports")], &ports)?;
            let is_port_block = matches!(b.block_type.as_str(), "Inport" | "Outport");
            for (k, v) in &b.params {
                let force_port = is_port_block && k.eq_ignore_ascii_case("Port");
                let default = row
                    .params
                    .iter()
                    .find(|(rk, _)| rk.eq_ignore_ascii_case(k))
                    .map(|(_, rv)| *rv);
                if force_port || default != Some(v.as_str()) {
                    w.text_tag("P", &[("Name", k)], v)?;
                }
            }
            emit_non_default_attrs(w, b)?;
            emit_block_ports(w, b)?;
            w.close_tag("Block");
        }
    }

    for line in &d.lines {
        if d.blocks[line.src.block].parent != scope || line.dsts.is_empty() {
            continue;
        }
        for dst in &line.dsts {
            if d.blocks[dst.block].parent != scope {
                return Err(format!(
                    "Cannot save '{}': a line connects blocks across different subsystems.",
                    d.name
                ));
            }
        }
        w.open_tag("Line", &[])?;
        let sig = d.signal(line.src);
        if !sig.name.is_empty() {
            w.text_tag("P", &[("Name", "Name")], &sig.name)?;
        }
        let src = src_endpoint(line.src)?;
        w.text_tag("P", &[("Name", "Src")], &src)?;
        if line.dsts.len() == 1 {
            let dst = dst_endpoint(d, line.dsts[0])?;
            w.text_tag("P", &[("Name", "Dst")], &dst)?;
        } else {
            for &dst_ref in &line.dsts {
                w.open_tag("Branch", &[])?;
                let dst = dst_endpoint(d, dst_ref)?;
                w.text_tag("P", &[("Name", "Dst")], &dst)?;
                w.close_tag("Branch");
            }
        }
        w.close_tag("Line");
    }

    w.close_tag("System");
    Ok(())
}

fn content_types_xml(has_workspace: bool, has_charts: bool) -> Result<Vec<u8>> {
    let mut w = XmlWriter::new();
    w.open_tag("Types", &[("xmlns", CONTENT_TYPES_NS)])?;
    w.empty_tag(
        "Default",
        &[("Extension", "rels"), ("ContentType", CT_RELS)],
    )?;
    w.empty_tag("Default", &[("Extension", "xml"), ("ContentType", CT_XML)])?;
    w.empty_tag(
        "Override",
        &[
            ("PartName", "/simulink/blockdiagram.xml"),
            ("ContentType", CT_BLOCK_DIAGRAM),
        ],
    )?;
    w.empty_tag(
        "Override",
        &[
            ("PartName", "/simulink/configSetInfo.xml"),
            ("ContentType", CT_CONFIG_SET_INFO),
        ],
    )?;
    w.empty_tag(
        "Override",
        &[
            ("PartName", "/simulink/configSet0.xml"),
            ("ContentType", CT_CONFIG_SET),
        ],
    )?;
    if has_workspace {
        w.empty_tag(
            "Override",
            &[
                ("PartName", "/simulink/modelworkspace.xml"),
                ("ContentType", CT_MODEL_WORKSPACE),
            ],
        )?;
    }
    if has_charts {
        w.empty_tag(
            "Override",
            &[
                ("PartName", "/simulink/stateflow.xml"),
                ("ContentType", sf::TYPE),
            ],
        )?;
    }
    w.close_tag("Types");
    Ok(w.into_bytes())
}

fn rels_xml(has_workspace: bool, has_charts: bool) -> Result<Vec<u8>> {
    let mut w = XmlWriter::new();
    w.open_tag("Relationships", &[("xmlns", RELS_NS)])?;
    w.empty_tag(
        "Relationship",
        &[
            ("Id", "blockDiagram"),
            ("Target", "simulink/blockdiagram.xml"),
            ("Type", REL_BLOCK_DIAGRAM),
        ],
    )?;
    w.empty_tag(
        "Relationship",
        &[
            ("Id", "configSetInfo"),
            ("Target", "simulink/configSetInfo.xml"),
            ("Type", REL_CONFIG_SET_INFO),
        ],
    )?;
    if has_workspace {
        w.empty_tag(
            "Relationship",
            &[
                ("Id", "modelWorkspace"),
                ("Target", "simulink/modelworkspace.xml"),
                ("Type", REL_MODEL_WORKSPACE),
            ],
        )?;
    }
    if has_charts {
        w.empty_tag(
            "Relationship",
            &[("Id", "stateflow"), ("Target", sf::PART), ("Type", sf::REL)],
        )?;
    }
    w.close_tag("Relationships");
    Ok(w.into_bytes())
}

fn config_set_info_xml() -> Result<Vec<u8>> {
    let mut w = XmlWriter::new();
    w.open_tag("ConfigSetInfo", &[])?;
    w.text_tag(
        "ConfigSet",
        &[("PartName", "/simulink/configSet0.xml"), ("Active", "true")],
        "Configuration",
    )?;
    w.close_tag("ConfigSetInfo");
    Ok(w.into_bytes())
}

fn config_set0_xml(d: &Diagram, max_events: usize) -> Result<Vec<u8>> {
    let mut w = XmlWriter::with_limits(max_events, MAX_XML_VALUE_BYTES, MAX_PART_BYTES);
    w.open_tag("ConfigSet", &[])?;
    for (k, v) in &d.config {
        if !is_callback_key(k) {
            w.text_tag("P", &[("Name", k)], v)?;
        }
    }
    w.close_tag("ConfigSet");
    Ok(w.into_bytes())
}

fn blockdiagram_xml(d: &Diagram, max_events: usize) -> Result<Vec<u8>> {
    let mut w = XmlWriter::with_limits(max_events, MAX_XML_VALUE_BYTES, MAX_PART_BYTES);
    w.open_tag("ModelInformation", &[("Version", "0.9")])?;
    w.open_tag("Model", &[])?;
    for (k, v) in &d.config {
        if is_callback_key(k) && !v.is_empty() {
            w.text_tag("P", &[("Name", k)], v)?;
        }
    }
    w.open_tag("BlockDefaults", &[])?;
    w.text_tag("P", &[("Name", "Orientation")], "right")?;
    w.text_tag("P", &[("Name", "ForegroundColor")], "black")?;
    w.text_tag("P", &[("Name", "BackgroundColor")], "white")?;
    w.text_tag("P", &[("Name", "ShowName")], "on")?;
    w.close_tag("BlockDefaults");
    w.empty_tag("BlockParameterDefaults", &[])?;
    emit_system(&mut w, d, "", 3)?;
    w.close_tag("Model");
    w.close_tag("ModelInformation");
    Ok(w.into_bytes())
}

fn model_workspace_xml(d: &Diagram, max_events: usize) -> Result<Vec<u8>> {
    let mut w = XmlWriter::with_limits(max_events, MAX_PART_BYTES, MAX_PART_BYTES);
    w.open_tag(
        "ModelWorkspace",
        &[("Format", "matrust-workspace"), ("Version", "1")],
    )?;
    for (name, array) in &d.workspace {
        let encoded = workspace::encode(array);
        let json = serde_json::to_string(&encoded)
            .map_err(|e| format!("Cannot serialize workspace variable '{name}': {e}"))?;
        w.text_tag("Variable", &[("Name", name)], &json)?;
    }
    w.close_tag("ModelWorkspace");
    Ok(w.into_bytes())
}

/// Serializes `d` into an `.slx` OPC ZIP archive in memory.
pub fn to_slx_bytes(d: &Diagram) -> Result<Vec<u8>> {
    to_slx_bytes_with_event_limit(d, MAX_XML_EVENTS)
}

pub(crate) fn to_slx_bytes_with_event_limit(d: &Diagram, max_events: usize) -> Result<Vec<u8>> {
    file::validate_for_save(d)?;
    workspace::validate(&d.workspace, workspace::MAX_BYTES)?;

    let charts = sf::write(d, max_events)?;
    let has_workspace = !d.workspace.is_empty();
    let ct = content_types_xml(has_workspace, charts.is_some())?;
    let rels = rels_xml(has_workspace, charts.is_some())?;
    let bd = blockdiagram_xml(d, max_events)?;
    let csi = config_set_info_xml()?;
    let cs0 = config_set0_xml(d, max_events)?;
    let mw = if has_workspace {
        Some(model_workspace_xml(d, max_events)?)
    } else {
        None
    };

    let mut parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", &ct),
        ("_rels/.rels", &rels),
        ("simulink/blockdiagram.xml", &bd),
        ("simulink/configSetInfo.xml", &csi),
        ("simulink/configSet0.xml", &cs0),
    ];
    if let Some(ref mw_bytes) = mw {
        parts.push(("simulink/modelworkspace.xml", mw_bytes));
    }
    if let Some(ref bytes) = charts {
        parts.push((sf::PART, bytes));
    }
    opc::write_opc_zip(&parts)
}

/// Validates and atomically writes `d` as an `.slx` file at `path`.
pub fn save_file(d: &Diagram, path: &Path) -> Result<()> {
    let bytes = to_slx_bytes(d)?;
    opc::write_atomic_file(
        path,
        &bytes,
        &format!("Cannot save '{}' to {}", d.name, path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksim::{diagram::Handles, library};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn empty_diagram_emits_required_opc_parts() {
        let mut h = Handles::default();
        let d = Diagram::new("empty_m", h.next());
        let bytes = to_slx_bytes(&d).unwrap();
        let cancel = AtomicBool::new(false);
        let mut pkg = opc::Package::new(&bytes, &cancel).unwrap();
        assert_eq!(
            pkg.part_names(),
            &[
                "[Content_Types].xml",
                "_rels/.rels",
                "simulink/blockdiagram.xml",
                "simulink/configSetInfo.xml",
                "simulink/configSet0.xml",
            ]
        );
        let bd = opc::parse_xml(&pkg.part("simulink/blockdiagram.xml").unwrap(), &cancel).unwrap();
        assert_eq!(bd.name, "ModelInformation");
        assert_eq!(bd.attr("Version"), Some("0.9"));
        let model = bd.one("Model").unwrap();
        let sys = model.one("System").unwrap();
        assert!(sys.children.is_empty());
    }

    #[test]
    fn primitive_and_reference_blocks_emit_expected_xml() {
        let mut h = Handles::default();
        let mut d = Diagram::new("m", h.next());
        let c = d
            .insert_block(
                BlockRec::from_library(library::lookup("simulink/Sources/Constant").unwrap(), "C"),
                &mut h,
            )
            .unwrap();
        d.set_block_param(c, "Value", "42", &mut h).unwrap();
        let pid = d
            .insert_block(
                BlockRec::from_library(
                    library::lookup("simulink/Continuous/PID Controller").unwrap(),
                    "PID",
                ),
                &mut h,
            )
            .unwrap();
        d.set_block_param(pid, "P", "2.5", &mut h).unwrap();
        let out = d
            .insert_block(
                BlockRec::from_library(library::lookup("simulink/Sinks/Out1").unwrap(), "Out1"),
                &mut h,
            )
            .unwrap();
        d.connect(
            PortRef {
                block: c,
                port: 1,
                kind: PortKind::Outport,
            },
            PortRef {
                block: pid,
                port: 1,
                kind: PortKind::Inport,
            },
            &mut h,
        )
        .unwrap();
        d.connect(
            PortRef {
                block: pid,
                port: 1,
                kind: PortKind::Outport,
            },
            PortRef {
                block: out,
                port: 1,
                kind: PortKind::Inport,
            },
            &mut h,
        )
        .unwrap();

        let bytes = to_slx_bytes(&d).unwrap();
        let cancel = AtomicBool::new(false);
        let mut pkg = opc::Package::new(&bytes, &cancel).unwrap();
        let bd = opc::parse_xml(&pkg.part("simulink/blockdiagram.xml").unwrap(), &cancel).unwrap();
        let sys = bd.one("Model").unwrap().one("System").unwrap();
        let blocks: Vec<_> = sys.children_named("Block").collect();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].attr("BlockType"), Some("Constant"));
        assert_eq!(blocks[0].attr("SID"), Some("1"));
        assert_eq!(blocks[1].attr("BlockType"), Some("Reference"));
        assert_eq!(blocks[1].attr("SID"), Some("2"));
        let pid_props = blocks[1].properties().unwrap();
        assert_eq!(
            pid_props.get("SourceBlock").map(String::as_str),
            Some("simulink/Continuous/PID Controller")
        );
        assert_eq!(
            pid_props.get("SourceType").map(String::as_str),
            Some("PID 1dof")
        );
        assert_eq!(pid_props.get("P").map(String::as_str), Some("2.5"));
        let out_props = blocks[2].properties().unwrap();
        assert_eq!(out_props.get("Port").map(String::as_str), Some("1"));
    }
}
