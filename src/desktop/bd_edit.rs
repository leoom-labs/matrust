//! Block Diagram editing statements (stage 3 b2): builds properly quoted
//! MATLAB calls (`set_param`, `add_line`, `delete_line`, `delete_block`,
//! `add_block`, `save_system`) and their undo inverses so desktop edits and
//! Command Window edits share one engine code path.
use super::bd_restore::{self, BlockContent};
use matrust::blocksim::diagram::{
    BLOCK_ATTRIBUTES, BlockRec, Diagram, PortKind, PortRef, SignalProps, escape_name,
};
use matrust::blocksim::library::LibBlock;
use std::collections::{BTreeMap, BTreeSet};

/// Grid spacing in model pixels (4/8 px grid).
pub const GRID: f64 = 8.0;

/// Default `[width, height]` in model pixels for a newly placed library block.
pub const DEFAULT_BLOCK_SIZE: [f64; 2] = [64.0, 40.0];

/// Position coordinate bound accepted by `set_param(..., 'Position', ...)`.
const MAX_COORD: f64 = 32_767.0;

/// One edit action: MATLAB statements to run and their inverse for Undo.
#[derive(Clone, Debug, PartialEq)]
pub struct EditPlan {
    pub model: String,
    pub forward: Vec<String>,
    /// Inverse MATLAB statements; empty for non-undoable actions (save).
    pub undo: Vec<String>,
    pub label: String,
    pub is_save: bool,
    /// When an edit adds a new block, `(parent, expected_name)` so the view
    /// selects it when the snapshot arrives.
    pub select_added: Option<(String, String)>,
}

/// Snaps one coordinate to the [`GRID`] spacing, clamped inside Simulink's
/// `[-32767, 32767]` position bounds.
pub fn snap(v: f64) -> f64 {
    let s = (v / GRID).round() * GRID;
    let clamped = s.clamp(-MAX_COORD, MAX_COORD);
    if clamped == 0.0 { 0.0 } else { clamped }
}

/// Moves a block rectangle `[left, top, right, bottom]` by `delta`, snapping
/// its top-left corner to the [`GRID`] while preserving its width and height.
pub fn snapped_moved_position(start: [f64; 4], delta: [f64; 2]) -> [f64; 4] {
    let w = (start[2] - start[0]).abs().max(8.0);
    let h = (start[3] - start[1]).abs().max(8.0);
    let mut l = snap(start[0] + delta[0]);
    let mut t = snap(start[1] + delta[1]);
    if l + w > MAX_COORD {
        l = ((MAX_COORD - w) / GRID).floor() * GRID;
    }
    if t + h > MAX_COORD {
        t = ((MAX_COORD - h) / GRID).floor() * GRID;
    }
    [l, t, l + w, t + h]
}

/// Computes a grid-snapped `[left, top, right, bottom]` rectangle of
/// [`DEFAULT_BLOCK_SIZE`] centred as closely as possible on `center`.
pub fn snapped_position_at(center: [f64; 2]) -> [f64; 4] {
    let [w, h] = DEFAULT_BLOCK_SIZE;
    let mut l = snap(center[0] - w / 2.0);
    let mut t = snap(center[1] - h / 2.0);
    if l + w > MAX_COORD {
        l = ((MAX_COORD - w) / GRID).floor() * GRID;
    }
    if t + h > MAX_COORD {
        t = ((MAX_COORD - h) / GRID).floor() * GRID;
    }
    [l, t, l + w, t + h]
}

/// Formats `s` as a MATLAB char-vector expression, escaping `'` as `''` and
/// encoding newlines/control characters via `char(N)` concatenation so any
/// string survives MATLAB parsing verbatim.
pub fn matlab_char(s: &str) -> String {
    let needs_concat = s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f);
    if !needs_concat {
        return format!("'{}'", s.replace('\'', "''"));
    }
    let mut parts = Vec::new();
    let mut run = String::new();
    let flush = |run: &mut String, parts: &mut Vec<String>| {
        if !run.is_empty() {
            parts.push(format!("'{}'", run.replace('\'', "''")));
            run.clear();
        }
    };
    for c in s.chars() {
        let code = c as u32;
        if code < 0x20 || code == 0x7f {
            flush(&mut run, &mut parts);
            parts.push(format!("char({code})"));
        } else {
            run.push(c);
        }
    }
    flush(&mut run, &mut parts);
    if parts.len() == 1 {
        parts.pop().unwrap()
    } else {
        format!("[{}]", parts.join(", "))
    }
}

/// The statements of `plan` for the same model under a new name, as Save As
/// gives it one: model names and block paths stand first in every call, and
/// second in `add_block`.
pub fn rename_model_in_plan(plan: &mut EditPlan, old: &str, new: &str) {
    if plan.model != old {
        return;
    }
    plan.model = new.to_string();
    for statement in plan.forward.iter_mut().chain(&mut plan.undo) {
        // Steps that are no MATLAB statement do not name the model.
        if statement.starts_with('\0') {
            continue;
        }
        let copies = statement.starts_with("add_block(");
        for before in ["(", "([", ", ", ", ["] {
            if before.starts_with(',') && !copies {
                continue;
            }
            for after in ["/", "'"] {
                *statement = statement.replace(
                    &format!("{before}'{old}{after}"),
                    &format!("{before}'{new}{after}"),
                );
            }
        }
    }
}

/// Full path of the system whose children have `parent` (`""` at root, else
/// already path-escaped subsystem path).
pub fn system_path(model: &str, parent: &str) -> String {
    if parent.is_empty() {
        model.to_string()
    } else {
        format!("{model}/{parent}")
    }
}

/// Full Simulink path of a block in `model` under `parent` (with `/` inside
/// `name` escaped as `//`).
pub fn block_path(model: &str, parent: &str, name: &str) -> String {
    format!("{}/{}", system_path(model, parent), escape_name(name))
}

/// Port spec for `add_line` / `delete_line`: `'Block/1'` (or `'Block/State'`),
/// with `/` inside `block_name` doubled to `//`.
pub fn port_spec(block_name: &str, kind: PortKind, port: usize) -> String {
    let escaped = escape_name(block_name);
    match kind {
        PortKind::State => format!("{escaped}/State"),
        PortKind::Inport | PortKind::Outport => format!("{escaped}/{port}"),
    }
}

fn format_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        let n = if v == 0.0 { 0.0 } else { v };
        format!("{}", n as i64)
    } else {
        format!("{v}")
    }
}

fn format_position(p: [f64; 4]) -> String {
    format!(
        "[{} {} {} {}]",
        format_num(p[0]),
        format_num(p[1]),
        format_num(p[2]),
        format_num(p[3])
    )
}

/// Plan moving one or more blocks to new (already snapped) positions.
pub fn plan_move(d: &Diagram, moves: &[(usize, [f64; 4])]) -> Option<EditPlan> {
    let mut forward = Vec::new();
    let mut undo = Vec::new();
    for &(idx, new_pos) in moves {
        let b = d.blocks.get(idx)?;
        if b.position == new_pos {
            continue;
        }
        let path = matlab_char(&d.block_path(idx));
        forward.push(format!(
            "set_param({path}, 'Position', {});",
            format_position(new_pos)
        ));
        undo.push(format!(
            "set_param({path}, 'Position', {});",
            format_position(b.position)
        ));
    }
    if forward.is_empty() {
        return None;
    }
    Some(EditPlan {
        model: d.name.clone(),
        forward,
        undo,
        label: "Move".into(),
        is_save: false,
        select_added: None,
    })
}

/// Plan adding a library block into `parent` at the (already snapped)
/// `position`, using the engine's unique-name rule (`name`, `name1`, ...).
pub fn plan_add_block(d: &Diagram, parent: &str, lib: &LibBlock, position: [f64; 4]) -> EditPlan {
    let unique_name = d.unique_name_in(parent, lib.name);
    let dest = block_path(&d.name, parent, &unique_name);
    let src_q = matlab_char(&lib.path());
    let dest_q = matlab_char(&dest);
    EditPlan {
        model: d.name.clone(),
        forward: vec![format!(
            "add_block({src_q}, {dest_q}, 'MakeNameUnique', 'on', 'Position', {});",
            format_position(position)
        )],
        undo: vec![format!("delete_block({dest_q});")],
        label: format!("Add {}", lib.name),
        is_save: false,
        select_added: Some((parent.to_string(), unique_name)),
    }
}

/// Plan connecting `src` to `dst` (works for both a fresh line and branching
/// from an existing signal line).
pub fn plan_connect(d: &Diagram, src: PortRef, dst: PortRef) -> Option<EditPlan> {
    let sb = d.blocks.get(src.block)?;
    let db = d.blocks.get(dst.block)?;
    if sb.parent != db.parent {
        return None;
    }
    let sys = matlab_char(&system_path(&d.name, &sb.parent));
    let s = matlab_char(&port_spec(&sb.name, src.kind, src.port));
    let t = matlab_char(&port_spec(&db.name, dst.kind, dst.port));
    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!("add_line({sys}, {s}, {t});")],
        undo: vec![format!("delete_line({sys}, {s}, {t});")],
        label: "Connect".into(),
        is_save: false,
        select_added: None,
    })
}

/// Plan renaming block `idx` to `new_name`. Returns `None` only if the name is
/// unchanged; empty or duplicate names are still emitted so the engine reports
/// its own error inline.
pub fn plan_rename(d: &Diagram, idx: usize, new_name: &str) -> Option<EditPlan> {
    let b = d.blocks.get(idx)?;
    if b.name == new_name {
        return None;
    }
    let old_path = matlab_char(&d.block_path(idx));
    let new_path = matlab_char(&block_path(&d.name, &b.parent, new_name));
    let old_val = matlab_char(&b.name);
    let new_val = matlab_char(new_name);
    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!("set_param({old_path}, 'Name', {new_val});")],
        undo: vec![format!("set_param({new_path}, 'Name', {old_val});")],
        label: "Rename".into(),
        is_save: false,
        select_added: None,
    })
}

fn is_unmasked_subsystem(b: &BlockRec) -> bool {
    b.block_type == "SubSystem" && b.mask_type.is_empty()
}

fn path_below(path: &str, below: &str) -> bool {
    let Some(rest) = path.strip_prefix(below) else {
        return false;
    };
    let run = 1 + rest.bytes().take_while(|&c| c == b'/').count();
    run % 2 == 1
}

/// Depth of a block's parent path (0 at root, 1 inside a top-level subsystem).
fn parent_depth(parent: &str) -> usize {
    if parent.is_empty() {
        return 0;
    }
    let mut depth = 1;
    let mut chars = parent.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' {
            if chars.peek() == Some(&'/') {
                chars.next();
            } else {
                depth += 1;
            }
        }
    }
    depth
}

fn collect_blocks_with_descendants(
    d: &Diagram,
    blocks: &[usize],
) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let mut top_blocks: BTreeSet<usize> = blocks
        .iter()
        .copied()
        .filter(|&i| i < d.blocks.len())
        .collect();
    let mut all_blocks = top_blocks.clone();
    for &i in &top_blocks {
        if is_unmasked_subsystem(&d.blocks[i]) {
            let inner = d.inner_path(i);
            let below = format!("{inner}/");
            for (c, b) in d.blocks.iter().enumerate() {
                if b.parent == inner || path_below(&b.parent, &below) {
                    all_blocks.insert(c);
                }
            }
        }
    }
    top_blocks.retain(|&i| {
        !all_blocks.iter().any(|&anc| {
            anc != i && is_unmasked_subsystem(&d.blocks[anc]) && {
                let inner = d.inner_path(anc);
                let below = format!("{inner}/");
                d.blocks[i].parent == inner || path_below(&d.blocks[i].parent, &below)
            }
        })
    });
    (top_blocks, all_blocks)
}

/// Captures non-default output and state signal properties on `b`, keyed by
/// `(kind, 1-based port)`.
pub fn capture_block_signals(b: &BlockRec) -> Vec<(PortKind, usize, SignalProps)> {
    let mut out = Vec::new();
    for kind in [PortKind::Outport, PortKind::State] {
        for (k, handle) in b.ports.of(kind).iter().enumerate() {
            if let Some((_, props)) = b.ports.signals.iter().find(|(h, _)| h == handle)
                && *props != SignalProps::default()
            {
                out.push((kind, k + 1, props.clone()));
            }
        }
    }
    out
}

/// Emits a `set_param(get_param(block, 'PortHandles').Outport(k), ...)`
/// statement restoring `props` (`Name` and/or `DataLogging`) on `(kind, port)`.
pub fn restore_signal_stmt(
    block_path: &str,
    kind: PortKind,
    port: usize,
    props: &SignalProps,
) -> Option<String> {
    let field = match kind {
        PortKind::Outport => "Outport",
        PortKind::State => "State",
        PortKind::Inport => return None,
    };
    let mut pairs = Vec::new();
    if !props.name.is_empty() {
        pairs.push(format!("'Name', {}", matlab_char(&props.name)));
    }
    if props.logged {
        pairs.push("'DataLogging', 'on'".to_string());
    }
    if pairs.is_empty() {
        return None;
    }
    let path_q = matlab_char(block_path);
    Some(format!(
        "set_param(get_param({path_q}, 'PortHandles').{field}({port}), {});",
        pairs.join(", ")
    ))
}

/// The statements that restore every signal property at the outputs of `b`.
pub fn restore_block_signals<'a>(
    b: &BlockRec,
    block_path: &'a str,
) -> impl Iterator<Item = String> + 'a {
    capture_block_signals(b)
        .into_iter()
        .filter_map(move |(kind, port, props)| restore_signal_stmt(block_path, kind, port, &props))
}

fn is_port_block(b: &BlockRec) -> bool {
    matches!(
        b.block_type.as_str(),
        "Inport" | "Outport" | "EnablePort" | "TriggerPort" | "ActionPort"
    )
}

fn non_default_settings(b: &BlockRec) -> Vec<(String, String)> {
    let row = b.library_row();
    let mut out: Vec<(String, String)> = b
        .params
        .iter()
        .filter(|(k, v)| {
            let default_v = row.and_then(|r| {
                r.params
                    .iter()
                    .find(|(rk, _)| rk.eq_ignore_ascii_case(k))
                    .map(|(_, rv)| *rv)
            });
            default_v != Some(v.as_str())
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.extend(
        b.attrs
            .iter()
            .filter(|(k, v)| {
                let default_v = BLOCK_ATTRIBUTES
                    .iter()
                    .find(|(ak, _)| ak.eq_ignore_ascii_case(k))
                    .map(|(_, av)| *av);
                default_v != Some(v.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    out
}

/// Plan deleting the selected blocks and/or line branches, along with inverse
/// statements that reconstruct every deleted block (with its position,
/// customized parameters, attributes, and subsystem children) and every
/// removed line branch.
pub fn plan_delete(
    d: &Diagram,
    blocks: &[usize],
    lines: &[(PortRef, PortRef)],
) -> Option<EditPlan> {
    let (top_blocks, removed_blocks) = collect_blocks_with_descendants(d, blocks);

    // Standalone line branches to delete (not already removed by a block delete).
    let mut standalone_lines: Vec<(PortRef, PortRef)> = Vec::new();
    for &(src, dst) in lines {
        if src.block >= d.blocks.len() || dst.block >= d.blocks.len() {
            continue;
        }
        if removed_blocks.contains(&src.block) || removed_blocks.contains(&dst.block) {
            continue;
        }
        if !standalone_lines.contains(&(src, dst)) {
            standalone_lines.push((src, dst));
        }
    }

    if top_blocks.is_empty() && standalone_lines.is_empty() {
        return None;
    }

    // Forward statements: standalone lines first, then top-level blocks.
    let mut forward = Vec::new();
    for &(src, dst) in &standalone_lines {
        let sb = &d.blocks[src.block];
        let db = &d.blocks[dst.block];
        let sys = matlab_char(&system_path(&d.name, &sb.parent));
        let s = matlab_char(&port_spec(&sb.name, src.kind, src.port));
        let t = matlab_char(&port_spec(&db.name, dst.kind, dst.port));
        forward.push(format!("delete_line({sys}, {s}, {t});"));
    }
    for &i in &top_blocks {
        let path = matlab_char(&d.block_path(i));
        forward.push(format!("delete_block({path});"));
    }

    // Undo statements: recreate removed blocks shallowest-first, restore their
    // non-default parameters and attributes, then reconnect all removed lines.
    let mut undo = Vec::new();
    let mut ordered_removed: Vec<usize> = removed_blocks.iter().copied().collect();
    ordered_removed.sort_by_key(|&i| (parent_depth(&d.blocks[i].parent), i));

    for &i in &ordered_removed {
        let b = &d.blocks[i];
        let src_path = b
            .library_row()
            .map(|r| r.path())
            .unwrap_or_else(|| format!("built-in/{}", b.block_type));
        let dest = d.block_path(i);
        let src_q = matlab_char(&src_path);
        let dest_q = matlab_char(&dest);
        undo.push(format!(
            "add_block({src_q}, {dest_q}, 'Position', {});",
            format_position(b.position)
        ));
        if is_unmasked_subsystem(b) {
            // `add_block('simulink/Ports & Subsystems/Subsystem', ...)`
            // populates default In1 and Out1; remove them before restoring
            // the subsystem's own saved children.
            let in1 = matlab_char(&format!("{dest}/In1"));
            let out1 = matlab_char(&format!("{dest}/Out1"));
            undo.push(format!("delete_block({in1});"));
            undo.push(format!("delete_block({out1});"));
        }
        for (k, v) in non_default_settings(b) {
            undo.push(format!(
                "set_param({dest_q}, {}, {});",
                matlab_char(&k),
                matlab_char(&v)
            ));
        }
        if let Some(content) = bd_restore::content_of(b) {
            undo.push(bd_restore::content_statement(&d.inner_path(i), &content));
        }
    }

    // Deleting Inport/Outport blocks renumbers surviving siblings, and re-adding
    // them appends port numbers; restore original Port values for every affected
    // (parent, block_type) group.
    let mut renumbered_groups: BTreeSet<(&str, &str)> = BTreeSet::new();
    for &i in &removed_blocks {
        let b = &d.blocks[i];
        if matches!(b.block_type.as_str(), "Inport" | "Outport") {
            renumbered_groups.insert((b.parent.as_str(), b.block_type.as_str()));
        }
    }
    for (parent, block_type) in renumbered_groups {
        for (idx, b) in d.blocks.iter().enumerate() {
            if b.parent == parent
                && b.block_type == block_type
                && let Some(port_val) = b.param("Port")
            {
                let path_q = matlab_char(&d.block_path(idx));
                undo.push(format!(
                    "set_param({path_q}, 'Port', {});",
                    matlab_char(port_val)
                ));
            }
        }
    }

    // Restore output/state SignalProps on every removed block (after all
    // blocks, parameters, and subsystem port children exist).
    for &i in &ordered_removed {
        undo.extend(restore_block_signals(&d.blocks[i], &d.block_path(i)));
    }

    // Collect every line branch that was removed (either standalone, attached
    // to any removed block, or dropped from a surviving parent subsystem whose
    // internal port blocks were deleted).
    let mut restored_lines: Vec<(PortRef, PortRef)> = standalone_lines;
    for line in &d.lines {
        for &dst in &line.dsts {
            if (removed_blocks.contains(&line.src.block) || removed_blocks.contains(&dst.block))
                && !restored_lines.contains(&(line.src, dst))
            {
                restored_lines.push((line.src, dst));
            }
        }
    }

    let mut affected_subs: BTreeSet<usize> = BTreeSet::new();
    for &i in &removed_blocks {
        let b = &d.blocks[i];
        if is_port_block(b)
            && !b.parent.is_empty()
            && let Some(sub) = d.subsystem_at(&b.parent)
            && !removed_blocks.contains(&sub)
        {
            affected_subs.insert(sub);
        }
    }
    for sub in affected_subs {
        let inner = d.inner_path(sub);
        let mut old_data = 0usize;
        let mut rem_data = 0usize;
        let mut old_ctl = 0usize;
        let mut rem_ctl = 0usize;
        let mut rem_out = 0usize;
        for (idx, b) in d.blocks.iter().enumerate() {
            if b.parent != inner {
                continue;
            }
            let removed = removed_blocks.contains(&idx);
            match b.block_type.as_str() {
                "Inport" => {
                    old_data += 1;
                    if removed {
                        rem_data += 1;
                    }
                }
                "EnablePort" | "TriggerPort" | "ActionPort" => {
                    old_ctl += 1;
                    if removed {
                        rem_ctl += 1;
                    }
                }
                "Outport" if removed => {
                    rem_out += 1;
                }
                _ => {}
            }
        }
        let new_data = old_data.saturating_sub(rem_data);
        let new_ctl = old_ctl.saturating_sub(rem_ctl);
        let old_out = d.blocks[sub].ports.outport.len();
        let new_out = old_out.saturating_sub(rem_out);
        let is_dropped_in = |port: usize| -> bool {
            (port > new_data && port <= old_data)
                || (port > old_data + new_ctl && port <= old_data + old_ctl)
                || port > old_data + old_ctl
        };
        let sub_path = d.block_path(sub);
        for port in (new_out + 1)..=old_out {
            let props = d.signal(PortRef {
                block: sub,
                port,
                kind: PortKind::Outport,
            });
            if let Some(stmt) = restore_signal_stmt(&sub_path, PortKind::Outport, port, &props) {
                undo.push(stmt);
            }
        }
        for line in &d.lines {
            for &dst in &line.dsts {
                let drops_in =
                    dst.block == sub && dst.kind == PortKind::Inport && is_dropped_in(dst.port);
                let drops_out = line.src.block == sub
                    && line.src.kind == PortKind::Outport
                    && line.src.port > new_out;
                if (drops_in || drops_out) && !restored_lines.contains(&(line.src, dst)) {
                    restored_lines.push((line.src, dst));
                }
            }
        }
    }

    for (src, dst) in restored_lines {
        let sb = &d.blocks[src.block];
        let db = &d.blocks[dst.block];
        let sys = matlab_char(&system_path(&d.name, &sb.parent));
        let s = matlab_char(&port_spec(&sb.name, src.kind, src.port));
        let t = matlab_char(&port_spec(&db.name, dst.kind, dst.port));
        undo.push(format!("add_line({sys}, {s}, {t});"));
    }

    Some(EditPlan {
        model: d.name.clone(),
        forward,
        undo,
        label: "Delete".into(),
        is_save: false,
        select_added: None,
    })
}

/// Plan `save_system(m)`.
pub fn plan_save(model: &str) -> EditPlan {
    EditPlan {
        model: model.to_string(),
        forward: vec![format!("save_system({});", matlab_char(model))],
        undo: Vec::new(),
        label: "Save".into(),
        is_save: true,
        select_added: None,
    }
}

/// Plan `save_system(m, file)`.
pub fn plan_save_as(model: &str, file: &str) -> EditPlan {
    EditPlan {
        model: model.to_string(),
        forward: vec![format!(
            "save_system({}, {});",
            matlab_char(model),
            matlab_char(file)
        )],
        undo: Vec::new(),
        label: "Save As".into(),
        is_save: true,
        select_added: None,
    }
}

/// Plan `close_system(m, 0)` (closing a clean model or discarding unsaved edits).
pub fn plan_close_system(model: &str) -> EditPlan {
    EditPlan {
        model: model.to_string(),
        forward: vec![format!("close_system({}, 0);", matlab_char(model))],
        undo: Vec::new(),
        label: "Close".into(),
        is_save: true,
        select_added: None,
    }
}

/// Snapshot of selected blocks (plus subsystem descendants) and internal lines
/// between them for Copy / Cut / Paste within or across models.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagramClipboard {
    pub blocks: Vec<CopiedBlock>,
    pub lines: Vec<(usize, usize, PortKind, usize, usize, PortKind)>,
    pub paste_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CopiedBlock {
    pub src_path: String,
    pub name: String,
    pub is_unmasked_subsystem: bool,
    pub parent_idx: Option<usize>,
    pub position: [f64; 4],
    pub params: Vec<(String, String)>,
    /// The chart, and ports the parameters do not tell.
    pub content: Option<BlockContent>,
    pub signals: Vec<(PortKind, usize, SignalProps)>,
}

/// Captures the selected blocks (with subsystem children) and the lines whose
/// both endpoints are inside the selection.
pub fn copy_selection(d: &Diagram, blocks: &[usize]) -> Option<DiagramClipboard> {
    let (_, copied) = collect_blocks_with_descendants(d, blocks);
    if copied.is_empty() {
        return None;
    }
    let mut ordered: Vec<usize> = copied.into_iter().collect();
    ordered.sort_by_key(|&i| (parent_depth(&d.blocks[i].parent), i));
    let mut map = BTreeMap::new();
    let mut out_blocks = Vec::with_capacity(ordered.len());
    for (ci, &i) in ordered.iter().enumerate() {
        map.insert(i, ci);
        let b = &d.blocks[i];
        let src_path = b
            .library_row()
            .map(|r| r.path())
            .unwrap_or_else(|| format!("built-in/{}", b.block_type));
        out_blocks.push(CopiedBlock {
            src_path,
            name: b.name.clone(),
            is_unmasked_subsystem: is_unmasked_subsystem(b),
            parent_idx: d
                .subsystem_at(&b.parent)
                .and_then(|pi| map.get(&pi).copied()),
            position: b.position,
            params: non_default_settings(b),
            content: bd_restore::content_of(b),
            signals: capture_block_signals(b),
        });
    }
    let mut out_lines = Vec::new();
    for line in &d.lines {
        if let Some(&sb) = map.get(&line.src.block) {
            for &dst in &line.dsts {
                if let Some(&db) = map.get(&dst.block) {
                    out_lines.push((sb, line.src.port, line.src.kind, db, dst.port, dst.kind));
                }
            }
        }
    }
    Some(DiagramClipboard {
        blocks: out_blocks,
        lines: out_lines,
        paste_count: 0,
    })
}

fn offset_position(pos: [f64; 4], delta: [f64; 2]) -> [f64; 4] {
    let w = (pos[2] - pos[0]).abs().max(8.0);
    let h = (pos[3] - pos[1]).abs().max(8.0);
    let l = (pos[0] + delta[0]).clamp(-MAX_COORD, MAX_COORD - w);
    let t = (pos[1] + delta[1]).clamp(-MAX_COORD, MAX_COORD - h);
    [l, t, l + w, t + h]
}

fn unique_name_in_set(used: &mut BTreeSet<String>, base: &str) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut k = 1usize;
    loop {
        let candidate = format!("{base}{k}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        k += 1;
    }
}

/// Computes a grid-snapped `[dx, dy]` offset for pasting `clip` on paste
/// attempt `paste_count` (0-based) so the pasted blocks clear both the
/// original blocks and their name labels below.
pub fn paste_offset(clip: &DiagramClipboard, paste_count: usize) -> [f64; 2] {
    let max_h = clip
        .blocks
        .iter()
        .filter(|cb| cb.parent_idx.is_none())
        .map(|cb| (cb.position[3] - cb.position[1]).abs().max(8.0))
        .fold(DEFAULT_BLOCK_SIZE[1], f64::max);
    let step_x = 32.0;
    let step_y = snap(max_h + 24.0).max(64.0);
    let n = (paste_count + 1) as f64;
    [step_x * n, step_y * n]
}

/// The rectangle around the blocks of `clip` once pasted with `offset`.
pub fn pasted_bounds(clip: &DiagramClipboard, offset: [f64; 2]) -> [f64; 4] {
    clip.blocks
        .iter()
        .filter(|cb| cb.parent_idx.is_none())
        .map(|cb| offset_position(cb.position, offset))
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
        .unwrap_or_default()
}

/// Plans pasting `clip` into `(d, parent)` shifted by `offset`, assigning unique
/// names, restoring customized parameters, and reconnecting internal lines in a
/// single undoable edit. Returns `(plan, pasted_top_level_names)`.
pub fn plan_paste(
    d: &Diagram,
    parent: &str,
    clip: &DiagramClipboard,
    offset: [f64; 2],
) -> Option<(EditPlan, Vec<String>)> {
    if clip.blocks.is_empty() {
        return None;
    }
    let mut used: BTreeSet<String> = d
        .blocks
        .iter()
        .filter(|b| b.parent == parent)
        .map(|b| b.name.clone())
        .collect();
    let (mut forward, mut top_dests, mut top_names) = (Vec::new(), Vec::new(), Vec::new());
    let mut placed: Vec<(String, String, String)> = Vec::with_capacity(clip.blocks.len());

    for cb in &clip.blocks {
        let (name, target_parent, pos) = match cb.parent_idx {
            None => (
                unique_name_in_set(&mut used, &cb.name),
                parent.to_string(),
                offset_position(cb.position, offset),
            ),
            Some(p) => (cb.name.clone(), placed[p].2.clone(), cb.position),
        };
        let esc = escape_name(&name);
        let inner = if target_parent.is_empty() {
            esc
        } else {
            format!("{target_parent}/{esc}")
        };
        let dest = block_path(&d.name, &target_parent, &name);
        let (src_q, dest_q) = (matlab_char(&cb.src_path), matlab_char(&dest));
        forward.push(format!(
            "add_block({src_q}, {dest_q}, 'Position', {});",
            format_position(pos)
        ));
        if cb.is_unmasked_subsystem {
            for p in ["In1", "Out1"] {
                forward.push(format!(
                    "delete_block({});",
                    matlab_char(&format!("{dest}/{p}"))
                ));
            }
        }
        for (k, v) in &cb.params {
            forward.push(format!(
                "set_param({dest_q}, {}, {});",
                matlab_char(k),
                matlab_char(v)
            ));
        }
        if let Some(content) = &cb.content {
            forward.push(bd_restore::content_statement(&inner, content));
        }
        if cb.parent_idx.is_none() {
            top_dests.push(dest);
            top_names.push(name.clone());
        }
        placed.push((name, target_parent, inner));
    }

    for (cb, (name, target_parent, _)) in clip.blocks.iter().zip(&placed) {
        if cb.signals.is_empty() {
            continue;
        }
        let dest = block_path(&d.name, target_parent, name);
        for (kind, port, props) in &cb.signals {
            if let Some(stmt) = restore_signal_stmt(&dest, *kind, *port, props) {
                forward.push(stmt);
            }
        }
    }

    for &(sb, sp, sk, db, dp, dk) in &clip.lines {
        let sys = matlab_char(&system_path(&d.name, &placed[sb].1));
        let s = matlab_char(&port_spec(&placed[sb].0, sk, sp));
        let t = matlab_char(&port_spec(&placed[db].0, dk, dp));
        forward.push(format!("add_line({sys}, {s}, {t});"));
    }

    let undo = top_dests
        .iter()
        .rev()
        .map(|dest| format!("delete_block({});", matlab_char(dest)))
        .collect();
    Some((
        EditPlan {
            model: d.name.clone(),
            forward,
            undo,
            label: "Paste".into(),
            is_save: false,
            select_added: None,
        },
        top_names,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrust::BlocksimExt;
    use matrust::Engine;

    fn run(e: &mut Engine, stmts: &[String]) {
        for s in stmts {
            e.execute(s).unwrap_or_else(|err| panic!("{s}: {err}"));
        }
    }

    #[test]
    fn bd_b2_quoting_paths_and_special_names() {
        // Spaces, single quotes, slashes ('//' in paths), and newlines round-trip cleanly.
        assert_eq!(matlab_char("plain"), "'plain'");
        assert_eq!(matlab_char("O'Brien"), "'O''Brien'");
        assert_eq!(matlab_char("a\nb"), "['a', char(10), 'b']");
        assert_eq!(block_path("m", "", "a/b"), "m/a//b");
        assert_eq!(port_spec("a/b", PortKind::Outport, 1), "a//b/1");
        assert_eq!(port_spec("I", PortKind::State, 1), "I/State");

        let mut e = Engine::default();
        e.execute(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[0 0 30 30]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 0 130 30]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[200 0 230 30]);",
        )
        .unwrap();

        let tricky = "Gain '1'\na/b";
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let g = d.block_index("G").unwrap();
        let rename = plan_rename(&d, g, tricky).unwrap();
        run(&mut e, &rename.forward);

        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let g = d.block_index(tricky).expect("tricky block exists");
        let c = d.block_index("C").unwrap();
        let s = d.block_index("S").unwrap();

        // Move, connect, and delete all work with spaces, quotes, newlines, and '/'.
        let mv = plan_move(&d, &[(g, [120., 40., 150., 70.])]).unwrap();
        run(&mut e, &mv.forward);
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert_eq!(d.blocks[g].position, [120., 40., 150., 70.]);

        let conn1 = plan_connect(
            &d,
            PortRef {
                block: c,
                port: 1,
                kind: PortKind::Outport,
            },
            PortRef {
                block: g,
                port: 1,
                kind: PortKind::Inport,
            },
        )
        .unwrap();
        run(&mut e, &conn1.forward);
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let conn2 = plan_connect(
            &d,
            PortRef {
                block: g,
                port: 1,
                kind: PortKind::Outport,
            },
            PortRef {
                block: s,
                port: 1,
                kind: PortKind::Inport,
            },
        )
        .unwrap();
        run(&mut e, &conn2.forward);
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert_eq!(d.lines.len(), 2);

        // Delete and undo restores the tricky-named block and both lines.
        let del = plan_delete(&d, &[g], &[]).unwrap();
        run(&mut e, &del.forward);
        let d_after = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(d_after.block_index(tricky).is_none());
        assert!(d_after.lines.is_empty());

        run(&mut e, &del.undo);
        let d_restored = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(d_restored.block_index(tricky).is_some());
        assert_eq!(d_restored.lines.len(), 2);
    }

    #[test]
    fn bd_b2_undo_delete_subsystem_restores_children() {
        let mut e = Engine::default();
        e.execute(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[0 40 30 70]); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[100 40 160 80]); \
             add_block('simulink/Math Operations/Gain','m/Sub/G','Gain','5','Position',[120 40 150 70]); \
             delete_line('m/Sub','In1/1','Out1/1'); \
             add_line('m/Sub','In1/1','G/1'); \
             add_line('m/Sub','G/1','Out1/1'); \
             add_block('simulink/Sinks/Scope','m/S','Position',[240 40 270 70]); \
             add_line('m','C/1','Sub/1'); \
             add_line('m','Sub/1','S/1');",
        )
        .unwrap();
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let sub = d.block_index("Sub").unwrap();
        let del = plan_delete(&d, &[sub], &[]).unwrap();
        run(&mut e, &del.forward);
        let gone = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(gone.block_index("Sub").is_none());
        assert!(gone.block_in("Sub", "G").is_none());
        assert!(gone.lines.is_empty());

        run(&mut e, &del.undo);
        let back = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(back.block_index("Sub").is_some());
        let g = back.block_in("Sub", "G").expect("child Gain restored");
        assert_eq!(back.blocks[g].param("Gain"), Some("5"));
        assert_eq!(
            back.lines.len(),
            4,
            "2 external + 2 internal lines restored"
        );
    }

    #[test]
    fn bd_fxr_b_8_undo_internal_port_delete_restores_external_wire() {
        let mut e = Engine::default();
        e.execute(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Value','7','Position',[0 40 30 70]); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[100 40 160 80]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[240 40 270 70]); \
             add_line('m','C/1','Sub/1'); \
             add_line('m','Sub/1','S/1'); \
             set_param(get_param('m/Sub','PortHandles').Outport(1),'Name','sub_y','DataLogging','on');",
        )
        .unwrap();

        // 1. Delete internal In1 -> external C -> Sub/1 wire drops; Undo must restore both.
        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let in1 = d.block_in("Sub", "In1").unwrap();
        let del_in = plan_delete(&d, &[in1], &[]).unwrap();
        run(&mut e, &del_in.forward);
        let mid = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(mid.block_in("Sub", "In1").is_none());
        let sub_mid = mid.block_index("Sub").unwrap();
        assert_eq!(mid.blocks[sub_mid].ports.inport.len(), 0);
        assert!(
            mid.line_into(PortRef {
                block: sub_mid,
                port: 1,
                kind: PortKind::Inport
            })
            .is_none()
        );

        run(&mut e, &del_in.undo);
        let back = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        assert!(back.block_in("Sub", "In1").is_some());
        let sub_back = back.block_index("Sub").unwrap();
        assert_eq!(back.blocks[sub_back].ports.inport.len(), 1);
        assert!(
            back.line_into(PortRef {
                block: sub_back,
                port: 1,
                kind: PortKind::Inport
            })
            .is_some(),
            "Undo of internal In1 delete must restore parent-level C -> Sub/1 wire"
        );
        assert_eq!(
            back.lines.len(),
            3,
            "external in, external out, and internal wire must all be restored"
        );

        // 2. Delete internal Out1 -> external Sub/1 -> S/1 wire and signal props drop; Undo restores them.
        let out1 = back.block_in("Sub", "Out1").unwrap();
        let del_out = plan_delete(&back, &[out1], &[]).unwrap();
        run(&mut e, &del_out.forward);
        run(&mut e, &del_out.undo);
        let back2 = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let sub2 = back2.block_index("Sub").unwrap();
        let out_ref = PortRef {
            block: sub2,
            port: 1,
            kind: PortKind::Outport,
        };
        assert!(
            back2.line_from(out_ref).is_some(),
            "Undo of internal Out1 delete must restore parent-level Sub/1 -> S/1 wire"
        );
        let sig = back2.signal(out_ref);
        assert_eq!(sig.name, "sub_y");
        assert!(sig.logged);

        // 3. Subsystem with 2 Inports + Enable: deleting In1 shifts Enable and renumbers In2;
        //    Undo must restore all 3 external wires and original Port parameters.
        let mut e2 = Engine::default();
        e2.execute(
            "new_system('m2'); \
             add_block('simulink/Sources/Constant','m2/C1','Value','2'); \
             add_block('simulink/Sources/Constant','m2/C2','Value','5'); \
             add_block('simulink/Sources/Constant','m2/En','Value','1'); \
             add_block('simulink/Ports & Subsystems/Enabled Subsystem','m2/Sub'); \
             add_block('simulink/Sources/In1','m2/Sub/In2'); \
             add_line('m2','C1/1','Sub/1'); \
             add_line('m2','C2/1','Sub/2'); \
             add_line('m2','En/1','Sub/Enable');",
        )
        .unwrap();
        let d2 = e2.blocksim_snapshot(Some("m2"), 0).diagram.unwrap();
        let in1_2 = d2.block_in("Sub", "In1").unwrap();
        let del2 = plan_delete(&d2, &[in1_2], &[]).unwrap();
        run(&mut e2, &del2.forward);
        run(&mut e2, &del2.undo);
        let d2_back = e2.blocksim_snapshot(Some("m2"), 0).diagram.unwrap();
        let sub_idx = d2_back.block_index("Sub").unwrap();
        assert_eq!(d2_back.blocks[sub_idx].ports.inport.len(), 3);
        for port in 1..=3 {
            assert!(
                d2_back
                    .line_into(PortRef {
                        block: sub_idx,
                        port,
                        kind: PortKind::Inport,
                    })
                    .is_some(),
                "port {port} external wire must be restored"
            );
        }
        assert_eq!(
            d2_back.blocks[d2_back.block_in("Sub", "In1").unwrap()].param("Port"),
            Some("1")
        );
        assert_eq!(
            d2_back.blocks[d2_back.block_in("Sub", "In2").unwrap()].param("Port"),
            Some("2")
        );
    }

    #[test]
    fn bd_fxr_b_9_cut_undo_and_paste_preserve_signal_props() {
        let mut e = Engine::default();
        e.execute(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Value','3','Position',[0 40 30 70]); \
             add_block('simulink/Continuous/Integrator','m/I','ShowStatePort','on','Position',[80 40 120 80]); \
             add_block('simulink/Sinks/Scope','m/S1','Position',[200 20 230 50]); \
             add_block('simulink/Sinks/Scope','m/S2','Position',[200 80 230 110]); \
             add_line('m','C/1','I/1'); \
             add_line('m','I/1','S1/1'); \
             add_line('m','I/State','S2/1'); \
             set_param(get_param('m/C','PortHandles').Outport(1),'Name','c_sig','DataLogging','on'); \
             set_param(get_param('m/I','PortHandles').State(1),'Name','x_state','DataLogging','on');",
        )
        .unwrap();

        let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let c = d.block_index("C").unwrap();
        let i = d.block_index("I").unwrap();
        let s1 = d.block_index("S1").unwrap();
        let s2 = d.block_index("S2").unwrap();

        // 1. Cut (copy + delete) Constant and Integrator, then Undo -> signal name & logging return.
        let clip = copy_selection(&d, &[c, i, s1, s2]).unwrap();
        let del = plan_delete(&d, &[c, i], &[]).unwrap();
        run(&mut e, &del.forward);
        run(&mut e, &del.undo);
        let d_undo = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let c_sig = d_undo.signal(PortRef {
            block: d_undo.block_index("C").unwrap(),
            port: 1,
            kind: PortKind::Outport,
        });
        assert_eq!(c_sig.name, "c_sig", "Undo must restore output signal Name");
        assert!(c_sig.logged, "Undo must restore output DataLogging");
        let st_sig = d_undo.signal(PortRef {
            block: d_undo.block_index("I").unwrap(),
            port: 1,
            kind: PortKind::State,
        });
        assert_eq!(
            st_sig.name, "x_state",
            "Undo must restore state signal Name"
        );
        assert!(st_sig.logged, "Undo must restore state DataLogging");

        // 2. Paste copied blocks -> pasted blocks preserve output and state signal props.
        let (paste, pasted_names) = plan_paste(&d_undo, "", &clip, [0.0, 120.0]).unwrap();
        run(&mut e, &paste.forward);
        let d_pasted = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
        let c_copy = d_pasted
            .block_index(pasted_names.iter().find(|n| n.starts_with('C')).unwrap())
            .unwrap();
        let i_copy = d_pasted
            .block_index(pasted_names.iter().find(|n| n.starts_with('I')).unwrap())
            .unwrap();
        let c_copy_sig = d_pasted.signal(PortRef {
            block: c_copy,
            port: 1,
            kind: PortKind::Outport,
        });
        assert_eq!(
            c_copy_sig.name, "c_sig",
            "Paste must preserve output signal Name"
        );
        assert!(c_copy_sig.logged, "Paste must preserve output DataLogging");
        let st_copy_sig = d_pasted.signal(PortRef {
            block: i_copy,
            port: 1,
            kind: PortKind::State,
        });
        assert_eq!(
            st_copy_sig.name, "x_state",
            "Paste must preserve state signal Name"
        );
        assert!(st_copy_sig.logged, "Paste must preserve state DataLogging");
    }
}
