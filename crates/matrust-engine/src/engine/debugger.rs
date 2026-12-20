//! Blocking pause core. The ordinary hook reads only `armed`; all resolution,
//! source inspection and host interaction live on this cold path.
use super::{Engine, Execution, Value};
use crate::{
    Result,
    syntax::{self, Expr},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

// A hook does not own the caller's output buffer. This private signal is
// consumed immediately at the statement/branch/iteration boundary, before any
// user code or error handler runs, by debug_pause. Slot loops consume it the
// same way (slot_loops::State::debug_step): eligible_check rejects armed
// engines, but a loop that started unarmed can meet a step or a breakpoint
// armed by its own body or by a callee.
const PAUSE: &str = "\0debugger:pause";
const QUIT: &str = "\0debugger:quit";
const RESUME: &str = "\0debugger:resume";
const WARNING: &str = "Warning: non-interactive runs do not pause.";
const MAX_BREAKPOINTS: usize = 4096;
mod forms;
pub(super) use forms::debug_status;

#[derive(Clone)]
struct Breakpoint {
    name: String,
    expression: String,
    condition: Option<Expr>,
    enabled: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Location {
    frame: String,
    depth: usize,
    line: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepMode {
    Over,
    In,
    Out,
}

/// Count distinct executable line visits at `depth`, skipping deeper frames
/// except for `In`. `Out` starts at the caller's depth with line 0. When the
/// target frame returns, `frame_left` lowers the target to its caller; sibling
/// callees must not become step targets. Plain step over skips callee
/// breakpoints; other breakpoints and enabled events can end a step early.
#[derive(Clone, Copy)]
struct StepOver {
    depth: usize,
    line: usize,
    remaining: u64,
    mode: StepMode,
    skip_callee_breakpoints: bool,
}

#[derive(Clone)]
struct PendingStop {
    location: Location,
    stepped: bool,
    breakpoint: bool,
    echo: bool,
}

#[derive(Clone, Copy)]
enum Resume {
    Continue,
    Step {
        mode: StepMode,
        count: u64,
        skip_callee_breakpoints: bool,
    },
}

#[derive(Clone, Default)]
pub(super) struct DebugState {
    /// The sole check on the ordinary statement path: the current frame has a
    /// breakpoint or a global-every-statement mode (pending step) is active.
    /// Session breakpoints survive reset_run; a pending step does not.
    /// `keyboard` pauses inside its own call and never arms.
    pub(super) armed: bool,
    pub(super) bp_ops_pending: Arc<std::sync::atomic::AtomicBool>,
    global_armed: bool,
    frame_has_breakpoints: bool,
    pub(super) frame_echoing: bool,
    echo_scripts: bool,
    echo_all_functions: bool,
    echo_files: HashMap<PathBuf, bool>,
    bp_generation: u64,
    frame_bp_cache: HashMap<String, (u64, bool)>,
    breakpoints: BTreeMap<(PathBuf, usize), Breakpoint>,
    /// Empty identifier set means all IDs.
    events: BTreeMap<String, BTreeSet<String>>,
    pub(super) event_errors: bool,
    pub(super) event_warning: bool,
    pub(super) event_naninf: bool,
    pub(super) error_seen: bool,
    pub(super) nonfinite: bool,
    step: Option<StepOver>,
    pub(super) paused: bool,
    resume: Option<Resume>,
    last: Option<Location>,
    pending: Option<PendingStop>,
    /// Serial parfor bodies and evalc captures never enter the debugger.
    pub(super) suppressed: bool,
    /// No pause for the rest of this run: the host cannot pause (warned once)
    /// or its `K>>` input ended (silent).
    unavailable: bool,
    canonical: BTreeMap<String, PathBuf>,
    /// Unnamed Command Window text has no dbstack frame.
    pub(super) source: Option<Arc<str>>,
    /// Selection statement bytes are relative to the selected fragment.
    pub(super) source_offset: usize,
    pub(super) quitting: bool,
    pub(super) cancelled: bool,
    selected_depth: Option<usize>,
    selected_ws_slot: Option<usize>,
}

/// One visible call frame reported by [`debug_stack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugFrame {
    pub name: String,
    pub file: String,
    pub line: usize,
}

/// Read-only snapshot of the call stack and currently selected frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugStack {
    pub frames: Vec<DebugFrame>,
    pub selected: Option<usize>,
}

/// One variable in the selected workspace reported by [`debug_variables`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugVariable {
    pub name: String,
    pub size: Vec<usize>,
    pub class: String,
}

/// Bounded read-only value preview for editor hover tooltips while paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugHoverValue {
    pub name: String,
    pub header: String,
    pub preview: String,
}

pub(super) fn debug_is_browser(engine: &Engine) -> bool {
    cfg!(target_arch = "wasm32")
        || engine
            .host_io
            .as_ref()
            .is_some_and(|host| host.lock().is_ok_and(|host| host.is_browser()))
}

fn is_hover_ident(part: &str) -> bool {
    let bytes = part.as_bytes();
    !bytes.is_empty()
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Read-only lookup of a variable or scalar struct field chain (`a.b.c`) in the
/// currently selected workspace. Never evaluates arbitrary expressions, never
/// indexes, and never invokes functions or property getters.
pub fn debug_hover_lookup(engine: &Engine, expr: &str) -> Option<DebugHoverValue> {
    const MAX_EXPR_BYTES: usize = 256;
    const MAX_CHAIN_PARTS: usize = 16;
    const MAX_PREVIEW_LINES: usize = 10;
    const MAX_PREVIEW_CHARS: usize = 400;
    const MAX_DISP_ELEMENTS: usize = 400;

    if expr.is_empty() || expr.len() > MAX_EXPR_BYTES {
        return None;
    }
    let parts: Vec<&str> = expr.split('.').collect();
    if parts.is_empty()
        || parts.len() > MAX_CHAIN_PARTS
        || parts.iter().any(|p| !is_hover_ident(p))
        || super::sparse_fns::is_hidden_name(parts[0])
    {
        return None;
    }
    let mut current = engine.array(parts[0])?;
    for &field in &parts[1..] {
        let crate::Array::Struct(s) = current else {
            return None;
        };
        if s.len() != 1 {
            return None;
        }
        let idx = s.field_index(field)?;
        current = s.get(idx, 0).ok()?.as_ref().clone();
    }
    let size = current
        .dims()
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("x");
    let class = if current.is_complex() {
        "double (complex)".to_owned()
    } else if let Some(c) = super::sparse_fns::whos_class(&current) {
        c.to_owned()
    } else {
        super::lang_more::lng_class(&current).into_owned()
    };
    let header = format!("{expr}: {size} {class}");
    let mut truncated = false;
    let raw = if current.is_nd() {
        format!("{size} {class}")
    } else if current.len() <= MAX_DISP_ELEMENTS {
        crate::display_format::disp(&current, &engine.display)
            .ok()
            .flatten()
            .unwrap_or_default()
    } else if let crate::Array::Numeric(m) = &current {
        truncated = true;
        let rows = m.rows();
        let r = rows.min(MAX_PREVIEW_LINES + 2);
        let c = m.cols().min(16);
        let block = (0..c)
            .flat_map(|j| m.data()[j * rows..j * rows + r].iter().copied())
            .collect();
        crate::Matrix::from_column_vec(r, c, block)
            .ok()
            .and_then(|b| {
                crate::display_format::disp(&b.into(), &engine.display)
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(|| current.preview(8))
    } else {
        current.preview(8)
    };
    let trimmed = raw.trim_matches('\n');
    let preview = if trimmed.is_empty() {
        if matches!(current, crate::Array::Character(_)) {
            "''".to_owned()
        } else {
            "[]".to_owned()
        }
    } else {
        let mut lines: Vec<&str> = trimmed.lines().collect();
        if lines.len() > MAX_PREVIEW_LINES {
            lines.truncate(MAX_PREVIEW_LINES);
            truncated = true;
        }
        let mut text = lines.join("\n");
        let char_cut = text.chars().count() > MAX_PREVIEW_CHARS;
        if char_cut {
            if let Some((byte_idx, _)) = text.char_indices().nth(MAX_PREVIEW_CHARS) {
                text.truncate(byte_idx);
            }
            truncated = true;
        }
        if truncated {
            if char_cut {
                text.push_str("...");
            } else {
                text.push_str("\n...");
            }
        }
        text
    };
    Some(DebugHoverValue {
        name: expr.to_owned(),
        header,
        preview,
    })
}

/// Read-only snapshot of one file/line breakpoint for interactive hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugBreakpoint {
    pub file: PathBuf,
    pub line: usize,
    pub condition: String,
    pub enabled: bool,
}

/// One breakpoint mutation queued by an interactive host (e.g. desktop gutter).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugBreakpointOp {
    Set {
        file: PathBuf,
        line: usize,
        condition: String,
        enabled: bool,
    },
    SetEnabled {
        file: PathBuf,
        line: usize,
        enabled: bool,
    },
    Clear {
        file: PathBuf,
        line: usize,
    },
    ClearFile {
        file: PathBuf,
    },
    SyncFile {
        file: PathBuf,
        entries: Vec<(usize, String, bool)>,
    },
}

/// Read-only list of all file/line breakpoints currently held by the engine.
pub fn debug_breakpoints(engine: &Engine) -> Vec<DebugBreakpoint> {
    engine
        .debug
        .breakpoints
        .iter()
        .map(|((file, line), bp)| DebugBreakpoint {
            file: file.clone(),
            line: *line,
            condition: bp.expression.clone(),
            enabled: bp.enabled,
        })
        .collect()
}

fn debug_check_limits(engine: &Engine) -> Result<()> {
    let count = engine.debug.breakpoints.len()
        + engine
            .debug
            .events
            .values()
            .map(|ids| ids.len().max(1))
            .sum::<usize>();
    let bytes: usize = engine
        .debug
        .breakpoints
        .values()
        .map(|b| b.expression.len())
        .sum();
    if count > MAX_BREAKPOINTS || bytes > forms::MAX_EXPRESSIONS {
        return Err("Debugger state exceeds 4096 breakpoints or 1 MB of expressions.".into());
    }
    Ok(())
}

/// Set or update a breakpoint in `path` at `line`, snapping to the next
/// executable line as `dbstop` does.
pub fn debug_set_breakpoint(
    engine: &mut Engine,
    path: &Path,
    line: usize,
    condition: &str,
    enabled: bool,
) -> Result<DebugBreakpoint> {
    let line = line.max(1);
    let canonical = std::fs::canonicalize(path)
        .map_err(|e| format!("Breakpoint file '{}': {e}", path.display()))?;
    let points = forms::source_points(engine, &canonical)?;
    let (&snapped, name) = points
        .range(line..)
        .next()
        .ok_or("No executable line at or after the requested breakpoint.")?;
    let parsed = if condition.trim().is_empty() {
        None
    } else {
        Some(syntax::parse_expression(condition)?)
    };
    let saved = engine.debug.clone();
    engine.debug.breakpoints.insert(
        (canonical.clone(), snapped),
        Breakpoint {
            name: name.clone(),
            expression: if parsed.is_some() {
                condition.to_owned()
            } else {
                String::new()
            },
            condition: parsed,
            enabled,
        },
    );
    if let Err(err) = debug_check_limits(engine) {
        engine.debug = saved;
        engine.debug_refresh_frame();
        return Err(err);
    }
    engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
    engine.debug_refresh_frame();
    Ok(DebugBreakpoint {
        file: canonical,
        line: snapped,
        condition: if condition.trim().is_empty() {
            String::new()
        } else {
            condition.to_owned()
        },
        enabled,
    })
}

/// Enable or disable an existing breakpoint in `path` at `line`.
pub fn debug_set_breakpoint_enabled(
    engine: &mut Engine,
    path: &Path,
    line: usize,
    enabled: bool,
) -> Result<bool> {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(bp) = engine.debug.breakpoints.get_mut(&(canonical, line)) else {
        return Ok(false);
    };
    bp.enabled = enabled;
    engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
    engine.debug_refresh_frame();
    Ok(true)
}

/// Clear a single breakpoint in `path` at `line`.
pub fn debug_clear_breakpoint(engine: &mut Engine, path: &Path, line: usize) -> Result<bool> {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let removed = engine
        .debug
        .breakpoints
        .remove(&(canonical, line))
        .is_some();
    if removed {
        engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
        engine.debug_refresh_frame();
    }
    Ok(removed)
}

/// Clear all breakpoints in `path`.
pub fn debug_clear_file_breakpoints(engine: &mut Engine, path: &Path) -> Result<usize> {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let before = engine.debug.breakpoints.len();
    engine.debug.breakpoints.retain(|(p, _), _| p != &canonical);
    let removed = before - engine.debug.breakpoints.len();
    if removed > 0 {
        engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
        engine.debug_refresh_frame();
    }
    Ok(removed)
}

/// Replace all breakpoints in `path` with `entries` `(line, condition, enabled)`,
/// snapping each to the next executable line. Entries past the last executable
/// line are dropped; if the file fails to parse, existing engine breakpoints for
/// `path` are cleared and the error is returned.
pub fn debug_sync_file_breakpoints(
    engine: &mut Engine,
    path: &Path,
    entries: &[(usize, String, bool)],
) -> Result<Vec<DebugBreakpoint>> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|e| format!("Breakpoint file '{}': {e}", path.display()))?;
    engine.debug.breakpoints.retain(|(p, _), _| p != &canonical);
    let points = match forms::source_points(engine, &canonical) {
        Ok(points) => points,
        Err(err) => {
            engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
            engine.debug_refresh_frame();
            return Err(err);
        }
    };
    let mut synced = Vec::new();
    for (line, condition, enabled) in entries {
        let Some((&snapped, name)) = points.range((*line).max(1)..).next() else {
            continue;
        };
        let parsed = if condition.trim().is_empty() {
            None
        } else {
            match syntax::parse_expression(condition) {
                Ok(expr) => Some(expr),
                Err(_) => continue,
            }
        };
        let expr_text = if parsed.is_some() {
            condition.clone()
        } else {
            String::new()
        };
        let saved = engine.debug.clone();
        engine.debug.breakpoints.insert(
            (canonical.clone(), snapped),
            Breakpoint {
                name: name.clone(),
                expression: expr_text.clone(),
                condition: parsed,
                enabled: *enabled,
            },
        );
        if debug_check_limits(engine).is_err() {
            engine.debug = saved;
            break;
        }
        synced.push(DebugBreakpoint {
            file: canonical.clone(),
            line: snapped,
            condition: expr_text,
            enabled: *enabled,
        });
    }
    engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
    engine.debug_refresh_frame();
    Ok(synced)
}

/// Return the atomic flag set by a host after queueing a [`DebugBreakpointOp`].
pub fn debug_bp_ops_pending(engine: &Engine) -> Arc<std::sync::atomic::AtomicBool> {
    engine.debug.bp_ops_pending.clone()
}

/// Apply one host-queued [`DebugBreakpointOp`] to `engine`.
pub fn debug_apply_breakpoint_op(engine: &mut Engine, op: DebugBreakpointOp) -> Result<()> {
    match op {
        DebugBreakpointOp::Set {
            file,
            line,
            condition,
            enabled,
        } => {
            debug_set_breakpoint(engine, &file, line, &condition, enabled)?;
            Ok(())
        }
        DebugBreakpointOp::SetEnabled {
            file,
            line,
            enabled,
        } => {
            debug_set_breakpoint_enabled(engine, &file, line, enabled)?;
            Ok(())
        }
        DebugBreakpointOp::Clear { file, line } => {
            debug_clear_breakpoint(engine, &file, line)?;
            Ok(())
        }
        DebugBreakpointOp::ClearFile { file } => {
            debug_clear_file_breakpoints(engine, &file)?;
            Ok(())
        }
        DebugBreakpointOp::SyncFile { file, entries } => {
            debug_sync_file_breakpoints(engine, &file, &entries)?;
            Ok(())
        }
    }
}

struct FrameTarget {
    name: String,
    depth: usize,
    ws_slot: Option<usize>,
}

/// Read-only snapshot of the call stack (innermost first) and selected frame index.
pub fn debug_stack(engine: &Engine) -> DebugStack {
    let entries = engine.lg3_frame_entries();
    let frames = entries
        .iter()
        .map(|(file, name, line, _)| DebugFrame {
            name: name.clone(),
            file: file.clone(),
            line: *line,
        })
        .collect();
    let selected = if engine.debug.paused {
        debug_selected_stack_index(engine)
    } else {
        None
    };
    DebugStack { frames, selected }
}

/// Read-only list of variables (name, size, class) in the selected workspace.
pub fn debug_variables(engine: &Engine) -> Vec<DebugVariable> {
    engine
        .workspace()
        .into_iter()
        .map(|(name, array)| {
            let size = array.dims().into_owned();
            let class = if array.is_complex() {
                "double (complex)".to_owned()
            } else if let Some(c) = super::sparse_fns::whos_class(&array) {
                c.to_owned()
            } else {
                super::lang_more::lng_class(&array).into_owned()
            };
            DebugVariable { name, size, class }
        })
        .collect()
}

fn debug_ws_slot_for_depth(engine: &Engine, depth: usize) -> Option<usize> {
    let depth = depth.min(engine.lg3.own_workspace.len());
    let count = engine.lg3.own_workspace[..depth]
        .iter()
        .filter(|&&own| own)
        .count();
    if count >= engine.functions.lng.frame_count() {
        None
    } else {
        Some(count)
    }
}

fn debug_frame_targets(engine: &Engine) -> Vec<FrameTarget> {
    let mut targets: Vec<FrameTarget> = engine
        .lg3_frame_entries()
        .into_iter()
        .map(|(_, name, _, depth)| FrameTarget {
            name,
            depth,
            ws_slot: debug_ws_slot_for_depth(engine, depth),
        })
        .collect();
    if engine.lg3.own_workspace.first().copied() == Some(true) {
        targets.push(FrameTarget {
            name: "base".into(),
            depth: 0,
            ws_slot: Some(0),
        });
    }
    targets
}

pub(super) fn debug_selected_stack_index(engine: &Engine) -> Option<usize> {
    let selected = engine.debug.selected_depth?;
    if selected == 0 {
        return None;
    }
    engine
        .lg3_frame_entries()
        .iter()
        .position(|(_, _, _, depth)| *depth == selected)
}

fn debug_select_target(engine: &mut Engine, target: &FrameTarget) -> Result<()> {
    if engine.debug.selected_ws_slot != target.ws_slot {
        engine.lng_sync()?;
        if let Some(prev) = engine.debug.selected_ws_slot.take() {
            engine.lng_swap_frame(prev);
            engine.lng_refresh_active_globals_and_persistents();
        }
        if let Some(next) = target.ws_slot {
            engine.lng_swap_frame(next);
            engine.lng_refresh_active_globals_and_persistents();
            engine.debug.selected_ws_slot = Some(next);
        }
    }
    engine.debug.selected_depth = Some(target.depth);
    Ok(())
}

fn debug_restore_stopped_frame(engine: &mut Engine) {
    if let Some(slot) = engine.debug.selected_ws_slot.take() {
        let _ = engine.lng_sync();
        engine.lng_swap_frame(slot);
        engine.lng_refresh_active_globals_and_persistents();
    }
    engine.debug.selected_depth = None;
}

impl DebugState {
    pub(super) fn frame_changed(&mut self) {
        self.last = None;
    }

    /// A frame returned and `depth` frames remain.
    pub(super) fn frame_left(&mut self, depth: usize) {
        self.last = None;
        if let Some(step) = &mut self.step
            && depth < step.depth
        {
            step.depth = depth;
            step.line = 0;
            step.mode = StepMode::Over;
        }
    }

    fn update_armed(&mut self) {
        self.global_armed = self.step.is_some();
        self.armed = !self.quitting
            && (self.global_armed || self.frame_has_breakpoints || self.frame_echoing);
    }

    fn rearm(&mut self) {
        self.event_errors =
            self.events.contains_key("error") || self.events.contains_key("caught error");
        self.event_warning = self.events.contains_key("warning");
        self.event_naninf = self.events.contains_key("naninf");
        self.update_armed();
    }

    pub(super) fn has_breakpoints_for(&mut self, path: Option<&Path>, name: &str) -> bool {
        if self.breakpoints.is_empty() {
            return false;
        }
        let Some(path) = path else {
            return false;
        };
        self.has_breakpoints_for_path(path, name)
    }

    fn has_breakpoints_for_frame(&mut self, frame: &str, document_path: Option<&Path>) -> bool {
        if self.breakpoints.is_empty() {
            return false;
        }
        if let Some(name) = frame.strip_prefix("::") {
            let Some(path) = document_path else {
                return false;
            };
            return self.has_breakpoints_for_path(path, name);
        }
        if let Some(&(generation, cached)) = self.frame_bp_cache.get(frame)
            && generation == self.bp_generation
        {
            return cached;
        }
        let has = if let Some((file, name)) = frame.rsplit_once("::")
            && !file.is_empty()
        {
            self.has_breakpoints_for_file(file, name)
        } else {
            false
        };
        if self.frame_bp_cache.len() >= MAX_BREAKPOINTS {
            self.frame_bp_cache.clear();
        }
        self.frame_bp_cache
            .insert(frame.to_owned(), (self.bp_generation, has));
        has
    }

    fn canonical_file(&mut self, file: &str) -> PathBuf {
        self.canonical
            .entry(file.into())
            .or_insert_with(|| std::fs::canonicalize(file).unwrap_or_else(|_| PathBuf::from(file)))
            .clone()
    }

    fn canonical_path(&mut self, path: &Path) -> PathBuf {
        let key = path.to_string_lossy();
        if let Some(cached) = self.canonical.get(key.as_ref()) {
            return cached.clone();
        }
        let c = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.canonical.insert(key.into_owned(), c.clone());
        c
    }

    fn has_breakpoints_for_file(&mut self, file: &str, name: &str) -> bool {
        let path = self.canonical_file(file);
        self.has_breakpoints_in_canonical(&path, name)
    }

    fn has_breakpoints_for_path(&mut self, path: &Path, name: &str) -> bool {
        let canonical = self.canonical_path(path);
        self.has_breakpoints_in_canonical(&canonical, name)
    }

    fn is_frame_echoing(
        &mut self,
        frame: &str,
        own_workspace: bool,
        document_path: Option<&Path>,
    ) -> bool {
        if !self.echo_files.is_empty() {
            let canonical = if frame.starts_with("::") {
                document_path.map(|p| self.canonical_path(p))
            } else if let Some((file, _)) = frame.rsplit_once("::")
                && !file.is_empty()
            {
                Some(self.canonical_file(file))
            } else {
                None
            };
            if let Some(path) = canonical
                && let Some(&explicit) = self.echo_files.get(&path)
            {
                return explicit;
            }
        }
        if own_workspace {
            self.echo_all_functions
        } else {
            self.echo_scripts
        }
    }

    fn canonical_owner(name: &str) -> std::borrow::Cow<'_, str> {
        if name.contains('/') {
            std::borrow::Cow::Owned(name.replace('/', ">"))
        } else {
            std::borrow::Cow::Borrowed(name)
        }
    }

    fn has_breakpoints_in_canonical(&self, canonical: &Path, name: &str) -> bool {
        let owner = Self::canonical_owner(name);
        let lo = (canonical.to_path_buf(), 0);
        let hi = (canonical.to_path_buf(), usize::MAX);
        self.breakpoints.range(lo..=hi).any(|(_, b)| {
            b.enabled
                && (b.name == owner.as_ref()
                    || b.name
                        .strip_suffix(owner.as_ref())
                        .is_some_and(|prefix| prefix.ends_with('>')))
        })
    }

    pub(super) fn reset_run(&mut self) {
        self.step = None;
        self.error_seen = false;
        self.nonfinite = false;
        self.paused = false;
        self.resume = None;
        self.last = None;
        self.pending = None;
        self.suppressed = false;
        self.unavailable = false;
        self.canonical.clear();
        self.frame_bp_cache.clear();
        self.frame_has_breakpoints = false;
        self.frame_echoing = false;
        self.source = None;
        self.source_offset = 0;
        self.quitting = false;
        self.cancelled = false;
        self.selected_depth = None;
        self.selected_ws_slot = None;
        self.rearm();
    }
}

impl Engine {
    /// Re-evaluate per-frame breakpoint and echo state after `dbstop`/`dbclear`/`dbstop(s)`/`echo`.
    pub(super) fn debug_refresh_frame(&mut self) {
        let doc = self.document_path.as_deref();
        let own_workspace = self.lg3.own_workspace.last().copied();
        let frame = self.lg3.calls.last().map(|(f, _, _)| f.as_str());
        self.debug.frame_has_breakpoints = if self.debug.breakpoints.is_empty() {
            false
        } else if let Some(frame) = frame {
            self.debug.has_breakpoints_for_frame(frame, doc)
        } else {
            false
        };
        self.debug.frame_echoing = match (frame, own_workspace) {
            (Some(frame), Some(own_ws)) => self.debug.is_frame_echoing(frame, own_ws, doc),
            _ => false,
        };
        self.debug.rearm();
    }

    /// Update `frame_has_breakpoints`, `frame_echoing`, and `armed` on frame entry or exit.
    pub(super) fn debug_enter_or_leave_frame(&mut self) {
        let echo_inactive = !self.debug.echo_scripts
            && !self.debug.echo_all_functions
            && self.debug.echo_files.is_empty();
        if self.debug.breakpoints.is_empty() && echo_inactive {
            if self.debug.frame_has_breakpoints || self.debug.frame_echoing {
                self.debug.frame_has_breakpoints = false;
                self.debug.frame_echoing = false;
                self.debug.update_armed();
            }
            return;
        }
        let doc = self.document_path.as_deref();
        let own_workspace = self.lg3.own_workspace.last().copied();
        let frame = self.lg3.calls.last().map(|(f, _, _)| f.as_str());
        let has_bp = if self.debug.breakpoints.is_empty() {
            false
        } else if let Some(frame) = frame {
            self.debug.has_breakpoints_for_frame(frame, doc)
        } else {
            false
        };
        let echoing = match (frame, own_workspace) {
            (Some(frame), Some(own_ws)) => self.debug.is_frame_echoing(frame, own_ws, doc),
            _ => false,
        };
        if self.debug.frame_has_breakpoints != has_bp || self.debug.frame_echoing != echoing {
            self.debug.frame_has_breakpoints = has_bp;
            self.debug.frame_echoing = echoing;
            self.debug.update_armed();
        }
    }
}

fn debug_source(engine: &Engine) -> Option<&str> {
    engine
        .lg3
        .calls
        .last()
        .and_then(|c| c.2.as_deref())
        .or(engine.debug.source.as_deref())
}

/// The innermost frame and the line of the statement at byte `at` in it.
fn debug_location(engine: &Engine, at: usize) -> Location {
    let source = debug_source(engine).unwrap_or("");
    let at = if engine.lg3.calls.is_empty() {
        at + engine.debug.source_offset
    } else {
        at
    };
    let mut frame = engine
        .lg3
        .calls
        .last()
        .map_or_else(String::new, |c| c.0.clone());
    if let Some(name) = frame.strip_prefix("::")
        && let Some(path) = &engine.document_path
    {
        frame = format!("{}::{name}", path.display());
    }
    Location {
        frame,
        depth: engine.lg3.calls.len(),
        line: syntax::Diagnostic::new(source, at, String::new()).line,
    }
}

fn debug_drain_queued_ops(engine: &mut Engine) {
    let Some(host) = engine.host_io.clone() else {
        return;
    };
    let ops = match host.lock() {
        Ok(mut host) => host.take_debug_breakpoint_ops(),
        Err(_) => return,
    };
    for op in ops {
        let _ = debug_apply_breakpoint_op(engine, op);
    }
}

/// Called only when armed. Repeated hooks for an if/while header or multiple
/// statements on one physical line are one debugger location. Visiting another
/// line resets that suppression, so loop bodies stop again each iteration.
#[cold]
pub(super) fn debug_hook(engine: &mut Engine, at: usize) -> Result<()> {
    if engine.debug.quitting {
        return Err(QUIT.into());
    }
    if engine.debug.bp_ops_pending.swap(false, Ordering::AcqRel) {
        debug_drain_queued_ops(engine);
    }
    if !engine.debug.armed
        || engine.debug.paused
        || engine.debug.suppressed
        || engine.lg3_eval_active()
        || engine.parfor_record.is_some()
    {
        return Ok(());
    }
    let echo = engine.debug.frame_echoing;
    if engine.debug.unavailable && !echo {
        return Ok(());
    }
    let location = debug_location(engine, at);
    if engine.debug.last.as_ref() == Some(&location) {
        return Ok(());
    }
    engine.debug.last = Some(location.clone());
    let (stepped, breakpoint) = if engine.debug.unavailable {
        (false, false)
    } else {
        let stepped = if let Some(step) = &mut engine.debug.step {
            if step.mode == StepMode::In && location.depth > step.depth {
                true
            } else if location.depth < step.depth
                || (location.depth == step.depth && location.line != step.line)
            {
                step.line = location.line;
                step.remaining -= 1;
                step.remaining == 0
            } else {
                false
            }
        } else {
            false
        };
        // Plain dbstep skips callee breakpoints; counted steps and step out do not.
        // A step target itself stops regardless of a conditional breakpoint there.
        let skip_breakpoint = engine
            .debug
            .step
            .is_some_and(|step| step.skip_callee_breakpoints && location.depth > step.depth);
        let breakpoint = if let Some((file, _)) = location
            .frame
            .rsplit_once("::")
            .filter(|(f, _)| !f.is_empty() && !skip_breakpoint)
        {
            let path = engine.debug.canonical_file(file);
            engine
                .debug
                .breakpoints
                .get(&(path, location.line))
                .is_some_and(|b| b.enabled)
        } else {
            false
        };
        (stepped, breakpoint)
    };
    if echo || stepped || breakpoint {
        engine.debug.pending = Some(PendingStop {
            location,
            stepped,
            breakpoint,
            echo,
        });
        return Err(PAUSE.into());
    }
    Ok(())
}

/// Use the lexer's physical line convention, including bare CR and CRLF.
fn debug_line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut at = 0;
    while at < source.len() {
        let width = syntax::line_break_len(source.as_bytes(), at);
        if width == 0 {
            at += 1;
        } else {
            at += width;
            starts.push(at);
        }
    }
    starts
}

/// Evaluate only after the hook yields its buffer. Guard nested entry and keep
/// the stopped frame's source byte and diagnostic state even if a condition
/// calls a function. A breakpoint reached before the step target still tests
/// its condition; only the step target itself ignores that condition.
fn debug_condition(engine: &mut Engine, location: &Location, out: &mut Execution) -> Result<bool> {
    let condition = location.frame.rsplit_once("::").and_then(|(file, _)| {
        let path = engine.debug.canonical.get(file)?;
        engine
            .debug
            .breakpoints
            .get(&(path.clone(), location.line))?
            .condition
            .clone()
    });
    let Some(condition) = condition else {
        return Ok(true);
    };
    let raised = engine.raised.take();
    let failure = engine.functions.failure.take();
    let diagnostic = engine.file_diagnostic.take();
    let byte = engine.lg3.byte;
    engine.debug.paused = true;
    engine.lg3_eval_begin();
    let result = engine
        .eval(&condition, None, out)
        .and_then(|value| match value {
            Value::Logical(ref m) if m.len() == 1 => engine.truth(&value),
            Value::Container(crate::Array::Logical(ref m)) if m.len() == 1 => engine.truth(&value),
            _ => Err("Breakpoint condition must evaluate to a logical scalar.".into()),
        });
    engine.lg3_eval_end();
    engine.debug.paused = false;
    engine.lg3.byte = byte;
    engine.debug.last = Some(location.clone());
    engine.raised = raised;
    engine.functions.failure = failure;
    engine.file_diagnostic = diagnostic;
    result.map_err(|error| {
        if engine.is_catchable(&error) {
            format!(
                "Error evaluating breakpoint condition: {}",
                error.strip_prefix("Error: ").unwrap_or(&error)
            )
        } else {
            error
        }
    })
}

/// The control_step error is the hook's pause request (not a real failure).
pub(super) fn debug_pausing(error: &str) -> bool {
    error == PAUSE
}

fn debug_quit(engine: &mut Engine, cancelled: bool) -> String {
    engine.debug.quitting = true;
    engine.debug.rearm();
    engine.debug.cancelled |= cancelled;
    QUIT.into()
}

/// Consume only the private pause signal. Other errors retain their existing
/// propagation. The pause uses the caller's buffer so normal output precedes
/// the location and K>> commands, even for hosts without streaming output.
#[cold]
pub(super) fn debug_pause(engine: &mut Engine, error: String, out: &mut Execution) -> Result<()> {
    if error != PAUSE {
        return Err(error);
    }
    let pending = engine
        .debug
        .pending
        .take()
        .expect("debugger pause location");
    if pending.echo {
        let source = debug_source(engine).unwrap_or("");
        let starts = debug_line_starts(source);
        let start = starts
            .get(pending.location.line.saturating_sub(1))
            .copied()
            .unwrap_or(source.len());
        let text = source[start..].split(['\r', '\n']).next().unwrap_or("");
        engine.emit(out, text.to_owned())?;
    }
    if pending.stepped || (pending.breakpoint && debug_condition(engine, &pending.location, out)?) {
        debug_stop(engine, pending.location, out)?;
    }
    // control_step yielded before cancellation/budget accounting. Retry the
    // same location: `last` suppresses a second stop, and the original hook
    // performs its normal accounting exactly once.
    let mut byte = engine.lg3.byte;
    engine.control_step(byte, &mut byte)
}

fn debug_host_pauses(engine: &Engine) -> bool {
    engine
        .host_io
        .as_ref()
        .is_some_and(|host| host.lock().is_ok_and(|host| host.supports_debug_pause()))
}

/// Stop at `location` (a breakpoint, a step target or a `keyboard` call) and
/// serve K>> until the run resumes. A host that cannot pause shows only the
/// warning, once per run, and the run continues.
fn debug_stop(engine: &mut Engine, location: Location, out: &mut Execution) -> Result<()> {
    // Any stop ends a pending step, also one reached inside a stepped-over call.
    engine.debug.step = None;
    if !debug_host_pauses(engine) {
        engine.debug.unavailable = true;
        engine.debug.rearm();
        engine.debug.last = Some(location);
        return engine.emit(out, WARNING.into());
    }
    engine.debug.paused = true;
    let result = debug_loop(engine, &location, out);
    engine.debug.paused = false;
    engine.debug.resume = None;
    engine.debug.rearm();
    if let Some(host) = engine.host_io.clone()
        && let Ok(mut host) = host.lock()
    {
        host.debug_resumed();
    }
    result?;
    // K>> commands that call functions reset `last`; this stop is still the
    // current location.
    engine.debug.last = Some(location);
    Ok(())
}

fn debug_loop(engine: &mut Engine, location: &Location, out: &mut Execution) -> Result<()> {
    engine.debug.selected_depth = Some(location.depth);
    engine.debug.selected_ws_slot = None;
    let result = debug_loop_inner(engine, location, out);
    debug_restore_stopped_frame(engine);
    result
}

fn debug_loop_inner(engine: &mut Engine, location: &Location, out: &mut Execution) -> Result<()> {
    if engine.cancel.load(Ordering::Relaxed) {
        return Err(debug_quit(engine, true));
    }
    let (file, name) = location
        .frame
        .rsplit_once("::")
        .unwrap_or(("", "Command Window"));
    let label = if file.is_empty() {
        format!("In {name} at line {}", location.line)
    } else {
        format!("In {name} ({file}) at line {}", location.line)
    };
    engine.emit(out, label)?;
    let source = debug_source(engine).unwrap_or("");
    let starts = debug_line_starts(source);
    let start = starts
        .get(location.line - 1)
        .copied()
        .unwrap_or(source.len());
    let text = source[start..].split(['\r', '\n']).next().unwrap_or("");
    engine.emit(out, format!("{}   {text}", location.line))?;
    let mut emit_state = true;
    loop {
        if engine.cancel.load(Ordering::Relaxed) {
            return Err(debug_quit(engine, true));
        }
        let queued_ops = match engine.host_io.clone() {
            Some(host) => host
                .lock()
                .map_err(|_| "The console host failed".to_owned())?
                .take_debug_breakpoint_ops(),
            None => Vec::new(),
        };
        for op in queued_ops {
            let _ = debug_apply_breakpoint_op(engine, op);
        }
        if emit_state {
            engine.hostio_show_output(out)?;
            let stack = debug_stack(engine);
            let variables = debug_variables(engine);
            let breakpoints = debug_breakpoints(engine);
            if let Some(host) = engine.host_io.clone() {
                let mut host = host
                    .lock()
                    .map_err(|_| "The console host failed".to_owned())?;
                host.debug_breakpoints_changed(&breakpoints);
                host.debug_state(&stack, &variables);
            }
        }
        emit_state = true;
        let line = match engine.host_io.clone() {
            Some(host) => {
                let mut host = host
                    .lock()
                    .map_err(|_| "The console host failed".to_owned())?;
                host.debug_read("K>> ")
            }
            None => None,
        };
        if engine.cancel.load(Ordering::Relaxed) {
            return Err(debug_quit(engine, true));
        }
        let Some(line) = line else {
            // The end of the host's K>> input, not a host that cannot pause:
            // continue without a warning and do not stop again in this run.
            engine.debug.unavailable = true;
            return Ok(());
        };
        let (pending_ops, pending_hovers) = match engine.host_io.clone() {
            Some(host) => {
                let mut host = host
                    .lock()
                    .map_err(|_| "The console host failed".to_owned())?;
                (
                    host.take_debug_breakpoint_ops(),
                    host.take_debug_hover_requests(),
                )
            }
            None => (Vec::new(), Vec::new()),
        };
        let had_ops = !pending_ops.is_empty();
        let had_hovers = !pending_hovers.is_empty();
        for op in pending_ops {
            let _ = debug_apply_breakpoint_op(engine, op);
        }
        for (id, expr) in pending_hovers.into_iter().take(16) {
            let value = debug_hover_lookup(engine, &expr);
            if let Some(host) = engine.host_io.clone()
                && let Ok(mut host) = host.lock()
            {
                host.debug_hover_result(id, value);
            }
        }
        if (had_ops || had_hovers) && line.is_empty() {
            emit_state = had_ops;
            continue;
        }
        if line.len() > 1_000_000 || line.contains('\0') {
            engine.emit(
                out,
                "Error: Debugger command exceeds 1000000 bytes or contains NUL.".into(),
            )?;
            continue;
        }
        // Eval in the active workspace; never Engine::execute, which resets
        // run budgets, function lookup and the execution stack. Suppress nested
        // debugger entry, including functions called from K>>.
        let raised = engine.raised.take();
        let failure = engine.functions.failure.take();
        let diagnostic = engine.file_diagnostic.take();
        let error_seen = engine.debug.error_seen;
        let result = engine.langx_run(&line, false, out);
        engine.raised = raised;
        engine.functions.failure = failure;
        engine.file_diagnostic = diagnostic;
        engine.debug.error_seen = error_seen;
        if engine.cancel.load(Ordering::Relaxed) {
            return Err(debug_quit(engine, true));
        }
        if engine.debug.quitting {
            return Err(QUIT.into());
        }
        if let Some(resume) = engine.debug.resume.take() {
            engine.debug.step = match resume {
                Resume::Continue => None,
                // The unnamed workspace and its first named frame are both
                // top-level: stepping out there is continue.
                Resume::Step {
                    mode: StepMode::Out,
                    ..
                } if location.depth <= 1 => None,
                Resume::Step {
                    mode,
                    count,
                    skip_callee_breakpoints,
                } => Some(StepOver {
                    depth: if mode == StepMode::Out {
                        location.depth - 1
                    } else {
                        location.depth
                    },
                    line: if mode == StepMode::Out {
                        0
                    } else {
                        location.line
                    },
                    remaining: count,
                    mode,
                    skip_callee_breakpoints,
                }),
            };
            return Ok(());
        }
        if let Err(message) = result {
            if !engine.is_catchable(&message) {
                return Err(message);
            }
            let message = message.strip_prefix("Error: ").unwrap_or(&message);
            engine.emit(out, format!("Error: {message}"))?;
        }
    }
}

pub(super) fn debug_resuming(engine: &Engine) -> bool {
    engine.debug.resume.is_some()
}

/// Event stops run immediately, while the originating workspace is alive.
#[cold]
pub(super) fn debug_event(
    engine: &mut Engine,
    kind: &str,
    id: &str,
    at: usize,
    out: &mut Execution,
) -> Result<()> {
    if engine.debug.paused
        || engine.debug.unavailable
        || engine.debug.suppressed
        || engine.debug.quitting
        || engine.lg3_eval_active()
        || engine.parfor_record.is_some()
    {
        return Ok(());
    }
    if !engine
        .debug
        .events
        .get(kind)
        .is_some_and(|ids| ids.is_empty() || ids.contains(id))
    {
        return Ok(());
    }
    let location = debug_location(engine, at);
    debug_stop(engine, location, out)
}

#[cold]
pub(super) fn debug_error(
    engine: &mut Engine,
    message: &str,
    at: usize,
    out: &mut Execution,
) -> Result<()> {
    if engine.debug.error_seen
        || engine.debug.paused
        || engine.debug.suppressed
        || engine.lg3_eval_active()
        || engine.parfor_record.is_some()
        || !engine.is_catchable(message)
    {
        return Ok(());
    }
    engine.debug.error_seen = true;
    let kind = if engine.try_depth > 0 {
        "caught error"
    } else {
        "error"
    };
    let (text, id) = engine.failure_text(message);
    if !engine
        .debug
        .events
        .get(kind)
        .is_some_and(|ids| ids.is_empty() || ids.contains(&id))
    {
        return Ok(());
    }
    if !engine.debug.unavailable && debug_host_pauses(engine) {
        engine.emit(
            out,
            format!("Error: {}", text.strip_prefix("Error: ").unwrap_or(&text)),
        )?;
    }
    match debug_event(engine, kind, &id, at, out) {
        Err(e) if e == QUIT && kind == "error" && !engine.debug.cancelled => {
            engine.debug.quitting = false;
            engine.debug.rearm();
            Ok(())
        }
        result => result,
    }
}

#[cold]
pub(super) fn debug_nonfinite(engine: &mut Engine, expr: &Expr, value: &Value) {
    if engine.debug.paused
        || !matches!(expr, Expr::Binary(op, ..) if matches!(op,
        syntax::Token::Plus | syntax::Token::Minus | syntax::Token::Star | syntax::Token::Slash |
        syntax::Token::Backslash | syntax::Token::Power | syntax::Token::DotStar |
        syntax::Token::DotSlash | syntax::Token::DotBackslash | syntax::Token::DotPower))
    {
        return;
    }
    let found = match value {
        Value::Matrix(m) | Value::Container(crate::Array::Numeric(m)) => {
            m.data().iter().any(|x| !x.is_finite())
        }
        Value::Complex(m) | Value::Container(crate::Array::Complex(m)) => m
            .data()
            .iter()
            .any(|x| !x.re.is_finite() || !x.im.is_finite()),
        _ => false,
    };
    engine.debug.nonfinite |= found;
}

/// Debugger builtin dispatch; statement-form dbstatus requests display separately.
pub(super) fn debug_call(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    if debug_is_browser(engine)
        && matches!(
            name,
            "dbstop" | "dbclear" | "dbcont" | "dbstep" | "dbquit" | "dbup" | "dbdown" | "keyboard"
        )
    {
        return Err(engine.raise(
            format!("{name} is not available in the browser"),
            "matrust:debugger:browser".into(),
        ));
    }
    match name {
        "dbstop" | "dbclear" => forms::debug_change(engine, name, args)?,
        "dbstatus" => return debug_status(engine, args, false, out),
        "dbtype" => forms::debug_type(engine, args, out)?,
        "echo" => forms::debug_echo(engine, args)?,
        "keyboard" => {
            if !args.is_empty() {
                return Err("keyboard does not accept arguments.".into());
            }
            // Pause at this statement, in its own frame and workspace; the
            // statement after it runs on dbcont. No pause from a K>> command,
            // during dbquit unwinding, in evalc, or in any parfor body.
            if !engine.debug.paused
                && !engine.debug.unavailable
                && !engine.debug.quitting
                && !engine.debug.suppressed
                && engine.parfor_record.is_none()
            {
                let location = debug_location(engine, engine.lg3.byte);
                debug_stop(engine, location, out)?;
            }
        }
        "dbcont" | "dbstep" | "dbquit" => {
            if name != "dbstep" && !args.is_empty() {
                return Err(format!("Only {name} without arguments is supported yet."));
            }
            if !engine.debug.paused {
                return Err(format!(
                    "The {} command can only be used in debug mode.",
                    name.to_ascii_uppercase()
                ));
            }
            if name == "dbquit" {
                return Err(debug_quit(engine, false));
            }
            engine.debug.resume = Some(if name == "dbstep" {
                debug_step_request(engine, args)?
            } else {
                Resume::Continue
            });
            return Err(RESUME.into());
        }
        "dbup" | "dbdown" => {
            if !engine.debug.paused {
                return Err(format!(
                    "The {} command can only be used in debug mode.",
                    name.to_ascii_uppercase()
                ));
            }
            let count = debug_frame_count(engine, name, args)?;
            let targets = debug_frame_targets(engine);
            let current = targets
                .iter()
                .position(|t| Some(t.depth) == engine.debug.selected_depth);
            let next_idx = if name == "dbup" {
                match current {
                    Some(idx) if idx + 1 >= targets.len() => {
                        engine.emit(out, "Cannot dbup. Already at top of stack.".into())?;
                        return Ok(Value::Void);
                    }
                    Some(idx) => Some((idx + count).min(targets.len() - 1)),
                    None if !targets.is_empty() => Some((count - 1).min(targets.len() - 1)),
                    None => {
                        engine.emit(out, "Cannot dbup. Already at top of stack.".into())?;
                        return Ok(Value::Void);
                    }
                }
            } else {
                match current {
                    Some(0) | None => {
                        engine.emit(out, "Cannot dbdown. Already at bottom of stack.".into())?;
                        return Ok(Value::Void);
                    }
                    Some(idx) => Some(idx.saturating_sub(count)),
                }
            };
            if let Some(idx) = next_idx {
                let target = &targets[idx];
                let msg = format!("In workspace belonging to {}.", target.name);
                debug_select_target(engine, target)?;
                engine.emit(out, msg)?;
            }
        }
        _ => unreachable!("debugger builtin dispatch"),
    }
    Ok(Value::Void)
}

fn debug_frame_count(engine: &Engine, name: &str, args: &[Value]) -> Result<usize> {
    let value = match args {
        [] => return Ok(1),
        [value] => value,
        _ => return Err(format!("{name} accepts at most one argument.")),
    };
    let invalid = || format!("{name} requires a positive integer frame count.");
    let text = match value {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(crate::Array::Character(c)) if c.is_text_row() => {
            Some(c.to_utf8(&engine.cancel)?)
        }
        _ => None,
    };
    let number = if let Some(text) = text {
        text.parse::<f64>().map_err(|_| invalid())?
    } else {
        match value {
            Value::Matrix(m) | Value::Container(crate::Array::Numeric(m)) if m.len() == 1 => {
                m.data()[0]
            }
            Value::Container(crate::Array::Typed(a)) if a.len() == 1 => a.to_matrix()?.data()[0],
            _ => return Err(invalid()),
        }
    };
    if !number.is_finite() || number < 1. || number.fract() != 0. || number >= usize::MAX as f64 {
        return Err(invalid());
    }
    Ok(number as usize)
}

fn debug_step_request(engine: &Engine, args: &[Value]) -> Result<Resume> {
    let value = match args {
        [] => {
            return Ok(Resume::Step {
                mode: StepMode::Over,
                count: 1,
                skip_callee_breakpoints: true,
            });
        }
        [value] => value,
        _ => return Err("dbstep accepts at most one argument.".into()),
    };
    let invalid = || "dbstep requires 'in', 'out', or a positive integer line count.".to_owned();
    let text = match value {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(crate::Array::Character(c)) if c.is_text_row() => {
            Some(c.to_utf8(&engine.cancel)?)
        }
        _ => None,
    };
    let number = if let Some(text) = text {
        match text.as_str() {
            "in" => {
                return Ok(Resume::Step {
                    mode: StepMode::In,
                    count: 1,
                    skip_callee_breakpoints: false,
                });
            }
            "out" => {
                return Ok(Resume::Step {
                    mode: StepMode::Out,
                    count: 1,
                    skip_callee_breakpoints: false,
                });
            }
            _ => text.parse::<f64>().map_err(|_| invalid())?,
        }
    } else {
        match value {
            Value::Matrix(m) | Value::Container(crate::Array::Numeric(m)) if m.len() == 1 => {
                m.data()[0]
            }
            Value::Container(crate::Array::Typed(a)) if a.len() == 1 => a.to_matrix()?.data()[0],
            _ => return Err(invalid()),
        }
    };
    if !number.is_finite() || number < 1. || number.fract() != 0. || number >= u64::MAX as f64 {
        return Err(invalid());
    }
    Ok(Resume::Step {
        mode: StepMode::Over,
        count: number as u64,
        skip_callee_breakpoints: false,
    })
}

#[cfg(test)]
mod debug_ui_api_tests {
    use super::*;

    #[test]
    fn breakpoint_api_sets_snaps_disables_syncs_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.m");
        std::fs::write(&file, "% comment\n\na = 1;\nb = 2;\nc = a + b;\n").unwrap();
        let canonical = std::fs::canonicalize(&file).unwrap();
        let mut engine = Engine::default();
        engine.set_current_folder(dir.path()).unwrap();

        // Non-executable line 1 snaps to line 3.
        let bp = debug_set_breakpoint(&mut engine, &file, 1, "", true).unwrap();
        assert_eq!(bp.file, canonical);
        assert_eq!(bp.line, 3);
        assert!(bp.enabled);
        assert_eq!(debug_breakpoints(&engine).len(), 1);

        // dbstatus reports the active breakpoint on line 3.
        let out = engine.execute("dbstatus").unwrap();
        assert!(
            out.output.iter().any(|l| l.contains("line 3")),
            "{:?}",
            out.output
        );

        // Disabling hides it from dbstatus but preserves it in debug_breakpoints.
        assert!(debug_set_breakpoint_enabled(&mut engine, &file, 3, false).unwrap());
        let bps = debug_breakpoints(&engine);
        assert_eq!(bps.len(), 1);
        assert!(!bps[0].enabled);
        let out = engine.execute("dbstatus").unwrap();
        assert!(out.output.is_empty(), "{:?}", out.output);

        // Re-enabling with a condition updates it and shows in dbstatus.
        let bp = debug_set_breakpoint(&mut engine, &file, 3, "a > 0", true).unwrap();
        assert_eq!(bp.condition, "a > 0");
        assert!(bp.enabled);
        let out = engine.execute("dbstatus").unwrap();
        assert!(
            out.output.iter().any(|l| l.contains("if a > 0")),
            "{:?}",
            out.output
        );

        // SyncFile replaces and snaps entries.
        let synced = debug_sync_file_breakpoints(
            &mut engine,
            &file,
            &[(2, "".into(), true), (5, "b == 2".into(), false)],
        )
        .unwrap();
        assert_eq!(synced.len(), 2);
        assert_eq!(synced[0].line, 3);
        assert_eq!(synced[1].line, 5);
        assert!(!synced[1].enabled);

        // Clear single and clear file.
        assert!(debug_clear_breakpoint(&mut engine, &file, 3).unwrap());
        assert_eq!(debug_breakpoints(&engine).len(), 1);
        assert_eq!(debug_clear_file_breakpoints(&mut engine, &file).unwrap(), 1);
        assert!(debug_breakpoints(&engine).is_empty());
    }
}
