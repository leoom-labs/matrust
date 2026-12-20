//! Desktop debugger UI state: pause snapshots, current-line reveal,
//! gutter breakpoint model, line-edit tracking, and two-way engine sync.
use super::{Workspace, editor, tokens, worker};
use eframe::egui;
use matrust::{
    DebugBreakpoint, DebugBreakpointOp, DebugFrame, DebugHoverValue, DebugStack, DebugVariable,
    document::{self, Document},
    session,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

const HOVER_DELAY_SECS: f64 = 0.4;
const MAX_HOVER_CACHE: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct HoverTarget {
    pub doc_id: u64,
    pub expr: String,
    pub pos: egui::Pos2,
    pub since: f64,
}

#[derive(Default)]
pub(super) struct HoverState {
    pub generation: u64,
    pub target: Option<HoverTarget>,
    pub cache: BTreeMap<String, Option<DebugHoverValue>>,
    pub in_flight: Option<(u64, String, u64)>,
    pub next_request_id: u64,
    pub seen_this_frame: bool,
}

impl HoverState {
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.target = None;
        self.cache.clear();
        self.in_flight = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UiBreakpoint {
    pub line: usize,
    pub condition: String,
    pub enabled: bool,
    /// False when the engine rejected the line as having no executable line at or after it.
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BreakpointTarget {
    File(PathBuf),
    Unsaved(u64),
}

#[derive(Clone, Debug)]
pub(super) struct ConditionDialog {
    pub target: BreakpointTarget,
    pub line: usize,
    pub text: String,
    pub focus: bool,
    pub error: String,
}

/// Latest pause snapshot from the engine (stack, selected frame, variables).
/// Stored in UI state for piece 10 (toolbar, stack box, Workspace frame, hover tips).
#[derive(Clone, Debug, Default)]
pub(super) struct PauseSnapshot {
    pub stack: Option<DebugStack>,
    pub variables: Vec<DebugVariable>,
}

/// One-shot temporary breakpoint created by Run to Cursor.
#[derive(Clone, Debug)]
pub(super) struct TempBreakpoint {
    pub file: PathBuf,
    pub requested_line: usize,
    pub actual_line: usize,
    pub existing_lines: BTreeSet<usize>,
    pub restore: Option<UiBreakpoint>,
    pub resumed: bool,
}

#[derive(Default)]
pub(super) struct State {
    pub paused: bool,
    pub snapshot: PauseSnapshot,
    /// Top (stopped) frame location; paints the solid green arrow.
    pub current_location: Option<(PathBuf, usize)>,
    /// Selected caller frame location (when `stack.selected > 0`); paints the hollow arrow.
    pub selected_caller_location: Option<(PathBuf, usize)>,
    /// Last revealed location (selected caller if any, else top frame).
    pub viewed_location: Option<(PathBuf, usize)>,
    pub reveal_location: Option<(PathBuf, usize)>,
    pub temp_breakpoint: Option<TempBreakpoint>,
    pub by_file: BTreeMap<PathBuf, Vec<UiBreakpoint>>,
    pub by_doc: BTreeMap<u64, Vec<UiBreakpoint>>,
    /// Files that currently have at least one breakpoint in the engine.
    pub engine_files: BTreeSet<PathBuf>,
    pub pending_ops: Vec<DebugBreakpointOp>,
    pub ops_sent: u64,
    pub ops_acked: u64,
    pub condition_dialog: Option<ConditionDialog>,
    pub hover: HoverState,
}

pub(super) fn canonical_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn frame_location(frame: &DebugFrame) -> Option<(PathBuf, usize)> {
    if frame.file.is_empty() || frame.line == 0 {
        return None;
    }
    Some((canonical_key(Path::new(&frame.file)), frame.line))
}

fn line_at_char(text: &str, char_idx: usize) -> usize {
    1 + text.chars().take(char_idx).filter(|&c| c == '\n').count()
}

fn sort_and_dedup(list: &mut Vec<UiBreakpoint>) {
    list.sort_by_key(|b| b.line);
    let mut out: Vec<UiBreakpoint> = Vec::with_capacity(list.len());
    for bp in list.drain(..) {
        if let Some(last) = out.last_mut()
            && last.line == bp.line
        {
            *last = bp;
        } else {
            out.push(bp);
        }
    }
    *list = out;
}

pub(super) fn apply_line_edits_to_list(list: &mut Vec<UiBreakpoint>, edits: &[editor::LineEdit]) {
    if list.is_empty() || edits.is_empty() {
        return;
    }
    for edit in edits {
        match *edit {
            editor::LineEdit::Insert {
                line,
                at_line_start,
                added_lines,
            } => {
                if added_lines == 0 {
                    continue;
                }
                for bp in list.iter_mut() {
                    if bp.line > line || (at_line_start && bp.line == line) {
                        bp.line = bp.line.saturating_add(added_lines);
                    }
                }
            }
            editor::LineEdit::Delete {
                start_line,
                at_line_start,
                removed_lines,
                ends_with_newline,
            } => {
                if removed_lines == 0 {
                    continue;
                }
                let end_line = start_line.saturating_add(removed_lines);
                for bp in list.iter_mut() {
                    if bp.line > end_line {
                        bp.line = bp.line.saturating_sub(removed_lines).max(1);
                    } else if (bp.line == end_line && ends_with_newline)
                        || bp.line > start_line
                        || (at_line_start && bp.line == start_line)
                    {
                        bp.line = start_line.max(1);
                    }
                }
            }
        }
    }
    sort_and_dedup(list);
}

impl State {
    pub(super) fn markers_for_document(&self, doc: &Document) -> Vec<editor::GutterMarker> {
        let doc_key = doc.path.as_deref().map(canonical_key);
        let list = match doc_key.as_ref() {
            Some(key) => self.by_file.get(key),
            None => self.by_doc.get(&doc.id),
        };
        let hidden_temp = self.temp_breakpoint.as_ref().and_then(|tb| {
            let key = doc_key.as_ref()?;
            if tb.restore.is_none() && (document::same_path(key, &tb.file) || *key == tb.file) {
                Some(tb.actual_line)
            } else {
                None
            }
        });
        list.map(|bps| {
            bps.iter()
                .filter(|bp| hidden_temp != Some(bp.line))
                .map(|bp| editor::GutterMarker {
                    line: bp.line,
                    condition: bp.condition.clone(),
                    enabled: bp.enabled,
                    valid: bp.valid,
                })
                .collect()
        })
        .unwrap_or_default()
    }

    pub(super) fn current_line_for_document(&self, doc: &Document) -> Option<usize> {
        if !self.paused {
            return None;
        }
        let (cur_path, cur_line) = self.current_location.as_ref()?;
        let doc_path = doc.path.as_deref()?;
        if document::same_path(doc_path, cur_path) || canonical_key(doc_path) == *cur_path {
            Some(*cur_line)
        } else {
            None
        }
    }

    pub(super) fn caller_line_for_document(&self, doc: &Document) -> Option<usize> {
        if !self.paused {
            return None;
        }
        let (caller_path, caller_line) = self.selected_caller_location.as_ref()?;
        let doc_path = doc.path.as_deref()?;
        if document::same_path(doc_path, caller_path) || canonical_key(doc_path) == *caller_path {
            Some(*caller_line)
        } else {
            None
        }
    }

    pub(super) fn paused_frame_label(&self) -> String {
        if let Some(frame) = self
            .snapshot
            .stack
            .as_ref()
            .and_then(|stack| stack.selected.and_then(|idx| stack.frames.get(idx)))
        {
            return frame.name.clone();
        }
        "base".to_owned()
    }

    pub(super) fn apply_engine_breakpoints(
        &mut self,
        engine_bps: Vec<DebugBreakpoint>,
        dirty_files: &BTreeSet<PathBuf>,
    ) {
        let mut grouped: BTreeMap<PathBuf, Vec<UiBreakpoint>> = BTreeMap::new();
        for bp in engine_bps {
            let key = canonical_key(&bp.file);
            grouped.entry(key).or_default().push(UiBreakpoint {
                line: bp.line,
                condition: bp.condition,
                enabled: bp.enabled,
                valid: true,
            });
        }
        for list in grouped.values_mut() {
            sort_and_dedup(list);
        }
        self.engine_files = grouped.keys().cloned().collect();
        // Keep dirty files' local breakpoints untouched; replace all clean files from engine truth.
        self.by_file.retain(|path, _| dirty_files.contains(path));
        for (path, list) in grouped {
            if !dirty_files.contains(&path) {
                self.by_file.insert(path, list);
            }
        }
    }

    pub(super) fn apply_line_edits(&mut self, doc: &Document, edits: &[editor::LineEdit]) {
        if edits.is_empty() {
            return;
        }
        let list = match doc.path.as_deref() {
            Some(path) => self.by_file.get_mut(&canonical_key(path)),
            None => self.by_doc.get_mut(&doc.id),
        };
        if let Some(list) = list {
            apply_line_edits_to_list(list, edits);
        }
    }

    pub(super) fn clear_pause(&mut self) {
        self.paused = false;
        self.current_location = None;
        self.selected_caller_location = None;
        self.viewed_location = None;
        self.reveal_location = None;
        self.snapshot = PauseSnapshot::default();
        self.hover.invalidate();
    }

    pub(super) fn record_hover(
        &mut self,
        ctx: &egui::Context,
        doc_id: u64,
        expr: String,
        pos: egui::Pos2,
    ) {
        self.hover.seen_this_frame = true;
        let now = ctx.input(|i| i.time);
        match &mut self.hover.target {
            Some(target) if target.doc_id == doc_id && target.expr == expr => {}
            _ => {
                self.hover.target = Some(HoverTarget {
                    doc_id,
                    expr,
                    pos,
                    since: now,
                });
            }
        }
    }
}

impl Workspace {
    pub(super) fn dirty_breakpoint_files(&self) -> BTreeSet<PathBuf> {
        self.documents
            .iter()
            .filter(|doc| doc.dirty)
            .filter_map(|doc| doc.path.as_deref().map(canonical_key))
            .collect()
    }

    fn dispatch_breakpoint_op(&mut self, op: DebugBreakpointOp) {
        if self.busy {
            if self.worker.debug_bp_ops.send(op).is_ok() {
                self.worker
                    .debug_bp_ops_pending
                    .store(true, std::sync::atomic::Ordering::Release);
                self.debug_ui.ops_sent = self.debug_ui.ops_sent.wrapping_add(1);
            }
        } else {
            self.debug_ui.pending_ops.push(op);
        }
    }

    pub(super) fn flush_debug_breakpoints(&mut self) {
        if self.busy || self.file_action_pending() {
            return;
        }
        if !self.debug_ui.pending_ops.is_empty() || self.debug_ui.ops_sent > self.debug_ui.ops_acked
        {
            let ops = std::mem::take(&mut self.debug_ui.pending_ops);
            self.submit(worker::Job::DebugBreakpoints(ops));
        }
    }

    pub(super) fn send_debug_command(&mut self, command: &str) -> bool {
        if !self.debug_ui.paused || !self.answer.waiting() {
            return false;
        }
        if let Some(text) = self.answer.answer(&mut self.console, command.to_owned()) {
            self.debug_ui.hover.invalidate();
            self.console_rows.invalidate();
            let _ = self.worker.answers.send(text);
            return true;
        }
        false
    }

    pub(super) fn clear_temp_breakpoint(&mut self) {
        let Some(tb) = self.debug_ui.temp_breakpoint.take() else {
            return;
        };
        if let Some(old) = tb.restore {
            if let Some(list) = self.debug_ui.by_file.get_mut(&tb.file) {
                list.retain(|b| b.line != tb.actual_line && b.line != old.line);
                list.push(old.clone());
                sort_and_dedup(list);
            }
            if tb.actual_line != old.line {
                self.dispatch_breakpoint_op(DebugBreakpointOp::Clear {
                    file: tb.file.clone(),
                    line: tb.actual_line,
                });
            }
            self.dispatch_breakpoint_op(DebugBreakpointOp::Set {
                file: tb.file,
                line: old.line,
                condition: old.condition,
                enabled: old.enabled,
            });
        } else {
            if let Some(list) = self.debug_ui.by_file.get_mut(&tb.file) {
                list.retain(|b| b.line != tb.actual_line);
                if list.is_empty() {
                    self.debug_ui.by_file.remove(&tb.file);
                }
            }
            self.dispatch_breakpoint_op(DebugBreakpointOp::Clear {
                file: tb.file,
                line: tb.actual_line,
            });
        }
    }

    fn run_to_cursor_target(&self, ctx: &egui::Context) -> Option<(PathBuf, usize)> {
        let (stopped_file, _) = self.debug_ui.current_location.as_ref()?;
        let doc_index = self.documents.iter().position(|doc| {
            doc.path.as_deref().is_some_and(|p| {
                document::same_path(p, stopped_file) || canonical_key(p) == *stopped_file
            })
        })?;
        let doc = &self.documents[doc_index];
        let char_idx = egui::text_edit::TextEditState::load(ctx, editor::id(doc.id))
            .and_then(|state| state.cursor.char_range())
            .map(|r| r.primary.index.0)
            .or_else(|| {
                self.selection
                    .as_ref()
                    .and_then(|(idx, range)| (*idx == doc_index).then_some(range.start))
            })?;
        let line = line_at_char(&doc.text, char_idx);
        Some((stopped_file.clone(), line))
    }

    pub(super) fn debug_run_to_cursor(&mut self, ctx: &egui::Context) {
        if !self.debug_ui.paused || !self.answer.waiting() {
            return;
        }
        let Some((file, line)) = self.run_to_cursor_target(ctx) else {
            self.status = "Place the cursor in the stopped file to Run to Cursor.".into();
            return;
        };
        let existing_bp = self
            .debug_ui
            .by_file
            .get(&file)
            .and_then(|list| list.iter().find(|b| b.line == line))
            .cloned();
        let already_active = existing_bp
            .as_ref()
            .is_some_and(|b| b.enabled && b.valid && b.condition.is_empty());
        if !already_active {
            let existing_lines: BTreeSet<usize> = self
                .debug_ui
                .by_file
                .get(&file)
                .map(|list| list.iter().map(|b| b.line).collect())
                .unwrap_or_default();
            self.debug_ui.temp_breakpoint = Some(TempBreakpoint {
                file: file.clone(),
                requested_line: line,
                actual_line: line,
                existing_lines,
                restore: existing_bp,
                resumed: false,
            });
            self.dispatch_breakpoint_op(DebugBreakpointOp::Set {
                file,
                line,
                condition: String::new(),
                enabled: true,
            });
        }
        self.send_debug_command("dbcont");
    }

    pub(super) fn select_debug_frame(&mut self, target_idx: usize) {
        let Some(stack) = self.debug_ui.snapshot.stack.as_ref() else {
            return;
        };
        let cur_idx = stack.selected.unwrap_or(stack.frames.len());
        if target_idx == cur_idx {
            if let Some(loc) = stack.frames.get(target_idx).and_then(frame_location) {
                self.debug_ui.reveal_location = Some(loc);
                self.reveal_paused_location();
            }
            return;
        }
        let cmd = if target_idx > cur_idx {
            let delta = target_idx - cur_idx;
            if delta == 1 {
                "dbup".to_owned()
            } else {
                format!("dbup {delta}")
            }
        } else {
            let delta = cur_idx - target_idx;
            if delta == 1 {
                "dbdown".to_owned()
            } else {
                format!("dbdown {delta}")
            }
        };
        self.send_debug_command(&cmd);
    }

    pub(super) fn debug_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        if !self.debug_ui.paused
            || !self.answer.waiting()
            || self.debug_ui.condition_dialog.is_some()
        {
            return false;
        }
        let command = ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::SHIFT, egui::Key::F5) {
                Some("dbquit")
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F5) {
                Some("dbcont")
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F10) {
                Some("dbstep")
            } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::F11) {
                Some("dbstep out")
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F11) {
                Some("dbstep in")
            } else {
                None
            }
        });
        if let Some(cmd) = command {
            self.send_debug_command(cmd);
            true
        } else {
            false
        }
    }

    pub(super) fn receive_debug_events(&mut self) {
        let dirty = self.dirty_breakpoint_files();
        while let Ok(event) = self.worker.debug_events.try_recv() {
            match event {
                worker::DebugEvent::Paused { stack, variables } => {
                    if self
                        .debug_ui
                        .temp_breakpoint
                        .as_ref()
                        .is_some_and(|tb| tb.resumed)
                    {
                        self.clear_temp_breakpoint();
                    }
                    let top_loc = stack.frames.first().and_then(frame_location);
                    let caller_loc = stack
                        .selected
                        .filter(|&idx| idx > 0)
                        .and_then(|idx| stack.frames.get(idx))
                        .and_then(frame_location);
                    let view_loc = caller_loc.clone().or_else(|| top_loc.clone());
                    if view_loc != self.debug_ui.viewed_location {
                        self.debug_ui.reveal_location = view_loc.clone();
                    }
                    self.debug_ui.paused = true;
                    self.debug_ui.current_location = top_loc;
                    self.debug_ui.selected_caller_location = caller_loc;
                    self.debug_ui.viewed_location = view_loc;
                    self.debug_ui.snapshot = PauseSnapshot {
                        stack: Some(stack),
                        variables,
                    };
                    self.debug_ui.hover.invalidate();
                }
                worker::DebugEvent::Breakpoints(bps, applied) => {
                    if let Some(tb) = &mut self.debug_ui.temp_breakpoint
                        && let Some(snapped) = bps
                            .iter()
                            .filter(|bp| {
                                canonical_key(&bp.file) == tb.file
                                    && bp.line >= tb.requested_line
                                    && !tb.existing_lines.contains(&bp.line)
                            })
                            .map(|bp| bp.line)
                            .min()
                    {
                        tb.actual_line = snapped;
                    }
                    self.debug_ui.ops_acked = self.debug_ui.ops_acked.max(applied);
                    self.debug_ui.apply_engine_breakpoints(bps, &dirty);
                }
                worker::DebugEvent::HoverResult { id, value } => {
                    if let Some((in_flight_id, expr, generation)) = &self.debug_ui.hover.in_flight
                        && *in_flight_id == id
                        && *generation == self.debug_ui.hover.generation
                    {
                        let expr = expr.clone();
                        self.debug_ui.hover.in_flight = None;
                        if self.debug_ui.hover.cache.len() >= MAX_HOVER_CACHE {
                            self.debug_ui.hover.cache.clear();
                        }
                        self.debug_ui.hover.cache.insert(expr, value);
                    }
                }
                worker::DebugEvent::Resumed => {
                    if let Some(tb) = &mut self.debug_ui.temp_breakpoint {
                        tb.resumed = true;
                    }
                    self.debug_ui.clear_pause();
                }
            }
        }
        self.reveal_paused_location();
    }

    pub(super) fn receive_debug_bp_sync(
        &mut self,
        sync: worker::DebugBpSyncResult,
        breakpoints: Vec<DebugBreakpoint>,
        applied: u64,
    ) {
        self.debug_ui.ops_acked = self.debug_ui.ops_acked.max(applied);
        let dirty = self.dirty_breakpoint_files();
        self.debug_ui.apply_engine_breakpoints(breakpoints, &dirty);
        for (file, line) in sync.rejected {
            let key = canonical_key(&file);
            if !dirty.contains(&key) {
                let list = self.debug_ui.by_file.entry(key).or_default();
                if !list.iter().any(|b| b.line == line) {
                    list.push(UiBreakpoint {
                        line,
                        condition: String::new(),
                        enabled: true,
                        valid: false,
                    });
                    sort_and_dedup(list);
                }
            }
        }
        if let Some(error) = sync.error {
            self.status = error;
        }
    }

    fn reveal_paused_location(&mut self) {
        let Some((path, line)) = self.debug_ui.reveal_location.take() else {
            return;
        };
        if let Some(index) = self.documents.iter().position(|doc| {
            doc.path
                .as_deref()
                .is_some_and(|p| document::same_path(p, &path))
        }) {
            let doc_id = self.documents[index].id;
            self.activate_script_index(index);
            self.reveal_editor();
            self.editor.scroll_to_line = Some((doc_id, line));
            return;
        }
        if let Ok(doc) = Document::open(&path) {
            let doc_id = doc.id;
            if self.has_startup_placeholder() {
                self.forget_script_editor(self.documents[0].id);
                self.documents[0] = doc;
                self.activate_script_index(0);
            } else if self.documents.len() < session::MAX_DOCUMENTS {
                self.documents.push(doc);
                self.activate_script_index(self.documents.len() - 1);
            } else {
                return;
            }
            self.reveal_editor();
            self.editor.scroll_to_line = Some((doc_id, line));
        }
    }

    pub(super) fn handle_gutter_action(&mut self, doc_index: usize, action: editor::GutterAction) {
        let Some(doc) = self.documents.get(doc_index) else {
            return;
        };
        let doc_id = doc.id;
        let path = doc.path.as_deref().map(canonical_key);
        let dirty = doc.dirty;
        let saved_clean = path.is_some() && !dirty;

        match action {
            editor::GutterAction::Toggle(line) => {
                let list = match &path {
                    Some(p) => self.debug_ui.by_file.entry(p.clone()).or_default(),
                    None => self.debug_ui.by_doc.entry(doc_id).or_default(),
                };
                if let Some(pos) = list.iter().position(|b| b.line == line) {
                    let was_valid = list[pos].valid;
                    list.remove(pos);
                    if saved_clean
                        && was_valid
                        && let Some(file) = path
                    {
                        self.dispatch_breakpoint_op(DebugBreakpointOp::Clear { file, line });
                    }
                } else {
                    list.push(UiBreakpoint {
                        line,
                        condition: String::new(),
                        enabled: true,
                        valid: saved_clean,
                    });
                    sort_and_dedup(list);
                    if saved_clean && let Some(file) = path {
                        self.dispatch_breakpoint_op(DebugBreakpointOp::Set {
                            file,
                            line,
                            condition: String::new(),
                            enabled: true,
                        });
                    }
                }
            }
            editor::GutterAction::EditCondition(line) => {
                let current = match &path {
                    Some(p) => self
                        .debug_ui
                        .by_file
                        .get(p)
                        .and_then(|l| l.iter().find(|b| b.line == line))
                        .map(|b| b.condition.clone())
                        .unwrap_or_default(),
                    None => self
                        .debug_ui
                        .by_doc
                        .get(&doc_id)
                        .and_then(|l| l.iter().find(|b| b.line == line))
                        .map(|b| b.condition.clone())
                        .unwrap_or_default(),
                };
                let target = match path {
                    Some(p) => BreakpointTarget::File(p),
                    None => BreakpointTarget::Unsaved(doc_id),
                };
                self.debug_ui.condition_dialog = Some(ConditionDialog {
                    target,
                    line,
                    text: current,
                    focus: true,
                    error: String::new(),
                });
            }
            editor::GutterAction::SetEnabled(line, enabled) => {
                let list = match &path {
                    Some(p) => self.debug_ui.by_file.get_mut(p),
                    None => self.debug_ui.by_doc.get_mut(&doc_id),
                };
                if let Some(bp) = list.and_then(|l| l.iter_mut().find(|b| b.line == line)) {
                    bp.enabled = enabled;
                    let valid = bp.valid;
                    if saved_clean
                        && valid
                        && let Some(file) = path
                    {
                        self.dispatch_breakpoint_op(DebugBreakpointOp::SetEnabled {
                            file,
                            line,
                            enabled,
                        });
                    }
                }
            }
            editor::GutterAction::Clear(line) => {
                let list = match &path {
                    Some(p) => self.debug_ui.by_file.get_mut(p),
                    None => self.debug_ui.by_doc.get_mut(&doc_id),
                };
                if let Some(list) = list
                    && let Some(pos) = list.iter().position(|b| b.line == line)
                {
                    let was_valid = list[pos].valid;
                    list.remove(pos);
                    if saved_clean
                        && was_valid
                        && let Some(file) = path
                    {
                        self.dispatch_breakpoint_op(DebugBreakpointOp::Clear { file, line });
                    }
                }
            }
            editor::GutterAction::ClearAll => {
                match &path {
                    Some(p) => {
                        self.debug_ui.by_file.remove(p);
                    }
                    None => {
                        self.debug_ui.by_doc.remove(&doc_id);
                    }
                }
                if saved_clean && let Some(file) = path {
                    self.dispatch_breakpoint_op(DebugBreakpointOp::ClearFile { file });
                }
            }
        }
    }

    pub(super) fn on_document_saved(
        &mut self,
        doc_id: u64,
        old_path: Option<&Path>,
        new_path: &Path,
        still_dirty: bool,
    ) {
        let new_key = canonical_key(new_path);
        let moved_unsaved = self.debug_ui.by_doc.remove(&doc_id);
        let moved_old = old_path
            .map(canonical_key)
            .filter(|old| *old != new_key)
            .and_then(|old| self.debug_ui.by_file.remove(&old));
        if let Some(bps) = moved_unsaved.or(moved_old) {
            let entry = self.debug_ui.by_file.entry(new_key.clone()).or_default();
            entry.extend(bps);
            sort_and_dedup(entry);
        }
        if still_dirty {
            return;
        }
        let entries: Vec<(usize, String, bool)> = self
            .debug_ui
            .by_file
            .get(&new_key)
            .map(|list| {
                list.iter()
                    .map(|b| (b.line, b.condition.clone(), b.enabled))
                    .collect()
            })
            .unwrap_or_default();
        let needs_sync = !entries.is_empty()
            || self.debug_ui.engine_files.contains(&new_key)
            || old_path.is_some_and(|p| self.debug_ui.engine_files.contains(&canonical_key(p)));
        if needs_sync {
            self.dispatch_breakpoint_op(DebugBreakpointOp::SyncFile {
                file: new_key,
                entries,
            });
        }
    }

    pub(super) fn debug_condition_modal(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.debug_ui.condition_dialog.take() else {
            return;
        };
        let mut keep_open = true;
        let mut apply = false;
        let shown = egui::Modal::new(egui::Id::new("breakpoint_condition")).show(ctx, |ui| {
            ui.set_max_width(360.);
            ui.label(tokens::title(
                ui.ctx(),
                format!("Breakpoint condition (line {})", dialog.line),
            ));
            ui.label("Stop when expression is true (blank for unconditional):");
            let edit = ui.add(
                egui::TextEdit::singleline(&mut dialog.text)
                    .id(egui::Id::new("breakpoint_condition_input"))
                    .char_limit(4096)
                    .desired_width(320.),
            );
            if dialog.focus {
                edit.request_focus();
                dialog.focus = false;
            }
            if !dialog.error.is_empty() {
                ui.colored_label(tokens::palette(ui.ctx()).error, &dialog.error);
            }
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() || enter {
                    apply = true;
                }
                if ui.button("Cancel").clicked() || escape {
                    keep_open = false;
                }
            });
        });
        if shown.should_close() {
            keep_open = false;
        }
        if apply {
            let trimmed = dialog.text.trim().to_owned();
            if !trimmed.is_empty()
                && let Err(err) = matrust::syntax::parse_expression(&trimmed)
            {
                dialog.error = err;
                self.debug_ui.condition_dialog = Some(dialog);
                return;
            }
            let line = dialog.line;
            match dialog.target {
                BreakpointTarget::File(ref file) => {
                    let is_dirty = self.dirty_breakpoint_files().contains(file);
                    let mut enabled = true;
                    if let Some(bp) = self
                        .debug_ui
                        .by_file
                        .get_mut(file)
                        .and_then(|l| l.iter_mut().find(|b| b.line == line))
                    {
                        bp.condition = trimmed.clone();
                        enabled = bp.enabled;
                    }
                    if !is_dirty {
                        self.dispatch_breakpoint_op(DebugBreakpointOp::Set {
                            file: file.clone(),
                            line,
                            condition: trimmed,
                            enabled,
                        });
                    }
                }
                BreakpointTarget::Unsaved(doc_id) => {
                    if let Some(bp) = self
                        .debug_ui
                        .by_doc
                        .get_mut(&doc_id)
                        .and_then(|l| l.iter_mut().find(|b| b.line == line))
                    {
                        bp.condition = trimmed;
                    }
                }
            }
            return;
        }
        if keep_open {
            self.debug_ui.condition_dialog = Some(dialog);
        }
    }

    pub(super) fn debug_hover_tooltip(&mut self, ctx: &egui::Context) {
        if !self.debug_ui.paused
            || !self.debug_ui.hover.seen_this_frame
            || self.debug_ui.condition_dialog.is_some()
        {
            self.debug_ui.hover.target = None;
            return;
        }
        let Some(target) = self.debug_ui.hover.target.clone() else {
            return;
        };
        let now = ctx.input(|i| i.time);
        let elapsed = now - target.since;
        if elapsed < HOVER_DELAY_SECS {
            ctx.request_repaint_after(Duration::from_secs_f64(
                (HOVER_DELAY_SECS - elapsed).max(0.01),
            ));
            return;
        }
        if let Some(cached) = self.debug_ui.hover.cache.get(&target.expr) {
            if let Some(val) = cached {
                egui::Area::new(egui::Id::new("debug_hover_tooltip"))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .fixed_pos(target.pos + egui::vec2(12., 16.))
                    .constrain(true)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_max_width(420.);
                            ui.label(egui::RichText::new(&val.header).monospace().strong());
                            if !val.preview.is_empty() {
                                ui.separator();
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&val.preview).monospace())
                                        .wrap(),
                                );
                            }
                        });
                    });
            }
            return;
        }
        let generation = self.debug_ui.hover.generation;
        let already_in_flight = self
            .debug_ui
            .hover
            .in_flight
            .as_ref()
            .is_some_and(|(_, expr, req_gen)| *expr == target.expr && *req_gen == generation);
        if !already_in_flight {
            self.debug_ui.hover.next_request_id =
                self.debug_ui.hover.next_request_id.wrapping_add(1);
            let id = self.debug_ui.hover.next_request_id;
            if self
                .worker
                .debug_hover_reqs
                .send((id, target.expr.clone()))
                .is_ok()
            {
                self.debug_ui.hover.in_flight = Some((id, target.expr, generation));
            }
        }
    }
}
