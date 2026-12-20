//! Diagram files: `<model>.mrsim`, JSON, version 2.
//!
//! ```text
//! {
//!   "format": "matrust-blocksim", "version": 2, "name": "m",
//!   "config": {"StopTime": "10.0", ...},
//!   "blocks": [{"name": "Gain", "type": "Gain", "mask": "", "position": [l, t, r, b],
//!               "params": [["Gain", "2"], ...], "attrs": [["Tag", ""], ...],
//!               "signals": [{"kind": "out", "port": 1, "name": "y", "logged": true}]}],
//!   "lines": [{"src": {"block": 0, "port": 1, "kind": "out"},
//!              "dst": [{"block": 1, "port": 1}]}]
//! }
//! ```
//!
//! Blocks are named in lines by their index in `blocks`; ports count from 1.
//! Parameter values are the dialog strings. Handles are not saved: a loaded
//! diagram gets new ones. A block is rebuilt from its library row, so a
//! parameter the file does not list has its library default.
//!
//! The desktop Model editor writes another JSON document under the same
//! extension (`version` 1 with `nodes`; `crate::simulation`); it is told
//! apart by the missing `format` field and refused with a pointer to the
//! editor.
use super::diagram::{
    BLOCK_ATTRIBUTES, BlockRec, DEFAULT_CONFIG, Diagram, Handles, MAX_BLOCKS, MAX_COORD, MAX_LINES,
    MAX_NAME, MAX_VALUE, PortKind, PortRef, Result, valid_position,
};
use super::library;
use super::registry::valid_model_name;
use serde_json::Value;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const FORMAT: &str = "matrust-blocksim";
pub const VERSION: u64 = 2;
pub const EXTENSION: &str = "mrsim";
pub const SLX_EXTENSION: &str = "slx";
pub const MDL_EXTENSION: &str = "mdl";
/// Extensions searched in order when loading a model by bare name.
pub const LOAD_EXTENSIONS: &[&str] = &[EXTENSION, SLX_EXTENSION, MDL_EXTENSION];
/// Upper bound on the size of a diagram file.
pub const MAX_FILE_BYTES: u64 = 64 << 20;

/// Reads at most `max_bytes` from `reader` in bounded 32 KiB chunks while
/// checking `cancel` between chunks. Never reads or allocates past `max_bytes`
/// bytes even if the underlying source grows after an initial size check.
pub fn read_bounded_reader<R: Read>(
    reader: &mut R,
    max_bytes: u64,
    initial_capacity: usize,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) {
        return Err("model file read cancelled".into());
    }
    let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    let reserve = initial_capacity.min(limit).min(4 << 20);
    if reserve > 0 {
        bytes
            .try_reserve_exact(reserve)
            .map_err(|_| "model file allocation failed".to_string())?;
    }
    let mut chunk = [0u8; 32768];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("model file read cancelled".into());
        }
        let n = match reader.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        if n == 0 {
            break;
        }
        let Some(next_len) = bytes.len().checked_add(n) else {
            return Err(format!("it exceeds its {max_bytes}-byte size limit"));
        };
        if next_len > limit {
            return Err(format!("it exceeds its {max_bytes}-byte size limit"));
        }
        bytes
            .try_reserve(n)
            .map_err(|_| "model file allocation failed".to_string())?;
        bytes.extend_from_slice(&chunk[..n]);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("model file read cancelled".into());
    }
    Ok(bytes)
}

/// Reads a regular file up to `max_bytes` in bounded chunks while checking
/// `cancel`, verifying the open file handle, size limit, and absence of
/// concurrent modification during the read.
pub fn read_bounded_bytes(path: &Path, max_bytes: u64, cancel: &AtomicBool) -> Result<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) {
        return Err("model file read cancelled".into());
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    if !before.is_file() {
        return Err("model file must be a regular file".into());
    }
    if before.len() > max_bytes {
        return Err(format!(
            "it has {} bytes; the limit is {max_bytes}",
            before.len()
        ));
    }
    let cap = usize::try_from(before.len().min(max_bytes))
        .map_err(|_| "model file exceeds memory bounds".to_string())?;
    let bytes = read_bounded_reader(&mut file, max_bytes, cap, cancel)?;
    let after = file.metadata().map_err(|e| e.to_string())?;
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || bytes.len() as u64 != before.len()
    {
        return Err("model file changed while opening; retry explicitly".into());
    }
    Ok(bytes)
}

/// Reads a regular UTF-8 text file up to `max_bytes` in bounded chunks with
/// cancellation checks and open-file verification.
pub fn read_bounded_string(path: &Path, max_bytes: u64, cancel: &AtomicBool) -> Result<String> {
    let bytes = read_bounded_bytes(path, max_bytes, cancel)?;
    String::from_utf8(bytes).map_err(|e| format!("file is not valid UTF-8 text: {e}"))
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

fn pairs(list: &[(String, String)]) -> String {
    let items: Vec<String> = list
        .iter()
        .map(|(n, v)| format!("[{}, {}]", quoted(n), quoted(v)))
        .collect();
    format!("[{}]", items.join(", "))
}

fn kind_text(kind: PortKind) -> &'static str {
    match kind {
        PortKind::Inport => "in",
        PortKind::Outport => "out",
        PortKind::State => "state",
    }
}

/// The file text of a diagram. The header fields come first.
pub fn to_json(d: &Diagram) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"format\": {},\n", quoted(FORMAT)));
    out.push_str(&format!("  \"version\": {VERSION},\n"));
    out.push_str(&format!("  \"name\": {},\n", quoted(&d.name)));
    if !d.workspace.is_empty() {
        let values: std::collections::BTreeMap<_, _> = d
            .workspace
            .iter()
            .map(|(n, a)| (n, super::workspace::encode(a)))
            .collect();
        out.push_str(&format!(
            "  \"workspace\": {},\n",
            serde_json::to_string(&values).expect("workspace contains only JSON-safe values")
        ));
    }
    out.push_str("  \"config\": {\n");
    let config: Vec<String> = d
        .config
        .iter()
        .map(|(n, v)| format!("    {}: {}", quoted(n), quoted(v)))
        .collect();
    out.push_str(&config.join(",\n"));
    out.push_str("\n  },\n  \"blocks\": [");
    for (i, b) in d.blocks.iter().enumerate() {
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        out.push_str("    {\n");
        out.push_str(&format!("      \"name\": {},\n", quoted(&b.name)));
        if !b.parent.is_empty() {
            out.push_str(&format!("      \"parent\": {},\n", quoted(&b.parent)));
        }
        out.push_str(&format!("      \"type\": {},\n", quoted(&b.block_type)));
        out.push_str(&format!("      \"mask\": {},\n", quoted(&b.mask_type)));
        out.push_str(&format!(
            "      \"position\": [{}, {}, {}, {}],\n",
            b.position[0], b.position[1], b.position[2], b.position[3]
        ));
        if matches!(b.block_type.as_str(), "ModelReference" | "M-S-Function") {
            out.push_str(&format!(
                "      \"ports\": [{}, {}],\n",
                b.ports.inport.len(),
                b.ports.outport.len()
            ));
        }
        out.push_str(&format!("      \"params\": {},\n", pairs(&b.params)));
        out.push_str(&format!("      \"attrs\": {},\n", pairs(&b.attrs)));
        if let Some(chart) = &b.chart {
            let sf_json = serde_json::to_string(chart)
                .expect("Stateflow chart contains only JSON-safe values");
            out.push_str(&format!("      \"stateflow\": {sf_json},\n"));
        }
        let mut signals = Vec::new();
        for kind in [PortKind::Outport, PortKind::State] {
            for (k, handle) in b.ports.of(kind).iter().enumerate() {
                if let Some((_, props)) = b.ports.signals.iter().find(|(h, _)| h == handle) {
                    signals.push(format!(
                        "{{\"kind\": {}, \"port\": {}, \"name\": {}, \"logged\": {}}}",
                        quoted(kind_text(kind)),
                        k + 1,
                        quoted(&props.name),
                        props.logged
                    ));
                }
            }
        }
        out.push_str(&format!("      \"signals\": [{}]\n", signals.join(", ")));
        out.push_str("    }");
    }
    out.push_str(if d.blocks.is_empty() {
        "],\n"
    } else {
        "\n  ],\n"
    });
    out.push_str("  \"lines\": [");
    for (i, line) in d.lines.iter().enumerate() {
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        let dsts: Vec<String> = line
            .dsts
            .iter()
            .map(|p| format!("{{\"block\": {}, \"port\": {}}}", p.block, p.port))
            .collect();
        out.push_str(&format!(
            "    {{\"src\": {{\"block\": {}, \"port\": {}, \"kind\": {}}}, \"dst\": [{}]}}",
            line.src.block,
            line.src.port,
            quoted(kind_text(line.src.kind)),
            dsts.join(", ")
        ));
    }
    out.push_str(if d.lines.is_empty() { "]\n" } else { "\n  ]\n" });
    out.push_str("}\n");
    out
}

fn text<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{what} has no text field \"{key}\""))
}

fn list<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a [Value]> {
    match v.get(key) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("\"{key}\" of {what} is not a list")),
    }
}

fn index(v: &Value, key: &str, what: &str) -> Result<usize> {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("{what} has no whole number \"{key}\""))
}

/// (name, value) pairs written by [`pairs`].
fn read_pairs<'a>(v: &'a Value, key: &str, what: &str) -> Result<Vec<(&'a str, &'a str)>> {
    list(v, key, what)?
        .iter()
        .map(|item| match item.as_array().map(Vec::as_slice) {
            Some([Value::String(n), Value::String(v)]) => Ok((n.as_str(), v.as_str())),
            _ => Err(format!(
                "\"{key}\" of {what} must hold [name, value] text pairs"
            )),
        })
        .collect()
}

/// The diagram a file text describes, with new handles; not dirty.
pub fn from_json(source: &str, handles: &mut Handles) -> Result<Diagram> {
    if source.len() as u64 > MAX_FILE_BYTES {
        return Err("Model file exceeds its 64 MiB size limit.".into());
    }
    let root: Value =
        serde_json::from_str(source).map_err(|e| format!("it is not valid JSON ({e})"))?;
    if !root.is_object() {
        return Err("it does not hold a model".into());
    }
    match root.get("format").and_then(Value::as_str) {
        Some(FORMAT) => {}
        Some(other) => return Err(format!("its format is \"{other}\", not \"{FORMAT}\"")),
        None if root.get("nodes").is_some() || root.get("sample_time").is_some() => {
            return Err("it was saved by the desktop Model editor; open it there".into());
        }
        None => return Err(format!("it has no \"format\": \"{FORMAT}\" header")),
    }
    match root.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(v) if v > VERSION => {
            return Err(format!(
                "it has format version {v}; this program reads version {VERSION}"
            ));
        }
        _ => return Err(format!("its format version is not {VERSION}")),
    }
    let name = text(&root, "name", "the model")?;
    if !valid_model_name(name) {
        return Err(format!("'{name}' is not a valid model name"));
    }
    let mut d = Diagram::new(name, handles.next());
    if let Some(config) = root.get("config") {
        let config = config
            .as_object()
            .ok_or("\"config\" of the model is not an object")?;
        for (key, value) in config {
            let value = value
                .as_str()
                .ok_or_else(|| format!("the model parameter \"{key}\" is not text"))?;
            if !DEFAULT_CONFIG.iter().any(|(n, _)| n == key) {
                return Err(format!("it has an unknown model parameter \"{key}\""));
            }
            d.set_config(key, value)?;
        }
    }
    let blocks = list(&root, "blocks", "the model")?;
    if blocks.len() > MAX_BLOCKS {
        return Err(format!("it has more than {MAX_BLOCKS} blocks"));
    }
    let mut pending_signals = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let what = format!("block {}", i + 1);
        let block_name = text(b, "name", &what)?;
        let what = format!("block '{block_name}'");
        let parent = match b.get("parent") {
            None => "",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(format!("{what} has a non-text \"parent\" field")),
        };
        let kind = text(b, "type", &what)?;
        let mask = b.get("mask").and_then(Value::as_str).unwrap_or("");
        let row = library::row_for(kind, mask).ok_or_else(|| {
            format!(
                "{what} has the type '{}', which is not in the block library",
                if mask.is_empty() { kind } else { mask }
            )
        })?;
        let mut rec = BlockRec::from_library(row, block_name);
        rec.parent = parent.to_string();
        for (param, value) in read_pairs(b, "params", &what)? {
            let k = rec
                .param_index(param)
                .ok_or_else(|| format!("{what} ({kind}) has no parameter '{param}'"))?;
            rec.params[k].1 = value.to_string();
        }
        for (attr, value) in read_pairs(b, "attrs", &what)? {
            let k = rec
                .attr_index(attr)
                .ok_or_else(|| format!("{what} has no property '{attr}'"))?;
            rec.attrs[k].1 = value.to_string();
        }
        if let Some(position) = b.get("position") {
            let p: Vec<f64> = position
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default();
            match p.as_slice() {
                &[l, t, r, bottom] if valid_position([l, t, r, bottom]) => {
                    rec.position = [l, t, r, bottom];
                }
                _ => return Err(format!("the position of {what} is not four numbers")),
            }
        }
        if let Some(sf_val) = b.get("stateflow") {
            if !rec.is_stateflow_chart() {
                return Err(format!(
                    "{what} has a \"stateflow\" field but is not a Chart block"
                ));
            }
            let mut chart: super::stateflow::model::ChartModel =
                serde_json::from_value(sf_val.clone())
                    .map_err(|e| format!("invalid Stateflow chart in {what}: {e}"))?;
            chart.name = block_name.to_string();
            chart.repair_next_id();
            chart.renumber_ports();
            chart
                .validate()
                .map_err(|e| format!("invalid Stateflow chart in {what}: {e}"))?;
            rec.chart = Some(Box::new(chart));
        } else if let Some(chart) = &mut rec.chart {
            for (param, value) in &rec.params {
                super::diagram::sync_chart_param(chart, param, value, &what)?;
            }
        }
        // Port numbers are kept as saved (insert_block numbers anew).
        let port = rec.param("Port").map(str::to_string);
        let at = d.insert_block(rec, handles)?;
        if let (Some(port), Some(k)) = (port, d.blocks[at].param_index("Port")) {
            d.blocks[at].params[k].1 = port;
        }
        if matches!(
            d.blocks[at].block_type.as_str(),
            "ModelReference" | "M-S-Function"
        ) && let Some(ports_val) = b.get("ports")
        {
            let p: Vec<usize> = ports_val
                .as_array()
                .and_then(|a| {
                    a.iter()
                        .map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()))
                        .collect()
                })
                .ok_or_else(|| format!("the ports of {what} must be two whole numbers"))?;
            match p.as_slice() {
                &[nin, nout] if nin <= library::MAX_PORTS && nout <= library::MAX_PORTS => {
                    d.set_block_port_counts(
                        at,
                        library::PortCounts {
                            inputs: nin,
                            outputs: nout,
                            state: 0,
                        },
                        handles,
                    );
                }
                _ => return Err(format!("the ports of {what} must be two whole numbers")),
            }
        }
        let signals = list(b, "signals", &what)?;
        if !signals.is_empty() {
            pending_signals.push((at, what, signals));
        }
    }
    for (at, what, signals) in pending_signals {
        for s in signals {
            let kind = match text(s, "kind", "a signal")? {
                "out" => PortKind::Outport,
                "state" => PortKind::State,
                other => return Err(format!("{what} has a signal on a '{other}' port")),
            };
            let port = PortRef {
                block: at,
                port: index(s, "port", "a signal")?,
                kind,
            };
            let signal_name = s.get("name").and_then(Value::as_str).unwrap_or("");
            let logged = s.get("logged").and_then(Value::as_bool).unwrap_or(false);
            d.set_signal(port, |p| {
                p.name = signal_name.to_string();
                p.logged = logged;
            })?;
        }
    }
    let lines = list(&root, "lines", "the model")?;
    if lines.len() > MAX_LINES {
        return Err(format!("it has more than {MAX_LINES} lines"));
    }
    let n = d.blocks.len();
    let block = |v: &Value| -> Result<usize> {
        let b = index(v, "block", "a line end")?;
        if b < n {
            Ok(b)
        } else {
            Err(format!(
                "a line names block {b}, but the model has {n} blocks"
            ))
        }
    };
    for line in lines {
        let src = line.get("src").ok_or("a line has no \"src\"")?;
        let kind = match src.get("kind").and_then(Value::as_str).unwrap_or("out") {
            "out" => PortKind::Outport,
            "state" => PortKind::State,
            other => return Err(format!("a line starts at a '{other}' port")),
        };
        let from = PortRef {
            block: block(src)?,
            port: index(src, "port", "a line end")?,
            kind,
        };
        for dst in list(line, "dst", "a line")? {
            let to = PortRef {
                block: block(dst)?,
                port: index(dst, "port", "a line end")?,
                kind: PortKind::Inport,
            };
            d.connect(from, to, handles)?;
        }
    }
    if let Some(values) = root.get("workspace") {
        let values: std::collections::BTreeMap<String, super::workspace::StoredArray> =
            serde_json::from_value(values.clone())
                .map_err(|e| format!("Invalid model workspace: {e}"))?;
        if values.len() > super::workspace::MAX_VARIABLES {
            return Err("Model workspace has too many variables.".into());
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        for (name, value) in values {
            d.workspace
                .insert(name, super::workspace::decode(value, &cancel)?);
        }
        super::workspace::validate(&d.workspace, super::workspace::MAX_BYTES)?;
    }
    d.dirty = false;
    Ok(d)
}

/// `path` with the default diagram extension when it has none; `.mrsim` and
/// `.slx` are accepted, other extensions are refused.
pub fn with_extension(path: &Path) -> Result<PathBuf> {
    match path.extension().and_then(|e| e.to_str()) {
        None => Ok(path.with_extension(EXTENSION)),
        Some(e) if e.eq_ignore_ascii_case(EXTENSION) || e.eq_ignore_ascii_case(SLX_EXTENSION) => {
            Ok(path.to_path_buf())
        }
        Some(e) if e.eq_ignore_ascii_case(MDL_EXTENSION) => Err(format!(
            "models are saved as .{EXTENSION} or .{SLX_EXTENSION} files; '.{MDL_EXTENSION}' is import-only."
        )),
        Some(e) => Err(format!(
            "models are saved as .{EXTENSION} or .{SLX_EXTENSION} files; '.{e}' files ({}) cannot be written or read.",
            path.display()
        )),
    }
}

/// `path` validated for loading: accepts every extension in [`LOAD_EXTENSIONS`]
/// (adding the default extension when none is present).
pub fn with_load_extension(path: &Path) -> Result<PathBuf> {
    match path.extension().and_then(|e| e.to_str()) {
        None => Ok(path.with_extension(EXTENSION)),
        Some(e)
            if LOAD_EXTENSIONS
                .iter()
                .any(|ext| e.eq_ignore_ascii_case(ext)) =>
        {
            Ok(path.to_path_buf())
        }
        Some(e) => {
            let list = LOAD_EXTENSIONS
                .iter()
                .map(|ext| format!(".{ext}"))
                .collect::<Vec<_>>()
                .join(" or ");
            Err(format!(
                "models are loaded from {list} files; '.{e}' files ({}) cannot be read.",
                path.display()
            ))
        }
    }
}

/// Validates that `d` satisfies every storage invariant enforced by [`from_json`]
/// before committing a file to disk.
pub fn validate_for_save(d: &Diagram) -> Result<()> {
    if !valid_model_name(&d.name) {
        return Err(format!("Cannot save '{}': not a valid model name.", d.name));
    }
    if d.blocks.len() > MAX_BLOCKS {
        return Err(format!(
            "Cannot save '{}': it has more than {MAX_BLOCKS} blocks.",
            d.name
        ));
    }
    if d.lines.len() > MAX_LINES {
        return Err(format!(
            "Cannot save '{}': it has more than {MAX_LINES} lines.",
            d.name
        ));
    }
    for (key, value) in &d.config {
        if !DEFAULT_CONFIG.iter().any(|(n, _)| n == key) {
            return Err(format!(
                "Cannot save '{}': unknown model parameter \"{key}\".",
                d.name
            ));
        }
        if value.len() > MAX_VALUE {
            return Err(format!(
                "Cannot save '{}': parameter '{key}' exceeds {MAX_VALUE} bytes.",
                d.name
            ));
        }
    }
    let mut seen_names = std::collections::HashSet::with_capacity(d.blocks.len());
    let mut seen_subsystems = std::collections::HashSet::new();
    for (i, b) in d.blocks.iter().enumerate() {
        if b.name.is_empty() || b.name.len() > MAX_NAME {
            return Err(format!(
                "Cannot save '{}': block #{} has an invalid name length.",
                d.name,
                i + 1
            ));
        }
        if !seen_names.insert((b.parent.as_str(), b.name.as_str())) {
            return Err(format!(
                "Cannot save '{}': duplicate block '{}' in '{}'.",
                d.name, b.name, b.parent
            ));
        }
        if !b.parent.is_empty() && !seen_subsystems.contains(&b.parent) {
            return Err(format!(
                "Cannot save '{}': block '{}' references missing parent subsystem '{}'.",
                d.name, b.name, b.parent
            ));
        }
        let row = library::row_for(&b.block_type, &b.mask_type).ok_or_else(|| {
            format!(
                "Cannot save '{}': block '{}' has unknown type '{}'.",
                d.name,
                b.name,
                if b.mask_type.is_empty() {
                    &b.block_type
                } else {
                    &b.mask_type
                }
            )
        })?;
        if !valid_position(b.position) {
            return Err(format!(
                "Cannot save '{}': block '{}' has an out-of-range position {:?} (coordinates must be finite and within +-{MAX_COORD}).",
                d.name, b.name, b.position
            ));
        }
        b.counts().map_err(|e| {
            format!(
                "Cannot save '{}': block '{}' has invalid port parameters ({e}).",
                d.name, b.name
            )
        })?;
        for (k, v) in &b.params {
            if !row.params.iter().any(|(rk, _)| rk.eq_ignore_ascii_case(k)) {
                return Err(format!(
                    "Cannot save '{}': block '{}' has unknown parameter '{k}'.",
                    d.name, b.name
                ));
            }
            if v.len() > MAX_VALUE {
                return Err(format!(
                    "Cannot save '{}': parameter '{k}' of block '{}' exceeds {MAX_VALUE} bytes.",
                    d.name, b.name
                ));
            }
        }
        for (k, v) in &b.attrs {
            if !BLOCK_ATTRIBUTES
                .iter()
                .any(|(ak, _)| ak.eq_ignore_ascii_case(k))
            {
                return Err(format!(
                    "Cannot save '{}': block '{}' has unknown property '{k}'.",
                    d.name, b.name
                ));
            }
            if v.len() > MAX_VALUE {
                return Err(format!(
                    "Cannot save '{}': property '{k}' of block '{}' exceeds {MAX_VALUE} bytes.",
                    d.name, b.name
                ));
            }
        }
        for (_, props) in &b.ports.signals {
            if props.name.len() > MAX_NAME {
                return Err(format!(
                    "Cannot save '{}': signal name on block '{}' exceeds {MAX_NAME} bytes.",
                    d.name, b.name
                ));
            }
        }
        if b.block_type == "SubSystem" && b.mask_type.is_empty() {
            seen_subsystems.insert(d.inner_path(i));
        }
    }
    let n_blocks = d.blocks.len();
    for line in &d.lines {
        if line.src.block >= n_blocks || line.src.kind == PortKind::Inport {
            return Err(format!(
                "Cannot save '{}': a line has an invalid source port.",
                d.name
            ));
        }
        let src_n = d.blocks[line.src.block].ports.of(line.src.kind).len();
        if line.src.port == 0 || line.src.port > src_n {
            return Err(format!(
                "Cannot save '{}': a line references out-of-range source port {}.",
                d.name, line.src.port
            ));
        }
        for dst in &line.dsts {
            if dst.block >= n_blocks || dst.kind != PortKind::Inport {
                return Err(format!(
                    "Cannot save '{}': a line has an invalid destination port.",
                    d.name
                ));
            }
            let dst_n = d.blocks[dst.block].ports.inport.len();
            if dst.port == 0 || dst.port > dst_n {
                return Err(format!(
                    "Cannot save '{}': a line references out-of-range destination port {}.",
                    d.name, dst.port
                ));
            }
        }
    }
    Ok(())
}

/// Writes `d` to `path` (through a temporary file beside it).
pub fn save(d: &Diagram, path: &Path) -> Result<()> {
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        if e.eq_ignore_ascii_case(SLX_EXTENSION) {
            return super::slx::save_file(d, path);
        }
        if e.eq_ignore_ascii_case(MDL_EXTENSION) {
            return Err(format!(
                "models are saved as .{EXTENSION} or .{SLX_EXTENSION} files; '.{MDL_EXTENSION}' is import-only."
            ));
        }
    }
    let failed =
        |e: std::io::Error| format!("Cannot save '{}' to {}: {e}.", d.name, path.display());
    validate_for_save(d)?;
    super::workspace::validate(&d.workspace, super::workspace::MAX_BYTES)?;
    let source = to_json(d);
    if source.len() as u64 > MAX_FILE_BYTES {
        return Err("Model file exceeds its 64 MiB size limit.".into());
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    std::fs::write(&partial, source).map_err(failed)?;
    std::fs::rename(&partial, path).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        failed(e)
    })
}

/// Reads the diagram file at `path` (`.slx`, `.mdl`, or `.mrsim`), respecting `cancel`.
pub fn load_with_cancel(
    path: &Path,
    handles: &mut Handles,
    cancel: &AtomicBool,
) -> Result<Diagram> {
    let failed = |why: String| format!("Cannot load the model file {}: {why}.", path.display());
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        if e.eq_ignore_ascii_case(SLX_EXTENSION) {
            return super::slx::load_file(path, handles, cancel).map_err(failed);
        }
        if e.eq_ignore_ascii_case(MDL_EXTENSION) {
            return super::mdl::load_file(path, handles, cancel).map_err(failed);
        }
    }
    let source = read_bounded_string(path, MAX_FILE_BYTES, cancel).map_err(failed)?;
    let mut d = from_json(&source, handles).map_err(failed)?;
    d.file = Some(path.to_path_buf());
    Ok(d)
}

/// Reads the diagram file at `path`.
pub fn load(path: &Path, handles: &mut Handles) -> Result<Diagram> {
    let cancel = AtomicBool::new(false);
    load_with_cancel(path, handles, &cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksim::diagram::SignalProps;

    fn sample() -> (Diagram, Handles) {
        let mut h = Handles::default();
        let mut d = Diagram::new("m", h.next());
        let add = |d: &mut Diagram, h: &mut Handles, path: &str, name: &str| {
            let row = library::lookup(path).unwrap();
            d.insert_block(BlockRec::from_library(row, name), h)
                .unwrap()
        };
        let c = add(&mut d, &mut h, "simulink/Sources/Constant", "C \"x\"");
        let i = add(&mut d, &mut h, "simulink/Continuous/Integrator", "I");
        let o = add(&mut d, &mut h, "simulink/Sinks/Out1", "Out1");
        let o2 = add(&mut d, &mut h, "simulink/Sinks/Out1", "Out2");
        d.set_block_param(c, "Value", "2*K", &mut h).unwrap();
        d.set_block_param(i, "ShowStatePort", "on", &mut h).unwrap();
        d.set_position(c, [10., 20.5, 40., 50.]);
        d.set_config("StopTime", "3").unwrap();
        let p = |block, port, kind| PortRef { block, port, kind };
        d.connect(
            p(c, 1, PortKind::Outport),
            p(i, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();
        d.connect(
            p(i, 1, PortKind::Outport),
            p(o, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();
        d.connect(p(i, 1, PortKind::State), p(o2, 1, PortKind::Inport), &mut h)
            .unwrap();
        d.set_signal(p(i, 1, PortKind::Outport), |s| {
            *s = SignalProps {
                name: "x".into(),
                logged: true,
            }
        })
        .unwrap();
        (d, h)
    }

    /// Everything but the handles.
    fn shape(d: &Diagram) -> impl PartialEq + std::fmt::Debug {
        let blocks: Vec<_> = d
            .blocks
            .iter()
            .map(|b| {
                (
                    b.name.clone(),
                    b.block_type.clone(),
                    b.params.clone(),
                    b.attrs.clone(),
                    b.position,
                    [
                        b.ports.inport.len(),
                        b.ports.outport.len(),
                        b.ports.state.len(),
                    ],
                )
            })
            .collect();
        let lines: Vec<_> = d
            .lines
            .iter()
            .map(|l| (l.src, l.dsts.clone(), d.signal(l.src)))
            .collect();
        (d.name.clone(), d.config.clone(), blocks, lines)
    }

    #[test]
    fn a_diagram_reads_back_as_written() {
        let (d, _) = sample();
        let saved = to_json(&d);
        assert!(
            saved.starts_with("{\n  \"format\": \"matrust-blocksim\",\n  \"version\": 2,\n"),
            "{saved}"
        );
        let mut h = Handles::default();
        let back = from_json(&saved, &mut h).unwrap();
        assert_eq!(format!("{:?}", shape(&back)), format!("{:?}", shape(&d)));
        assert!(!back.dirty);
        // Writing the loaded diagram gives the same text.
        assert_eq!(to_json(&back), saved);
        // An empty model too.
        let empty = Diagram::new("e", 1.);
        let back = from_json(&to_json(&empty), &mut h).unwrap();
        assert!(back.blocks.is_empty() && back.lines.is_empty());
    }

    #[test]
    fn other_files_are_refused_by_name() {
        let mut h = Handles::default();
        // The desktop Model editor's document (crate::simulation).
        let old = r#"{"version":1,"sample_time":0.001,"steps":10,"nodes":[]}"#;
        let e = from_json(old, &mut h).unwrap_err();
        assert_eq!(e, "it was saved by the desktop Model editor; open it there");
        let e = from_json("[1, 2]", &mut h).unwrap_err();
        assert!(e.contains("does not hold a model"), "{e}");
        let e = from_json("{\"a\": 1}", &mut h).unwrap_err();
        assert!(e.contains("header"), "{e}");
        let e = from_json(
            "{\"format\": \"matrust-blocksim\", \"version\": 3, \"name\": \"m\"}",
            &mut h,
        )
        .unwrap_err();
        assert!(e.contains("version 3"), "{e}");
        let e = from_json("{", &mut h).unwrap_err();
        assert!(e.contains("not valid JSON"), "{e}");
        let unknown = "{\"format\": \"matrust-blocksim\", \"version\": 2, \"name\": \"m\", \"blocks\": [{\"name\": \"b\", \"type\": \"Warp\"}]}";
        let e = from_json(unknown, &mut h).unwrap_err();
        assert!(e.contains("'Warp'") && e.contains("library"), "{e}");
        let line = "{\"format\": \"matrust-blocksim\", \"version\": 2, \"name\": \"m\", \"lines\": [{\"src\": {\"block\": 4, \"port\": 1}, \"dst\": []}]}";
        let e = from_json(line, &mut h).unwrap_err();
        assert!(e.contains("block 4"), "{e}");
        assert!(with_extension(Path::new("a/m.foo")).is_err());
        assert_eq!(
            with_extension(Path::new("a/m.slx")).unwrap(),
            Path::new("a/m.slx")
        );
        assert_eq!(
            with_extension(Path::new("a/m")).unwrap(),
            Path::new("a/m.mrsim")
        );
    }

    #[test]
    fn subsystem_contents_round_trip_through_save_and_load() {
        let mut h = Handles::default();
        let mut d = Diagram::new("sub_m", h.next());
        let sub_row = library::lookup("simulink/Ports & Subsystems/Subsystem").unwrap();
        let in_row = library::lookup("simulink/Ports & Subsystems/In1").unwrap();
        let out_row = library::lookup("simulink/Ports & Subsystems/Out1").unwrap();
        let gain_row = library::lookup("simulink/Math Operations/Gain").unwrap();
        let c_row = library::lookup("simulink/Sources/Constant").unwrap();
        let s_row = library::lookup("simulink/Sinks/Scope").unwrap();

        let c = d
            .insert_block(BlockRec::from_library(c_row, "C"), &mut h)
            .unwrap();
        let sub = d
            .insert_block(BlockRec::from_library(sub_row, "Stage"), &mut h)
            .unwrap();
        let mut in1 = BlockRec::from_library(in_row, "In1");
        in1.parent = "Stage".into();
        let in_i = d.insert_block(in1, &mut h).unwrap();
        let mut g = BlockRec::from_library(gain_row, "G");
        g.parent = "Stage".into();
        let g_i = d.insert_block(g, &mut h).unwrap();
        d.set_block_param(g_i, "Gain", "3.5", &mut h).unwrap();
        let mut out1 = BlockRec::from_library(out_row, "Out1");
        out1.parent = "Stage".into();
        let out_i = d.insert_block(out1, &mut h).unwrap();
        let scope = d
            .insert_block(BlockRec::from_library(s_row, "S"), &mut h)
            .unwrap();

        let p = |block, port, kind| PortRef { block, port, kind };
        d.connect(
            p(in_i, 1, PortKind::Outport),
            p(g_i, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();
        d.connect(
            p(g_i, 1, PortKind::Outport),
            p(out_i, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();
        d.connect(
            p(c, 1, PortKind::Outport),
            p(sub, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();
        d.connect(
            p(sub, 1, PortKind::Outport),
            p(scope, 1, PortKind::Inport),
            &mut h,
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub_m.mrsim");
        save(&d, &path).unwrap();
        let mut h2 = Handles::default();
        let back = load(&path, &mut h2).unwrap();
        assert_eq!(back.blocks.len(), d.blocks.len());
        assert_eq!(back.lines.len(), d.lines.len());
        let g_back = back.block_in("Stage", "G").unwrap();
        assert_eq!(back.blocks[g_back].param("Gain"), Some("3.5"));
    }
}
