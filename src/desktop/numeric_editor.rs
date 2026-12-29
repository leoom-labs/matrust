//! Shared root/nested numeric grid. Payload work is delegated to one worker.
use super::variable_edit_job::{Action, Effect, Finished, Request, Token};
use super::*;
use crate::theme::ThemedScrollArea;
use matrust::{
    Array,
    variable_edit::{self, Rect, Target},
};

enum Intent {
    Submit(Action, Rect),
    RequestPaste,
    Undo,
    Redo,
}

/// Applying an entry publishes `to`; it is valid only while the variable is still `from`.
#[derive(Clone)]
struct Entry {
    from: Array,
    to: Array,
}
const UNDO_DEPTH: usize = 20;
const UNDO_BYTES: usize = 256 * 1024 * 1024;
const HISTORY_TRIMMED: &str =
    "Older variable edits were removed from undo history to stay within 256 MiB.";
const NO_UNDO: &str =
    "Edit applied. This change exceeds the 256 MiB undo limit and cannot be undone.";
#[derive(Default)]
struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    bytes: usize,
    touched: Option<std::time::Instant>,
}
impl History {
    // Walk the chain from oldest undo to furthest redo. Adjacent entries
    // normally share an endpoint. Count a new root after an external rebind,
    // and include the current root since a later clear can leave it here.
    fn retained_bytes(&self) -> usize {
        let mut bytes = 0usize;
        let mut previous: Option<&Array> = None;
        for (a, b) in self
            .undo
            .iter()
            .map(|e| (&e.to, &e.from))
            .chain(self.redo.iter().rev().map(|e| (&e.from, &e.to)))
        {
            if previous.is_none_or(|value| !value.same_snapshot(a)) {
                bytes = bytes.saturating_add(a.retained_bytes());
            }
            bytes = bytes
                .saturating_add(b.retained_bytes())
                .saturating_add(std::mem::size_of::<Entry>());
            previous = Some(b);
        }
        bytes
    }
}

// Called only on successful publication. Cache sizes of inactive variables
// so the common path only visits one small counter per edited variable.
fn limit_history(
    histories: &mut BTreeMap<String, History>,
    name: &str,
    limit: usize,
) -> Option<&'static str> {
    let active = histories.get_mut(name)?;
    active.touched = Some(std::time::Instant::now());
    active.bytes = active.retained_bytes();
    let mut trimmed = active.bytes > limit;
    while active.bytes > limit && active.undo.len() > 1 {
        active.undo.remove(0);
        active.bytes = active.retained_bytes();
    }
    // A single oversized edit must not evict unrelated variables.
    if active.bytes > limit {
        histories.remove(name);
        return Some(NO_UNDO);
    }
    let mut used = histories.values().map(|h| h.bytes).sum::<usize>();
    if used > limit {
        let mut older: Vec<_> = histories
            .iter()
            .filter(|(key, _)| key.as_str() != name)
            .map(|(key, h)| (h.touched, key.clone()))
            .collect();
        older.sort_unstable();
        for (_, key) in older {
            used -= histories.remove(&key).unwrap().bytes;
            trimmed = true;
            if used <= limit {
                break;
            }
        }
    }
    trimmed.then_some(HISTORY_TRIMMED)
}
/// What the one running worker job means for the history.
#[derive(Default)]
enum Inflight {
    #[default]
    Read,
    Edit(Array),
    Undo(Entry),
    Redo(Entry),
}
#[derive(Clone, Copy)]
enum Menu {
    Copy,
    Paste,
    RowAbove,
    RowBelow,
    ColLeft,
    ColRight,
    DeleteRows,
    DeleteCols,
}
/// Selection bounds `[row0, col0, row1, col1]` (inclusive) a menu acts on.
type Bounds = [usize; 4];
fn context_menu(response: &egui::Response, table: bool) -> Option<Menu> {
    let mut pick = None;
    response.context_menu(|ui| pick = context_items(ui, table));
    pick
}
fn context_items(ui: &mut egui::Ui, table: bool) -> Option<Menu> {
    let mut pick = None;
    for (label, item) in [
        ("Copy", Menu::Copy),
        ("Paste", Menu::Paste),
        ("Insert row above", Menu::RowAbove),
        ("Insert row below", Menu::RowBelow),
        ("Insert column left", Menu::ColLeft),
        ("Insert column right", Menu::ColRight),
        ("Delete row(s)", Menu::DeleteRows),
        ("Delete column(s)", Menu::DeleteCols),
    ] {
        let enabled = !table || !matches!(item, Menu::ColLeft | Menu::ColRight | Menu::DeleteCols);
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            pick = Some(item);
            ui.close();
        }
    }
    pick
}

// Freeze the painted viewport during egui discarded passes. Scroll input is
// admitted once; its resulting offset is resumed on the next actual frame.
struct GridView {
    columns: core::ops::Range<usize>,
    height: f32,
    offset: egui::Vec2,
    next_offset: egui::Vec2,
}
const GRID_COLUMNS: usize = 8;
const ROW_LABEL_WIDTH: f32 = 55.;
const CELL_WIDTH: f32 = 90.;

fn grid_columns(width: f32, gap: f32, scrollbar: f32) -> usize {
    let usable = (width - ROW_LABEL_WIDTH - scrollbar).max(0.);
    ((usable / (CELL_WIDTH + gap)).floor() as usize).clamp(1, GRID_COLUMNS)
}

// Keep the current viewport until the caret crosses an edge. Column numbers
// are one-based; row indices are zero-based and offsets are in points.
fn reveal_column(first: usize, selected: usize, capacity: usize) -> usize {
    first.clamp(selected.saturating_sub(capacity - 1).max(1), selected)
}

fn reveal_row(offset: f32, row: usize, stride: f32, row_height: f32, height: f32) -> f32 {
    let top = row as f32 * stride;
    let travel = (height - row_height).max(0.);
    offset.clamp((top - travel).max(0.), top)
}

fn rectangle(anchor: [usize; 2], row: usize, col: usize) -> Result<Rect, String> {
    let end = [row - 1, col - 1];
    Rect::new(
        anchor[0].min(end[0]),
        anchor[1].min(end[1]),
        anchor[0].abs_diff(end[0]) + 1,
        anchor[1].abs_diff(end[1]) + 1,
    )
}

/// Bounds for input typed while an earlier edit is still being published.
const TYPE_AHEAD_LIMIT: usize = 256;

/// One grid command waiting for the running edit, in the order it was made.
enum Queued {
    Event(egui::Event),
    Select([usize; 2], bool),
}

/// What the start of a pass decided about this frame's keyboard input.
#[derive(Default)]
struct Intake {
    /// Tab (false) or Shift+Tab (true) pressed in the cell editor.
    tab: Option<bool>,
    /// Queued event put back into this pass's input.
    replayed: Option<egui::Event>,
    /// A queued click left the cell editor; its draft is complete.
    leaving: bool,
}

fn plain_text(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Text(text)
        if !text.is_empty() && !text.chars().any(char::is_control))
}

/// Events the grid or its cell editor acts on. Anything else is never delayed.
fn grid_input(event: &egui::Event) -> bool {
    use egui::Key;
    match event {
        egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => true,
        egui::Event::Text(_) => plain_text(event),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.alt => {
            let command = modifiers.ctrl || modifiers.command || modifiers.mac_cmd;
            matches!(
                key,
                Key::Enter
                    | Key::Tab
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::Home
                    | Key::End
                    | Key::Backspace
                    | Key::Delete
                    | Key::F2
            ) || (command && matches!(key, Key::A | Key::Z | Key::Y))
        }
        _ => false,
    }
}

/// `Some(shift)` for Tab or Shift+Tab without other modifiers.
fn tab_press(event: &egui::Event) -> Option<bool> {
    match event {
        egui::Event::Key {
            key: egui::Key::Tab,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.alt && !modifiers.ctrl && !modifiers.command && !modifiers.mac_cmd => {
            Some(modifiers.shift)
        }
        _ => None,
    }
}

/// The event that hands the keyboard from the grid to the cell editor or back.
/// Later events of the same frame belong to the next owner.
fn hands_over(event: &egui::Event, editing: bool) -> bool {
    if editing {
        tab_press(event).is_some()
            || matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    ..
                }
            )
    } else {
        plain_text(event)
            || matches!(event, egui::Event::Key { key: egui::Key::F2, pressed: true, modifiers, .. }
                if !modifiers.any())
    }
}

/// Queue the events that must wait in order. On overflow discard the
/// entire unfinished draft, including the first key still in this frame.
fn split_input(
    events: &mut Vec<egui::Event>,
    hold: bool,
    editing: bool,
    state: &mut State,
) -> bool {
    let mut wait = hold;
    let mut submitted = false;
    let mut accepted = true;
    for event in events.extract_if(.., |event| {
        if wait {
            return grid_input(event);
        }
        let handoff = hands_over(event, editing);
        // A paste may be followed by navigation in this frame. Starting
        // another draft must wait until the worker has published the paste.
        wait = handoff;
        if submitted && handoff {
            return true;
        }
        submitted |= !editing
            && (matches!(event, egui::Event::Paste(_) | egui::Event::Copy)
                || matches!(event, egui::Event::Key { key: egui::Key::Z | egui::Key::Y, .. }
                    if grid_input(event)));
        false
    }) {
        if accepted {
            accepted = state.enqueue(Queued::Event(event));
        }
    }
    if !accepted {
        events.retain(|event| !grid_input(event));
    }
    accepted
}

fn tab_column(col: usize, back: bool, cols: usize) -> usize {
    if back {
        col.saturating_sub(1)
    } else {
        (col + 1).min(cols - 1)
    }
}

#[derive(Default)]
pub(super) struct State {
    revision: Option<Token>,
    editor: Token,
    target: Option<Target>,
    anchor: [usize; 2],
    focus: Option<egui::Id>,
    pending: bool,
    close_after_edit: bool,
    pub(super) close_id: Option<egui::Id>,
    pub(super) edit_failed: bool,
    clipboard: Option<String>,
    notice: Option<String>,
    history_notice: Option<&'static str>,
    action_frame: Option<u64>,
    scroll_row: Option<usize>,
    format_frame: Option<u64>,
    display: BTreeMap<(usize, usize), String>,
    table_editable: Vec<bool>,
    tooltip: Option<((usize, usize), String)>,
    refresh_literal: bool,
    pub(super) toolbar_dirty: bool,
    // Keep the original coordinates and draft until the worker accepts it.
    toolbar_retry: Option<([usize; 2], String)>,
    input_frame: Option<u64>,
    view: Option<GridView>,
    resume_offset: Option<egui::Vec2>,
    defer_frame: Option<u64>,
    intent: Option<(u64, Token, Intent)>,
    /// Cell being edited in place (zero-based) and whether it still needs focus.
    editing: Option<[usize; 2]>,
    edit_focus: bool,
    suspended_edit: bool,
    /// A mouse drag that started on a cell is in progress.
    drag: bool,
    /// Grid input made while an earlier edit runs; see `take_input`.
    queue: std::collections::VecDeque<Queued>,
    /// Waiting input was dropped: ignore grid keys until a click or Escape, so
    /// the rest of that typing cannot land on an unintended cell or widget.
    blocked: bool,
    /// Variable and path that already received the opening focus.
    opened: Option<(String, Vec<usize>)>,
    open_focus: bool,
    history: BTreeMap<String, History>,
    inflight: Inflight,
    pub(super) formatted: usize,
    #[cfg(test)]
    pub(super) cells: BTreeMap<(usize, usize), egui::Rect>,
    #[cfg(test)]
    pub(super) row_headers: BTreeMap<usize, egui::Rect>,
    #[cfg(test)]
    pub(super) col_headers: BTreeMap<usize, egui::Rect>,
    #[cfg(test)]
    pub(super) grid_clip: Option<egui::Rect>,
    #[cfg(test)]
    pub(super) field_rect: Option<egui::Rect>,
}
impl State {
    pub(super) fn has_draft(&self) -> bool {
        self.editing.is_some() || self.toolbar_dirty || !self.queue.is_empty()
    }
    pub(super) fn rename_history(&mut self, from: &str, to: &str) {
        self.history.remove(to);
        if let Some(history) = self.history.remove(from) {
            self.history.insert(to.into(), history);
        }
    }
    pub(super) fn forget_deleted_history(&mut self, variables: &BTreeMap<String, Array>) {
        self.history.retain(|name, _| variables.contains_key(name));
    }
    pub(super) fn revision(&self) -> Option<Token> {
        self.revision.clone()
    }
    pub(super) fn invalidate(&mut self, explain: bool) {
        let revision = self.revision.clone();
        let format_frame = self.format_frame;
        let formatted = self.formatted;
        let history = std::mem::take(&mut self.history);
        // A refresh in place is not a new opening and must not take focus again.
        let opened = self.opened.take().filter(|_| explain);
        let open_focus = self.open_focus && explain;
        let blocked = explain && (self.blocked || !self.queue.is_empty());
        *self = Self { opened, open_focus, blocked, revision, format_frame, formatted, history, notice: explain.then(||
            "Workspace operation completed; selection and edit text were refreshed. Review the value before applying.".into()), ..Default::default() };
    }
    /// Forget waiting input, and with it a draft whose rest was still waiting.
    fn drop_queue(&mut self) -> bool {
        let dropped = !self.queue.is_empty();
        if dropped {
            self.discard_input();
        }
        dropped
    }
    fn discard_input(&mut self) {
        self.queue.clear();
        self.blocked = true;
        self.editing = None;
        self.refresh_literal = true;
    }
    fn enqueue(&mut self, item: Queued) -> bool {
        let oversized = matches!(&item,
            Queued::Event(egui::Event::Paste(text) | egui::Event::Text(text))
                if text.len() > variable_edit::MAX_TEXT_BYTES - self.queued_bytes());
        if self.queue.len() >= TYPE_AHEAD_LIMIT || oversized {
            self.discard_input();
            return false;
        }
        self.queue.push_back(item);
        true
    }
    fn queued_bytes(&self) -> usize {
        self.queue
            .iter()
            .map(|item| match item {
                Queued::Event(egui::Event::Paste(text) | egui::Event::Text(text)) => text.len(),
                _ => 0,
            })
            .sum()
    }
    fn admit(&mut self, frame: u64, intent: Intent) {
        // First submit wins within an ordered frame, including discarded passes.
        if self.intent.is_none() && self.action_frame != Some(frame) {
            self.intent = Some((frame, self.editor.clone(), intent));
        }
    }
    /// Selected rectangle as `(row, col, rows, cols)`, for tests.
    #[cfg(test)]
    pub(super) fn selection(&self, end: [usize; 2]) -> (usize, usize, usize, usize) {
        (
            self.anchor[0].min(end[0]),
            self.anchor[1].min(end[1]),
            self.anchor[0].abs_diff(end[0]) + 1,
            self.anchor[1].abs_diff(end[1]) + 1,
        )
    }
    #[cfg(test)]
    pub(super) fn editing(&self) -> Option<[usize; 2]> {
        self.editing
    }
    fn matches(&self, target: &Target) -> bool {
        self.target.as_ref().is_some_and(|old| {
            old.name() == target.name()
                && old.path() == target.path()
                && old.expected_root().same_snapshot(target.expected_root())
        })
    }
}

/// One UTF-16 unit from a keystroke. A supplementary character is a pair, and
/// a lone surrogate is never a Rust scalar, so neither is stored in a char cell.
fn single_utf16_unit(text: &str) -> Option<u16> {
    let mut units = text.encode_utf16();
    let unit = units.next()?;
    if units.next().is_some() || (0xD800..=0xDFFF).contains(&unit) {
        None
    } else {
        Some(unit)
    }
}

const QUEUE_DROPPED: &str = "Input typed ahead was discarded; click a cell to continue.";
const CHAR_CELL_UNIT_ERROR: &str = "one UTF-16 unit per char cell; use \\uXXXX";

impl Workspace {
    fn register_numeric_grid(&mut self, ui: &mut egui::Ui, grid: egui::Id) {
        let _ = ui.interact(
            ui.available_rect_before_wrap(),
            grid,
            egui::Sense::focusable_noninteractive(),
        );
        // Register before requesting focus. On a reused window the opening
        // double-click is still visible to interact as a click outside the grid.
        // The first layout of a new window is disabled and cannot keep focus.
        if self.numeric_editor.open_focus
            && ui.is_enabled()
            && !self.file_action_pending()
            && !self.allow_close
        {
            // When the Workspace row opens a reused window, the click can still
            // dismiss focus later in this pass. Confirm it on the next repaint.
            self.numeric_editor.open_focus = ui.input(|i| i.pointer.any_click());
            if self.numeric_editor.open_focus {
                ui.ctx().request_repaint();
            }
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
        }
    }

    /// An unsubmitted cell has no worker snapshot that can survive a new root.
    pub(super) fn protect_variable_draft(&mut self) -> bool {
        if self.editing_variable.is_none() || !self.numeric_editor.has_draft() {
            return false;
        }
        self.status =
            "Finish the variable edit first. Press Enter to apply or Escape to cancel.".into();
        self.cell_error = Some(self.status.clone());
        true
    }

    pub(super) fn request_variable_editor_close(&mut self) {
        let state = &mut self.numeric_editor;
        if state.edit_failed || !state.queue.is_empty() || state.intent.is_some() {
            return;
        }
        if state.pending && !matches!(state.inflight, Inflight::Read) {
            // A blur commit owns the editor token until its worker reply.
            state.close_after_edit = true;
            return;
        }
        if state.toolbar_dirty {
            self.cell_error = Some(
                "Apply the edited value or press Escape in the value field before closing.".into(),
            );
            return;
        }
        if state.editing.is_some() {
            return;
        }
        self.editing_variable = None;
        state.invalidate(false);
        self.typed_inspector = Default::default();
    }

    pub(super) fn receive_variable_edit(&mut self, revision: Token, finished: Option<Finished>) {
        self.numeric_editor.revision = Some(revision);
        let Some(finished) = finished else {
            if self.editing_variable.is_some() {
                self.numeric_editor.invalidate(true);
                self.typed_inspector.reset_navigation();
            }
            return;
        };
        if !self.numeric_editor.pending
            || !self.numeric_editor.editor.same(&finished.editor)
            || !self.numeric_editor.matches(&finished.target)
            || self.editing_variable.as_deref() != Some(finished.target.name())
        {
            return;
        }
        self.numeric_editor.pending = false;
        let close = std::mem::take(&mut self.numeric_editor.close_after_edit);
        let inflight = std::mem::take(&mut self.numeric_editor.inflight);
        if finished.result.is_ok() {
            self.numeric_editor.toolbar_retry = None;
        }
        match finished.result {
            Err(error) => {
                self.numeric_editor.edit_failed = true;
                self.cell_error = Some(if self.numeric_editor.drop_queue() {
                    format!("{error}\n{QUEUE_DROPPED}")
                } else {
                    error
                });
                self.restore_toolbar_draft();
            }
            Ok(Effect::Copied(text)) => {
                if self.worker.cancel.load(Ordering::Relaxed) {
                    self.cell_error = Some("Copy cancelled".into());
                } else {
                    self.numeric_editor.clipboard = Some(text);
                }
            }
            Ok(Effect::Edited(committed)) => {
                self.typed_inspector
                    .accept_edit(finished.target.expected_root(), &committed.root);
                let history = self
                    .numeric_editor
                    .history
                    .entry(finished.target.name().into())
                    .or_default();
                match inflight {
                    Inflight::Edit(before) => {
                        // A new chain must not keep stale edits alive after a rebind.
                        if history
                            .undo
                            .last()
                            .is_some_and(|e| !e.from.same_snapshot(&before))
                        {
                            history.undo.clear();
                        }
                        history.undo.push(Entry {
                            from: committed.root.clone(),
                            to: before,
                        });
                        if history.undo.len() > UNDO_DEPTH {
                            history.undo.remove(0);
                        }
                        history.redo.clear();
                    }
                    Inflight::Undo(entry) => {
                        history.undo.pop();
                        history.redo.push(Entry {
                            from: committed.root.clone(),
                            to: entry.from,
                        });
                    }
                    Inflight::Redo(entry) => {
                        history.redo.pop();
                        history.undo.push(Entry {
                            from: committed.root.clone(),
                            to: entry.from,
                        });
                    }
                    Inflight::Read => {}
                }
                self.numeric_editor.history_notice = limit_history(
                    &mut self.numeric_editor.history,
                    finished.target.name(),
                    UNDO_BYTES,
                );
                self.numeric_editor.editing = None;
                self.numeric_editor.target = Target::new(
                    finished.target.name().into(),
                    committed.root,
                    finished.target.path().to_vec(),
                )
                .ok();
                // Fixed-shape edits do not retarget a cursor moved after submission.
                // The request owns its rectangle; current selection remains independent.
                self.numeric_editor.display.clear();
                self.numeric_editor.refresh_literal = true;
                if close
                    && self.cell_error.is_none()
                    && self.numeric_editor.history_notice.is_none()
                {
                    self.request_variable_editor_close();
                }
            }
        }
    }
    fn restore_toolbar_draft(&mut self) {
        if let Some((cell, text)) = self.numeric_editor.toolbar_retry.take() {
            self.select_cell(cell, false);
            self.numeric_editor.scroll_row = Some(cell[0]);
            self.numeric_editor.refresh_literal = false;
            self.numeric_editor.toolbar_dirty = true;
            self.edit_value = text;
        }
    }
    fn refresh_numeric_literal(&mut self, leaf: &Array) {
        self.numeric_editor.toolbar_dirty = false;
        if self.numeric_editor.formatted < 512 {
            self.edit_value =
                variable_edit::cell_literal(leaf, self.edit_row - 1, self.edit_col - 1)
                    .unwrap_or_default();
            self.numeric_editor.formatted += 1;
            self.numeric_editor.refresh_literal = false;
        } else {
            self.numeric_editor.refresh_literal = true;
        }
    }
    /// Open the in-cell editor on the selection's cursor cell.
    fn begin_cell_edit(&mut self, leaf: &Array, typed: Option<String>, frame: u64) {
        if self.numeric_editor.toolbar_dirty {
            self.cell_error = Some("Apply or cancel the value field before editing a cell.".into());
            return;
        }
        let cell = [self.edit_row - 1, self.edit_col - 1];
        if !variable_edit::cell_editable(leaf, cell[0], cell[1]) {
            if matches!(leaf, Array::Cell(_)) && typed.is_none() {
                self.typed_inspector
                    .open_cell(cell[1] * leaf.rows() + cell[0], frame);
            } else {
                self.cell_error =
                    Some("This cell is read-only; open its contents to inspect it.".into());
            }
            return;
        }
        self.edit_value = match typed {
            Some(text) if matches!(leaf, Array::Character(_)) => {
                let Some(unit) = single_utf16_unit(&text) else {
                    self.cell_error = Some(CHAR_CELL_UNIT_ERROR.into());
                    return;
                };
                self.cell_error = None;
                format!("\\u{unit:04X}")
            }
            Some(text) => text,
            None => variable_edit::cell_literal(leaf, cell[0], cell[1]).unwrap_or_default(),
        };
        self.numeric_editor.toolbar_dirty = false;
        self.numeric_editor.editing = Some(cell);
        self.numeric_editor.edit_focus = true;
        self.numeric_editor.refresh_literal = false;
    }
    fn select_cell(&mut self, [row, col]: [usize; 2], extend: bool) {
        self.edit_row = row + 1;
        self.edit_col = col + 1;
        if !extend {
            self.numeric_editor.anchor = [row, col];
        }
    }
    /// Decide once per frame which keys the grid, its cell editor or the queue get.
    /// While an edit runs, keys wait in order and are replayed one per frame, so
    /// each one meets the state it would have met with an instant worker.
    fn take_input(
        &mut self,
        ui: &egui::Ui,
        leaf: &Array,
        grid: egui::Id,
        editor_id: egui::Id,
        enabled: bool,
    ) -> Intake {
        let mut intake = Intake::default();
        // X must not look like a focus change that discards typed-ahead input.
        if !self.numeric_editor.queue.is_empty()
            && self
                .numeric_editor
                .close_id
                .and_then(|id| ui.ctx().read_response(id))
                .is_some_and(|r| r.clicked() || r.is_pointer_button_down_on())
        {
            ui.memory_mut(|m| {
                m.request_focus(if self.numeric_editor.editing.is_some() {
                    editor_id
                } else {
                    grid
                });
            });
        }
        let focused = ui.memory(|m| m.focused());
        let on_editor = focused == Some(editor_id);
        let on_grid =
            focused.is_some() && (focused == Some(grid) || focused == self.numeric_editor.focus);
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if self.file_action_pending() || self.allow_close || escape || !(on_editor || on_grid) {
            if self.numeric_editor.drop_queue() && !escape {
                self.cell_error = Some(QUEUE_DROPPED.into());
            }
            self.numeric_editor.blocked = false;
            return intake;
        }
        if self.numeric_editor.blocked {
            ui.input_mut(|i| i.events.retain(|event| !grid_input(event)));
            ui.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(grid);
            });
            self.numeric_editor.focus = Some(grid);
            return intake;
        }
        let editing = self.numeric_editor.editing.is_some();
        // After a click the grid owns focus while the old editor still commits.
        let hold = self.busy || !self.numeric_editor.queue.is_empty() || (editing && !on_editor);
        let (navigates, accepted) = ui.input_mut(|i| {
            // Paste already contains the OS clipboard text. Even a completed
            // Copy only reaches the OS after this frame's output is processed.
            // Reject stale input before it can reach the grid or its queue.
            let mut copying = self.numeric_editor.clipboard.is_some()
                || (self.numeric_editor.pending
                    && matches!(self.numeric_editor.inflight, Inflight::Read));
            i.events.retain(|event| {
                if matches!(event, egui::Event::Copy) {
                    copying = true;
                }
                if matches!(event, egui::Event::Paste(_))
                    && (copying
                        || self
                            .numeric_editor
                            .queue
                            .iter()
                            .any(|item| matches!(item, Queued::Event(egui::Event::Copy))))
                {
                    self.cell_error =
                        Some("Paste ignored while Copy was running; paste again.".into());
                    return false;
                }
                true
            });
            let navigates = i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Tab
                            | egui::Key::ArrowUp
                            | egui::Key::ArrowDown
                            | egui::Key::ArrowLeft
                            | egui::Key::ArrowRight,
                        pressed: true,
                        ..
                    }
                )
            });
            (
                navigates,
                split_input(&mut i.events, hold, on_editor, &mut self.numeric_editor),
            )
        });
        if navigates {
            // egui already read these keys as "focus another widget".
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if !accepted {
            self.cell_error = Some(QUEUE_DROPPED.into());
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
            return intake;
        }
        if hold && enabled && editing == on_editor {
            while let Some(item) = self.numeric_editor.queue.pop_front() {
                match item {
                    Queued::Select(cell, extend) => {
                        if cell[0] < leaf.rows() && cell[1] < leaf.cols() {
                            self.select_cell(cell, extend);
                        }
                        self.numeric_editor.refresh_literal = true;
                        intake.leaving = editing;
                        ui.memory_mut(|m| m.request_focus(grid));
                        self.numeric_editor.focus = Some(grid);
                    }
                    // These only mean something inside the cell editor.
                    Queued::Event(egui::Event::Key {
                        key: egui::Key::Enter | egui::Key::Backspace | egui::Key::Delete,
                        ..
                    }) if !editing => continue,
                    Queued::Event(event) => {
                        ui.input_mut(|i| i.events.push(event.clone()));
                        intake.replayed = Some(event);
                    }
                }
                break;
            }
        }
        if editing && on_editor {
            intake.tab = ui.input_mut(|i| {
                let index = i.events.iter().position(|e| tab_press(e).is_some())?;
                tab_press(&i.events.remove(index))
            });
        }
        intake
    }
    /// Draw the in-cell editor and commit its text when it is left.
    #[allow(clippy::too_many_arguments)]
    fn cell_editor(
        &mut self,
        ui: &mut egui::Ui,
        leaf: &Array,
        [row, col]: [usize; 2],
        size: egui::Vec2,
        ids: [egui::Id; 2],
        text_limit: usize,
        enabled: bool,
        first_input: bool,
        intake: &Intake,
        frame: u64,
    ) {
        let [grid, editor_id] = ids;
        if enabled && std::mem::take(&mut self.numeric_editor.edit_focus) {
            let at = self.edit_value.chars().count();
            let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(at),
                )));
            egui::TextEdit::store_state(ui.ctx(), editor_id, state);
            ui.memory_mut(|m| m.request_focus(editor_id));
        }
        let field = ui
            .add_enabled_ui(enabled, |ui| {
                ui.add_sized(
                    size,
                    egui::TextEdit::singleline(&mut self.edit_value)
                        .id(editor_id)
                        .font(egui::TextStyle::Monospace)
                        .char_limit(text_limit),
                )
            })
            .inner;
        #[cfg(test)]
        self.numeric_editor.cells.insert((row, col), field.rect);
        // Disabling a field can surrender focus. The worker cannot accept an
        // edit during that pass, so keep the draft until the editor resumes.
        if !enabled || !first_input {
            return;
        }
        let selected_elsewhere = [self.edit_row, self.edit_col] != [row + 1, col + 1]
            && ui.memory(|m| m.has_focus(grid));
        if !(field.lost_focus() || intake.tab.is_some() || selected_elsewhere) {
            return;
        }
        let (escape, enter) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Enter),
            )
        });
        if !escape
            && !enter
            && intake.tab.is_none()
            && !intake.leaving
            && !self.numeric_editor.queue.is_empty()
        {
            // The rest of this draft is still queued: never commit half of it.
            if ui.memory(|m| m.focused().is_none_or(|id| id == grid)) {
                ui.memory_mut(|m| m.request_focus(editor_id));
            } else {
                self.numeric_editor.drop_queue();
                self.numeric_editor.blocked = false;
                self.cell_error = Some(QUEUE_DROPPED.into());
            }
            return;
        }
        self.numeric_editor.editing = None;
        let same = variable_edit::cell_literal(leaf, row, col).is_ok_and(|v| v == self.edit_value);
        if escape || same {
            self.numeric_editor.refresh_literal = true;
        } else {
            self.numeric_editor.admit(
                frame,
                Intent::Submit(
                    Action::Literal(self.edit_value.clone()),
                    Rect::new(row, col, 1, 1).unwrap(),
                ),
            );
        }
        if let Some(back) = intake.tab {
            self.select_cell([row, tab_column(col, back, leaf.cols())], false);
            self.numeric_editor.scroll_row = Some(row);
        }
        if [self.edit_row, self.edit_col] != [row + 1, col + 1] {
            // The draft belongs to the cell that was left, not to the new one.
            self.numeric_editor.refresh_literal = true;
        }
        if escape || enter || intake.tab.is_some() {
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
        }
    }
    pub(super) fn numeric_variable_ui(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        root: &Array,
        leaf: &Array,
        path: Vec<usize>,
        enabled: bool,
    ) {
        if leaf.is_nd() && leaf.is_empty() {
            ui.label(matrust::display_format::empty_caption(
                leaf.dims().as_ref(),
                leaf.class(),
            ));
            return;
        }
        if leaf.is_nd() {
            let size = leaf
                .dims()
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("x");
            ui.label(format!("{size} {}", leaf.class()));
            ui.label("N-D array: use indexing, e.g. A(:,:,1)");
            return;
        }
        let target = match Target::new(name.into(), root.clone(), path) {
            Ok(target) => target,
            Err(error) => {
                ui.label(error);
                return;
            }
        };
        let frame = ui.ctx().cumulative_frame_nr();
        let table = matches!(leaf, Array::Table(_));
        let text_limit = if matches!(leaf, Array::Str(_) | Array::Cell(_) | Array::Table(_)) {
            variable_edit::MAX_TEXT_BYTES
        } else {
            256
        };
        if !self.numeric_editor.matches(&target) {
            let defer = self.numeric_editor.format_frame == Some(frame)
                && self.numeric_editor.formatted > 0;
            let notice = self.numeric_editor.notice.take();
            let place = (name.to_owned(), target.path().to_vec());
            let blocked =
                self.numeric_editor.blocked && self.numeric_editor.opened.as_ref() == Some(&place);
            let opening = self.numeric_editor.open_focus
                || self.numeric_editor.opened.as_ref() != Some(&place);
            self.numeric_editor.invalidate(false);
            self.numeric_editor.notice = notice;
            self.numeric_editor.opened = Some(place);
            self.numeric_editor.open_focus = opening;
            self.numeric_editor.blocked = blocked;
            self.numeric_editor.target = Some(target.clone());
            if let Array::Table(t) = leaf {
                self.numeric_editor.table_editable = t
                    .columns()
                    .iter()
                    .map(variable_edit::table_column_editable)
                    .collect();
            }
            self.numeric_editor.defer_frame = defer.then_some(frame);
            self.edit_row = 1;
            self.edit_col = 1;
            self.first_col = 1;
            self.numeric_editor.refresh_literal = true;
            self.cell_error = None;
        }
        // Headers and rows share a column page, including during resize.
        // Reserve the scrollbar even before its first appearance.
        let scroll_style = &ui.spacing().scroll;
        let capacity = grid_columns(
            ui.available_width(),
            ui.spacing().item_spacing.x,
            scroll_style.allocated_width().max(scroll_style.bar_width),
        );
        if self.numeric_editor.format_frame != Some(frame) {
            if self.numeric_editor.view.as_ref().is_some_and(|view| {
                view.columns.len() > capacity
                    && view.columns.contains(&self.edit_col.saturating_sub(1))
            }) {
                self.first_col = reveal_column(self.first_col, self.edit_col, capacity);
            }
            self.numeric_editor.format_frame = Some(frame);
            self.numeric_editor.formatted = 0;
            self.numeric_editor.display.clear();
            self.numeric_editor.tooltip = None;
            self.numeric_editor.resume_offset =
                self.numeric_editor.view.take().map(|v| v.next_offset);
            #[cfg(test)]
            self.numeric_editor.cells.clear();
        }
        if self.numeric_editor.defer_frame == Some(frame) {
            ui.label("Updating selected array...");
            ui.ctx().request_repaint();
            return;
        }
        if self
            .numeric_editor
            .intent
            .as_ref()
            .is_some_and(|(old, _, _)| *old != frame)
        {
            self.numeric_editor.intent = None;
            self.restore_toolbar_draft();
        }
        let grid = ui.make_persistent_id(("rooted_numeric_grid", name, target.path()));
        if let Some(notice) = self.numeric_editor.history_notice {
            ui.small(notice);
        }
        if leaf.is_empty() {
            self.numeric_editor.queue.clear();
            ui.label(matrust::display_format::empty_caption(
                leaf.dims().as_ref(),
                leaf.class(),
            ));
            let enabled =
                enabled && self.numeric_editor.revision.is_some() && !self.numeric_editor.pending;
            if matches!(leaf, Array::Character(text) if text.is_text_row())
                && ui
                    .add_enabled(enabled, egui::Button::new("Copy text row"))
                    .clicked()
            {
                self.numeric_editor.admit(
                    frame,
                    Intent::Submit(Action::CopyText, Rect::new(0, 0, 1, 1).unwrap()),
                );
            }
            let can_undo = self
                .numeric_editor
                .history
                .get(name)
                .is_some_and(|h| !h.undo.is_empty());
            if ui
                .add_enabled(enabled && can_undo, egui::Button::new("Undo"))
                .clicked()
            {
                self.numeric_editor.admit(frame, Intent::Undo);
            }
            for (label, shape, allowed) in [
                (
                    "Insert row",
                    variable_edit::Shape::InsertRows {
                        at: leaf.rows(),
                        count: 1,
                    },
                    true,
                ),
                (
                    "Insert column",
                    variable_edit::Shape::InsertCols {
                        at: leaf.cols(),
                        count: 1,
                    },
                    !table,
                ),
            ] {
                if ui
                    .add_enabled(enabled && allowed, egui::Button::new(label))
                    .clicked()
                {
                    self.numeric_editor.admit(
                        frame,
                        Intent::Submit(Action::Reshape(shape), Rect::new(0, 0, 1, 1).unwrap()),
                    );
                }
            }
            if let Some(error) = &self.cell_error {
                ui.colored_label(tokens::palette(ui.ctx()).error, error);
            }
            self.register_numeric_grid(ui, grid);
            if enabled && ui.memory(|m| m.has_focus(grid)) {
                if ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::CTRL, egui::Key::Z)
                        || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)
                }) {
                    self.numeric_editor.admit(frame, Intent::Undo);
                }
                if ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::CTRL, egui::Key::Y)
                        || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                }) {
                    self.numeric_editor.admit(frame, Intent::Redo);
                }
            }
            self.finish_variable_intent(ui, target, enabled, frame, grid);
            return;
        }
        if matches!(leaf, Array::Character(_)) {
            ui.small("UTF-16 code units: \\uXXXX, 0xXXXX or decimal 0..65535. Copy/paste uses escaped units; shape stays fixed.");
        }
        self.edit_row = self.edit_row.clamp(1, leaf.rows());
        self.edit_col = self.edit_col.clamp(1, leaf.cols());
        // While a cell is edited `edit_value` is its draft.
        if self.numeric_editor.refresh_literal && self.numeric_editor.editing.is_none() {
            self.refresh_numeric_literal(leaf);
        }
        if let Some(notice) = &self.numeric_editor.notice {
            ui.small(notice);
        }
        let enabled =
            enabled && self.numeric_editor.revision.is_some() && !self.numeric_editor.pending;
        let first_input = self.numeric_editor.input_frame != Some(frame);
        let was_drag = self.numeric_editor.drag;
        if first_input && !ui.input(|i| i.pointer.primary_down()) {
            self.numeric_editor.drag = false;
        }
        // egui drops keyboard focus on every release outside the focused widget,
        // and cells are disabled while an edit runs, so the grid takes it back.
        let released = was_drag && !self.numeric_editor.drag;
        let editor_id = ui.make_persistent_id(("cell_editor", name, target.path()));
        if self.numeric_editor.editing.is_some() {
            if !enabled {
                self.numeric_editor.suspended_edit = true;
            } else if std::mem::take(&mut self.numeric_editor.suspended_edit) {
                // The target and revision survived. Preserve the cursor and
                // leave any unrelated widget's focus alone.
                self.numeric_editor.edit_focus = false;
                if ui.memory(|m| m.focused().is_none_or(|id| id == grid)) {
                    ui.memory_mut(|m| m.request_focus(editor_id));
                }
            }
        }
        let intake = if first_input {
            self.take_input(ui, leaf, grid, editor_id, enabled)
        } else {
            Intake::default()
        };
        // Cells stay selectable while this editor's own request runs.
        let selectable = enabled
            || (self.numeric_editor.pending && !self.file_action_pending() && !self.allow_close);
        let mut focus_grid = false;
        let (can_undo, can_redo) = self
            .numeric_editor
            .history
            .get(name)
            .map_or((false, false), |h| (!h.undo.is_empty(), !h.redo.is_empty()));
        let mut action: Option<(Action, Rect)> = None;
        let mut changed_selection = false;
        let toolbar_cell = [self.edit_row - 1, self.edit_col - 1];
        let compact = ui.available_height() < 260. || capacity < GRID_COLUMNS;
        // The in-cell editor alone owns its draft and its blur commit. A
        // toolbar action admitted earlier in this pass would discard that edit.
        ui.add_enabled_ui(enabled && self.numeric_editor.editing.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Row");
                let row = ui.add(egui::DragValue::new(&mut self.edit_row).range(1..=leaf.rows()));
                ui.label("Column");
                let col = ui.add(egui::DragValue::new(&mut self.edit_col).range(1..=leaf.cols()));
                self.edit_row = self.edit_row.clamp(1, leaf.rows());
                self.edit_col = self.edit_col.clamp(1, leaf.cols());
                if row.changed() || col.changed() {
                    self.numeric_editor.scroll_row = Some(self.edit_row - 1);
                    self.numeric_editor.anchor = [self.edit_row - 1, self.edit_col - 1];
                    changed_selection = true;
                    self.cell_error=None;
                }
                let editable = if table { self.numeric_editor.table_editable[self.edit_col-1] }
                    else { variable_edit::cell_editable(leaf, self.edit_row-1, self.edit_col-1) };
                let field=ui.add_enabled(editable, egui::TextEdit::singleline(&mut self.edit_value).desired_width(180.).char_limit(text_limit));
                #[cfg(test)] {self.numeric_editor.field_rect=Some(field.rect);}
                if field.changed() {
                    self.numeric_editor.toolbar_dirty = true;
                }
                let escaped = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
                if escaped && self.numeric_editor.toolbar_dirty && first_input {
                    self.refresh_numeric_literal(leaf);
                    self.cell_error = None;
                    focus_grid = true;
                }
                let entered = !escaped && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                focus_grid |= entered && first_input;
                let apply = ui.add_enabled(editable, egui::Button::new("Apply cell")).clicked();
                if (apply || entered) && first_input && !escaped && !changed_selection {
                    let [row, col] = toolbar_cell;
                    self.numeric_editor.toolbar_dirty = false;
                    if variable_edit::cell_literal(leaf, row, col).is_ok_and(|v| v == self.edit_value) {
                        self.cell_error = None;
                    } else {
                        self.numeric_editor.toolbar_retry = Some((toolbar_cell, self.edit_value.clone()));
                        action = Some((Action::Literal(self.edit_value.clone()), Rect::new(row, col, 1, 1).unwrap()));
                    }
                }
                if ui.button("Copy cell").clicked() && first_input && action.is_none() {
                    self.numeric_editor.anchor = [self.edit_row - 1, self.edit_col - 1];
                    action = Some((Action::Copy,Rect::new(self.edit_row-1,self.edit_col-1,1,1).unwrap()));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if matches!(leaf, Array::Character(text) if text.is_text_row())
                    && ui.button("Copy text row").clicked() && first_input && action.is_none()
                {
                    action = Some((Action::CopyText, Rect::new(0, 0, 1, 1).unwrap()));
                }
                if ui.button("Copy selection").clicked() && first_input && action.is_none() {
                    match rectangle(self.numeric_editor.anchor,self.edit_row,self.edit_col) {
                        Ok(rect)=>action=Some((Action::Copy,rect)),Err(error)=>self.cell_error=Some(error),
                    }
                }
                let clean = !self.numeric_editor.toolbar_dirty;
                if ui.add_enabled(clean, egui::Button::new("Paste selection")).clicked() && first_input && action.is_none() {
                    self.numeric_editor.admit(frame,Intent::RequestPaste);
                }
                if ui.add_enabled(clean && can_undo, egui::Button::new("Undo")).clicked() && first_input {
                    self.numeric_editor.admit(frame, Intent::Undo);
                }
                if ui.add_enabled(clean && can_redo, egui::Button::new("Redo")).clicked() && first_input {
                    self.numeric_editor.admit(frame, Intent::Redo);
                }
                let hint = "Click, Shift-click or drag selects; Ctrl+A all; F2 or double-click edits; Ctrl+C/V/Z/Y; right-click for rows and columns.";
                if compact {
                    ui.small("Shortcuts").on_hover_text(hint);
                } else {
                    ui.small(hint);
                }
            });
        });
        if let Some(error) = &self.cell_error {
            ui.colored_label(tokens::palette(ui.ctx()).error, error);
        }
        ui.horizontal(|ui| {
            ui.label("First visible column");
            ui.add(egui::DragValue::new(&mut self.first_col).range(1..=leaf.cols()));
        });
        self.first_col = self.first_col.clamp(1, leaf.cols());
        self.numeric_editor.anchor = [
            self.numeric_editor.anchor[0].min(leaf.rows() - 1),
            self.numeric_editor.anchor[1].min(leaf.cols() - 1),
        ];
        self.register_numeric_grid(ui, grid);
        // Registering the grid can surrender focus a second time when the
        // title-bar click falls outside its rectangle. Keep the queued input
        // with the grid until the worker accepts it.
        let closing_with_queue = !self.numeric_editor.queue.is_empty()
            && self
                .numeric_editor
                .close_id
                .and_then(|id| ui.ctx().read_response(id))
                .is_some_and(|r| r.clicked());
        if (released || closing_with_queue) && self.numeric_editor.editing.is_none() {
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
        }
        // egui surrenders focus for plain Escape at the start of the pass.
        // Preserve that one event's prior grid owner, including immediately
        // after a click. A literal field or any other focused widget keeps its
        // own Escape; stale grid focus cannot claim unrelated keyboard input.
        let escape = ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::Escape, pressed: true, modifiers, .. }
                    if !modifiers.any())
            })
        });
        let owns_focus = ui.memory(|memory| {
            let current = memory.has_focus(grid)
                || self
                    .numeric_editor
                    .focus
                    .is_some_and(|id| memory.has_focus(id));
            if self.numeric_editor.editing.is_some() {
                return false;
            }
            let escaped_grid = escape
                && memory.focused().is_none()
                && (memory.had_focus_last_frame(grid)
                    || self
                        .numeric_editor
                        .focus
                        .is_some_and(|id| memory.had_focus_last_frame(id)));
            current || escaped_grid
        });
        if let Some((action, rect)) = action.take() {
            self.numeric_editor
                .admit(frame, Intent::Submit(action, rect));
        }
        if owns_focus && !self.file_action_pending() && !self.allow_close {
            // Preserve event order. Modified system shortcuts are not navigation.
            let events = ui.input_mut(|input| {
                let mut events = Vec::new();
                let mut index = 0;
                while index < input.events.len() {
                    let take = match &input.events[index] {
                        egui::Event::Copy | egui::Event::Paste(_) | egui::Event::Cut => enabled,
                        egui::Event::Text(text) => {
                            enabled && !text.is_empty() && !text.chars().any(char::is_control)
                        }
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => {
                            let plain = !modifiers.alt
                                && !modifiers.mac_cmd
                                && !modifiers.ctrl
                                && !modifiers.command;
                            let home_end = matches!(key, egui::Key::Home | egui::Key::End)
                                && !modifiers.alt
                                && !modifiers.mac_cmd
                                && (!modifiers.command || modifiers.ctrl);
                            let command =
                                (modifiers.ctrl || modifiers.command || modifiers.mac_cmd)
                                    && !modifiers.alt;
                            let shortcut = enabled
                                && ((command
                                    && matches!(key, egui::Key::A | egui::Key::Z | egui::Key::Y))
                                    || (*key == egui::Key::F2 && !modifiers.any()));
                            (*key == egui::Key::Escape && plain)
                                || shortcut
                                || (enabled
                                    && (home_end
                                        || (plain
                                            && matches!(
                                                key,
                                                egui::Key::ArrowUp
                                                    | egui::Key::ArrowDown
                                                    | egui::Key::ArrowLeft
                                                    | egui::Key::ArrowRight
                                                    | egui::Key::Tab
                                            ))))
                        }
                        _ => false,
                    };
                    if take {
                        events.push(input.events.remove(index));
                    } else {
                        index += 1;
                    }
                }
                events
            });
            if events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::ArrowUp
                            | egui::Key::ArrowDown
                            | egui::Key::ArrowLeft
                            | egui::Key::ArrowRight
                            | egui::Key::Home
                            | egui::Key::End
                            | egui::Key::Tab,
                        ..
                    }
                )
            }) {
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            if first_input {
                // Escape wins over all edit/copy intents in this frame, including
                // earlier discarded passes; TextEdit-owned Escape is untouched.
                let escape = events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::Escape,
                            ..
                        }
                    )
                });
                if escape {
                    if self.numeric_editor.pending {
                        self.worker.cancel.store(true, Ordering::Relaxed);
                    }
                    self.numeric_editor.editor = Token::default();
                    self.numeric_editor.pending = false;
                    self.numeric_editor.close_after_edit = false;
                    self.numeric_editor.intent = None;
                    self.numeric_editor.toolbar_retry = None;
                    self.numeric_editor.clipboard = None;
                    self.numeric_editor.anchor = [self.edit_row - 1, self.edit_col - 1];
                    self.numeric_editor.notice = Some(
                        "Selection and edit text reset; pending clipboard results discarded."
                            .into(),
                    );
                    self.numeric_editor.action_frame = Some(frame);
                    changed_selection = true;
                } else {
                    for event in events {
                        match event {
                            egui::Event::Copy | egui::Event::Paste(_) => {
                                let action = match event {
                                    egui::Event::Paste(text) => {
                                        if text.len() > variable_edit::MAX_TEXT_BYTES {
                                            self.cell_error =
                                                Some("Clipboard text exceeds 8 MiB".into());
                                            continue;
                                        }
                                        Action::Paste(text)
                                    }
                                    _ => Action::Copy,
                                };
                                match rectangle(
                                    self.numeric_editor.anchor,
                                    self.edit_row,
                                    self.edit_col,
                                ) {
                                    Ok(rect) => self
                                        .numeric_editor
                                        .admit(frame, Intent::Submit(action, rect)),
                                    Err(error) => self.cell_error = Some(error),
                                }
                            }
                            egui::Event::Cut => {
                                self.cell_error = Some(
                                    "Cut is unavailable; copy and paste preserve array dimensions."
                                        .into(),
                                )
                            }
                            egui::Event::Text(text) => {
                                if matches!(leaf, Array::Character(_))
                                    && single_utf16_unit(&text).is_none()
                                {
                                    self.cell_error = Some(CHAR_CELL_UNIT_ERROR.into());
                                    // The error label is drawn on the next frame and shifts
                                    // auto-ids, so the focused cell button disappears. Keep
                                    // the stable grid id so the next BMP keystroke still edits.
                                    ui.memory_mut(|memory| memory.request_focus(grid));
                                    self.numeric_editor.focus = Some(grid);
                                } else {
                                    self.begin_cell_edit(leaf, Some(text), frame);
                                }
                            }
                            egui::Event::Key {
                                key: egui::Key::A, ..
                            } => {
                                self.numeric_editor.anchor = [0, 0];
                                self.edit_row = leaf.rows();
                                self.edit_col = leaf.cols();
                                ui.memory_mut(|m| m.request_focus(grid));
                                self.numeric_editor.focus = Some(grid);
                                changed_selection = true;
                            }
                            egui::Event::Key {
                                key: egui::Key::Z,
                                modifiers,
                                ..
                            } => self.numeric_editor.admit(
                                frame,
                                if modifiers.shift {
                                    Intent::Redo
                                } else {
                                    Intent::Undo
                                },
                            ),
                            egui::Event::Key {
                                key: egui::Key::Y, ..
                            } => self.numeric_editor.admit(frame, Intent::Redo),
                            egui::Event::Key {
                                key: egui::Key::F2, ..
                            } => self.begin_cell_edit(leaf, None, frame),
                            egui::Event::Key { key, modifiers, .. } => {
                                let mut row = self.edit_row - 1;
                                let mut col = self.edit_col - 1;
                                match key {
                                    egui::Key::ArrowUp => row = row.saturating_sub(1),
                                    egui::Key::ArrowDown => row = (row + 1).min(leaf.rows() - 1),
                                    egui::Key::ArrowLeft => col = col.saturating_sub(1),
                                    egui::Key::ArrowRight => col = (col + 1).min(leaf.cols() - 1),
                                    egui::Key::Tab => {
                                        col = tab_column(col, modifiers.shift, leaf.cols())
                                    }
                                    egui::Key::Home => {
                                        col = 0;
                                        if modifiers.ctrl {
                                            row = 0;
                                        }
                                    }
                                    egui::Key::End => {
                                        col = leaf.cols() - 1;
                                        if modifiers.ctrl {
                                            row = leaf.rows() - 1;
                                        }
                                    }
                                    _ => {}
                                }
                                self.edit_row = row + 1;
                                self.edit_col = col + 1;
                                if !modifiers.shift || key == egui::Key::Tab {
                                    self.numeric_editor.anchor = [row, col];
                                }
                                self.numeric_editor.scroll_row = Some(row);
                                ui.memory_mut(|m| {
                                    m.move_focus(egui::FocusDirection::None);
                                    m.request_focus(grid);
                                });
                                self.numeric_editor.focus = Some(grid);
                                changed_selection = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        self.numeric_editor.input_frame = Some(frame);
        if self.numeric_editor.scroll_row.is_some() {
            self.first_col = reveal_column(self.first_col, self.edit_col, capacity);
        }
        let columns = self.numeric_editor.view.as_ref().map_or_else(
            || self.first_col - 1..(self.first_col - 1 + capacity).min(leaf.cols()),
            |view| view.columns.clone(),
        );
        let anchor = self.numeric_editor.anchor;
        let end = [self.edit_row - 1, self.edit_col - 1];
        let sel: Bounds = [
            anchor[0].min(end[0]),
            anchor[1].min(end[1]),
            anchor[0].max(end[0]),
            anchor[1].max(end[1]),
        ];
        let (rows_n, cols_n) = (leaf.rows(), leaf.cols());
        let editing = self.numeric_editor.editing;
        let dragging = self.numeric_editor.drag;
        let shift_now = ui.input(|i| i.modifiers.shift);
        let palette = tokens::palette(ui.ctx());
        let mut row_clicked: Option<(usize, bool)> = None;
        let mut col_clicked: Option<(usize, bool)> = None;
        let mut menu_pick: Option<(Menu, Bounds)> = None;
        let mut select_bounds: Option<Bounds> = None;
        let mut pressed: Option<(usize, usize, bool)> = None;
        let mut drag_over: Option<(usize, usize)> = None;
        let mut double_clicked: Option<(usize, usize)> = None;
        let mut editor_drawn = false;
        let selected = |row: usize, col: usize| {
            (anchor[0].min(end[0])..=anchor[0].max(end[0])).contains(&row)
                && (anchor[1].min(end[1])..=anchor[1].max(end[1])).contains(&col)
        };
        // Rows hold monospace cell buttons; derive the stride from the actual
        // button height so the scroll math matches the painted rows.
        let row_height = (ui.text_style_height(&egui::TextStyle::Monospace)
            + 2. * ui.spacing().button_padding.y)
            .max(ui.spacing().interact_size.y)
            .max(22.)
            .ceil();
        ui.horizontal(|ui| {
            ui.add_sized([ROW_LABEL_WIDTH, row_height], egui::Label::new("Row"));
            for col in columns.clone() {
                let whole = sel[0] == 0 && sel[2] + 1 == rows_n && (sel[1]..=sel[3]).contains(&col);
                let bounds = if whole {
                    sel
                } else {
                    [0, col, rows_n - 1, col]
                };
                let response = ui
                    .push_id(("col_header", col), |ui| {
                        ui.add_enabled_ui(enabled, |ui| {
                            ui.add_sized(
                                [CELL_WIDTH, row_height],
                                egui::Button::new(match leaf {
                                    Array::Table(t) => t.names()[col].clone(),
                                    _ => (col + 1).to_string(),
                                })
                                .selected(whole)
                                .truncate(),
                            )
                        })
                        .inner
                    })
                    .inner;
                #[cfg(test)]
                self.numeric_editor.col_headers.insert(col, response.rect);
                if response.secondary_clicked() && first_input {
                    select_bounds = Some(bounds);
                }
                if let Some(pick) = context_menu(&response, table) {
                    menu_pick = Some((pick, bounds));
                }
                if response.clicked() && first_input {
                    col_clicked = Some((col, shift_now));
                }
            }
        });
        ui.separator();
        let stride = row_height + ui.spacing().item_spacing.y;
        // show_rows uses floor(min), ceil(max)+1: reserve two overscan rows.
        // 480 grid formats leave room for field/tooltip work without truncating
        // a requested visible row. Tall windows retain a bounded scroll viewport.
        let row_capacity = 480 / columns.len();
        let height = self.numeric_editor.view.as_ref().map_or(
            ui.available_height()
                .min((row_capacity - 2) as f32 * stride)
                .max(stride * 2.),
            |v| v.height,
        );
        let replay = self.numeric_editor.view.is_some();
        // Dragging over cells selects; it must not scroll the area.
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("rooted_numeric_rows", name, target.path()))
            .scroll_source(
                egui::scroll_area::ScrollSource::SCROLL_BAR
                    | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
            )
            .min_scrolled_height(stride * 2.)
            .max_height(height);
        if let Some(view) = &self.numeric_editor.view {
            scroll = scroll
                .scroll_offset(view.offset)
                .scroll_source(egui::scroll_area::ScrollSource::NONE);
        } else {
            let offset = self.numeric_editor.resume_offset.take();
            if let Some(previous) = offset {
                scroll = scroll.scroll_offset(previous);
            }
            if let Some(row) = self.numeric_editor.scroll_row.take() {
                scroll = scroll.vertical_scroll_offset(reveal_row(
                    offset.map_or(0., |p| p.y),
                    row,
                    stride,
                    row_height,
                    height,
                ));
            }
        }
        let mut clicked = None;
        let output = scroll.show_viewport_themed(ui, |ui, viewport| {
            if !replay {
                self.numeric_editor.view = Some(GridView {
                    columns: columns.clone(),
                    height,
                    offset: viewport.min.to_vec2(),
                    next_offset: viewport.min.to_vec2(),
                });
            }
            ui.set_height((stride * leaf.rows() as f32 - ui.spacing().item_spacing.y).max(0.));
            let mut start = (viewport.min.y / stride).floor() as usize;
            let mut end = (viewport.max.y / stride).ceil() as usize + 1;
            if end > leaf.rows() {
                let count = end.saturating_sub(start);
                end = leaf.rows();
                start = end.saturating_sub(count);
            }
            let rect = egui::Rect::from_x_y_ranges(
                ui.max_rect().x_range(),
                ui.max_rect().top() + start as f32 * stride
                    ..=ui.max_rect().top() + end as f32 * stride,
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.skip_ahead_auto_ids(start);
                for row in start..end {
                    ui.horizontal(|ui| {
                        let whole =
                            sel[1] == 0 && sel[3] + 1 == cols_n && (sel[0]..=sel[2]).contains(&row);
                        let bounds = if whole {
                            sel
                        } else {
                            [row, 0, row, cols_n - 1]
                        };
                        let header = ui
                            .push_id(("row_header", row), |ui| {
                                ui.add_enabled_ui(enabled, |ui| {
                                    ui.add_sized(
                                        [ROW_LABEL_WIDTH, row_height],
                                        egui::Button::new(match leaf {
                                            Array::Table(t) => t.row_names().map_or_else(
                                                || (row + 1).to_string(),
                                                |names| names[row].clone(),
                                            ),
                                            _ => (row + 1).to_string(),
                                        })
                                        .selected(whole)
                                        .truncate(),
                                    )
                                })
                                .inner
                            })
                            .inner;
                        #[cfg(test)]
                        self.numeric_editor.row_headers.insert(row, header.rect);
                        if header.secondary_clicked() && first_input {
                            select_bounds = Some(bounds);
                        }
                        if let Some(pick) = context_menu(&header, table) {
                            menu_pick = Some((pick, bounds));
                        }
                        if header.clicked() && first_input {
                            row_clicked = Some((row, shift_now));
                        }
                        for col in columns.clone() {
                            if editing == Some([row, col]) {
                                editor_drawn = true;
                                self.cell_editor(
                                    ui,
                                    leaf,
                                    [row, col],
                                    egui::vec2(CELL_WIDTH, row_height),
                                    [grid, editor_id],
                                    text_limit,
                                    enabled,
                                    first_input,
                                    &intake,
                                    frame,
                                );
                                continue;
                            }
                            let text =
                                if let Some(text) = self.numeric_editor.display.get(&(row, col)) {
                                    text.clone()
                                } else {
                                    let text = if matches!(
                                        leaf,
                                        Array::Character(_)
                                            | Array::Str(_)
                                            | Array::Cell(_)
                                            | Array::Table(_)
                                    ) {
                                        variable_edit::cell_preview(leaf, row, col).unwrap()
                                    } else {
                                        format_scalar_cell(leaf.scalar(row, col).unwrap())
                                    };
                                    self.numeric_editor.formatted += 1;
                                    self.numeric_editor.display.insert((row, col), text.clone());
                                    text
                                };
                            let response = ui
                                .push_id((row, col), |ui| {
                                    ui.add_enabled_ui(enabled, |ui| {
                                        ui.add_sized(
                                            [CELL_WIDTH, row_height],
                                            egui::Button::new(
                                                RichText::new(
                                                    text.chars().take(128).collect::<String>(),
                                                )
                                                .monospace(),
                                            )
                                            // Claim drags so selecting does not move the window.
                                            .sense(egui::Sense::click_and_drag())
                                            .truncate()
                                            .selected(selected(row, col)),
                                        )
                                    })
                                    .inner
                                })
                                .inner;
                            #[cfg(test)]
                            self.numeric_editor.cells.insert((row, col), response.rect);
                            if [row, col] == anchor {
                                ui.painter().rect_stroke(
                                    response.rect.shrink(1.),
                                    0.,
                                    egui::Stroke::new(2., palette.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let bounds = if (sel[0]..=sel[2]).contains(&row)
                                && (sel[1]..=sel[3]).contains(&col)
                            {
                                sel
                            } else {
                                [row, col, row, col]
                            };
                            if response.secondary_clicked() && first_input {
                                select_bounds = Some(bounds);
                            }
                            if let Some(pick) = context_menu(&response, table) {
                                menu_pick = Some((pick, bounds));
                            }
                            let under_pointer = if enabled {
                                response.contains_pointer()
                            } else {
                                selectable && ui.rect_contains_pointer(response.rect)
                            };
                            if first_input && under_pointer {
                                // Only a moved pointer drags: the grid itself can shift
                                // under a still pointer when an error line disappears.
                                let (moved, press) = ui.input(|i| {
                                    let from = i.pointer.press_origin();
                                    let to = i.pointer.interact_pos();
                                    (
                                        i.pointer.primary_down()
                                            && from
                                                .zip(to)
                                                .is_some_and(|(a, b)| a.distance(b) > 6.),
                                        i.pointer.primary_pressed(),
                                    )
                                });
                                if press {
                                    pressed = Some((row, col, shift_now));
                                } else if moved && dragging {
                                    drag_over = Some((row, col));
                                }
                            }
                            if response.double_clicked() && first_input {
                                double_clicked = Some((row, col));
                            }
                            let response = response.on_hover_ui(|ui| {
                                if self
                                    .numeric_editor
                                    .tooltip
                                    .as_ref()
                                    .is_none_or(|(cell, _)| *cell != (row, col))
                                    && self.numeric_editor.formatted < 512
                                {
                                    self.numeric_editor.formatted += 1;
                                    self.numeric_editor.tooltip = Some((
                                        (row, col),
                                        variable_edit::cell_literal(leaf, row, col).unwrap(),
                                    ));
                                }
                                if let Some((cell, text)) = &self.numeric_editor.tooltip
                                    && *cell == (row, col)
                                {
                                    ui.add(
                                        egui::Label::new(RichText::new(text).monospace()).wrap(),
                                    );
                                }
                            });
                            if response.has_focus() {
                                self.numeric_editor.focus = Some(response.id);
                                ui.memory_mut(|m| {
                                    m.set_focus_lock_filter(
                                        response.id,
                                        egui::EventFilter {
                                            horizontal_arrows: true,
                                            vertical_arrows: true,
                                            ..Default::default()
                                        },
                                    )
                                });
                            }
                            // A mouse click was already handled when it was pressed.
                            if response.clicked() && first_input && !was_drag {
                                clicked = Some((row, col, ui.input(|i| i.modifiers.shift)));
                            }
                        }
                    });
                }
            });
            // Scrolled out of view: keep the editor alive at its real position, so
            // the draft and the keyboard survive. Typing scrolls back to it.
            if let Some([row, col]) = editing
                && !editor_drawn
                && row < rows_n
                && col < cols_n
            {
                editor_drawn = true;
                let gap = ui.spacing().item_spacing.x;
                let at = ui.max_rect().min
                    + egui::vec2(
                        ROW_LABEL_WIDTH
                            + gap
                            + col.saturating_sub(columns.start) as f32 * (CELL_WIDTH + gap),
                        row as f32 * stride,
                    );
                let size = egui::vec2(CELL_WIDTH, row_height);
                let rect = egui::Rect::from_min_size(at, size);
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    if !columns.contains(&col) {
                        // Hidden by "First visible column", not by scrolling.
                        ui.set_clip_rect(egui::Rect::NOTHING);
                    }
                    self.cell_editor(
                        ui,
                        leaf,
                        [row, col],
                        size,
                        [grid, editor_id],
                        text_limit,
                        enabled,
                        first_input,
                        &intake,
                        frame,
                    );
                });
            }
        });
        if let Some(event) = &intake.replayed {
            // Replayed keys are for the grid only, not for widgets drawn later.
            ui.input_mut(|i| i.events.retain(|other| other != event));
        }
        #[cfg(test)]
        {
            self.numeric_editor.grid_clip = Some(output.inner_rect.intersect(ui.clip_rect()));
        }
        if !replay && let Some(view) = &mut self.numeric_editor.view {
            view.next_offset = output.state.offset;
        }
        debug_assert!(self.numeric_editor.formatted <= 512);
        let queueing = !self.numeric_editor.queue.is_empty();
        let mut dropped_selection = false;
        if let Some((row, col, extend)) = clicked.filter(|_| pressed.is_none()) {
            focus_grid = true;
            if queueing {
                let item = Queued::Select([row, col], extend);
                dropped_selection = !self.numeric_editor.enqueue(item);
            } else {
                self.select_cell([row, col], extend);
                changed_selection = true;
            }
        }
        let set = |this: &mut Self, b: Bounds| {
            this.numeric_editor.anchor = [b[0], b[1]];
            this.edit_row = b[2] + 1;
            this.edit_col = b[3] + 1;
        };
        if let Some((row, col, shift)) = pressed {
            self.numeric_editor.drag = true;
            if queueing {
                // Keys typed before this click still belong to the old selection.
                let item = Queued::Select([row, col], shift);
                dropped_selection = !self.numeric_editor.enqueue(item);
                focus_grid |= self.numeric_editor.editing.is_none();
            } else {
                self.select_cell([row, col], shift);
                focus_grid = true;
                changed_selection = true;
            }
        } else if let Some((row, col)) = drag_over.filter(|_| !queueing)
            && (row + 1, col + 1) != (self.edit_row, self.edit_col)
        {
            self.edit_row = row + 1;
            self.edit_col = col + 1;
            changed_selection = true;
        }
        if let Some((row, shift)) = row_clicked {
            let top = if shift {
                self.numeric_editor.anchor[0]
            } else {
                row
            };
            set(self, [top, 0, row, cols_n - 1]);
            self.numeric_editor.anchor[0] = top;
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
            changed_selection = true;
        }
        if let Some((col, shift)) = col_clicked {
            let left = if shift {
                self.numeric_editor.anchor[1]
            } else {
                col
            };
            set(self, [0, left, rows_n - 1, col]);
            self.numeric_editor.anchor[1] = left;
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
            changed_selection = true;
        }
        if let Some(bounds) = select_bounds {
            set(self, bounds);
            changed_selection = true;
        }
        if let Some((row, col)) = double_clicked.filter(|_| !queueing) {
            set(self, [row, col, row, col]);
            self.begin_cell_edit(leaf, None, frame);
        }
        if let Some((item, b)) = menu_pick.filter(|_| first_input) {
            focus_grid = true;
            let (count_rows, count_cols) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
            let shape = |shape| Some(Action::Reshape(shape));
            let action = match item {
                Menu::Copy => Rect::new(b[0], b[1], count_rows, count_cols)
                    .map(|rect| (Action::Copy, rect))
                    .map_err(|e| self.cell_error = Some(e))
                    .ok(),
                Menu::Paste => {
                    self.numeric_editor.admit(frame, Intent::RequestPaste);
                    None
                }
                Menu::RowAbove => shape(variable_edit::Shape::InsertRows {
                    at: b[0],
                    count: count_rows,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
                Menu::RowBelow => shape(variable_edit::Shape::InsertRows {
                    at: b[2] + 1,
                    count: count_rows,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
                Menu::ColLeft => shape(variable_edit::Shape::InsertCols {
                    at: b[1],
                    count: count_cols,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
                Menu::ColRight => shape(variable_edit::Shape::InsertCols {
                    at: b[3] + 1,
                    count: count_cols,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
                Menu::DeleteRows => shape(variable_edit::Shape::DeleteRows {
                    at: b[0],
                    count: count_rows,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
                Menu::DeleteCols => shape(variable_edit::Shape::DeleteCols {
                    at: b[1],
                    count: count_cols,
                })
                .map(|a| (a, Rect::new(0, 0, 1, 1).unwrap())),
            };
            if let Some((action, rect)) = action {
                self.numeric_editor
                    .admit(frame, Intent::Submit(action, rect));
            }
        }
        if first_input && editing.is_some() && !editor_drawn {
            self.numeric_editor.editing = None;
            self.numeric_editor.refresh_literal = true;
        }
        if changed_selection && self.numeric_editor.editing.is_none() {
            // Focus can leave the literal field for Copy or Apply. Only a
            // selection change submits the draft to the cell we just left.
            if self.numeric_editor.toolbar_dirty && !escape {
                let [row, col] = toolbar_cell;
                if !enabled || self.numeric_editor.intent.is_some() {
                    self.select_cell(toolbar_cell, false);
                } else if !variable_edit::cell_literal(leaf, row, col)
                    .is_ok_and(|v| v == self.edit_value)
                {
                    self.numeric_editor.toolbar_retry =
                        Some((toolbar_cell, self.edit_value.clone()));
                    self.numeric_editor.admit(
                        frame,
                        Intent::Submit(
                            Action::Literal(std::mem::take(&mut self.edit_value)),
                            Rect::new(row, col, 1, 1).unwrap(),
                        ),
                    );
                    self.numeric_editor.toolbar_dirty = false;
                } else {
                    self.numeric_editor.toolbar_dirty = false;
                }
            }
            if !self.numeric_editor.toolbar_dirty || escape {
                self.refresh_numeric_literal(leaf);
            }
            self.cell_error = None;
        }
        if dropped_selection {
            self.cell_error = Some(QUEUE_DROPPED.into());
        } else if focus_grid || changed_selection {
            self.numeric_editor.blocked = false;
        }
        if focus_grid || (released && self.numeric_editor.editing.is_none()) {
            ui.memory_mut(|m| m.request_focus(grid));
            self.numeric_editor.focus = Some(grid);
        }
        if self.numeric_editor.refresh_literal
            || self.numeric_editor.scroll_row.is_some()
            || (!self.numeric_editor.queue.is_empty() && !self.busy)
        {
            ui.ctx().request_repaint();
        }
        self.finish_variable_intent(ui, target, enabled, frame, grid);
    }
    fn finish_variable_intent(
        &mut self,
        ui: &mut egui::Ui,
        target: Target,
        enabled: bool,
        frame: u64,
        grid: egui::Id,
    ) {
        if enabled && !ui.ctx().will_discard() && self.numeric_editor.action_frame != Some(frame) {
            // Publish the completed Copy before a new intent can set busy again.
            if !self.busy
                && let Some(text) = self.numeric_editor.clipboard.take()
            {
                if !self.worker.cancel.load(Ordering::Relaxed) {
                    ui.ctx().copy_text(text);
                } else {
                    self.cell_error = Some("Copy cancelled".into());
                }
            }
            if let Some((intent_frame, generation, intent)) = self.numeric_editor.intent.take()
                && intent_frame == frame
                && generation.same(&self.numeric_editor.editor)
            {
                self.numeric_editor.action_frame = Some(frame);
                // Keyboard shortcuts and context menus bypass the toolbar buttons.
                if self.numeric_editor.toolbar_dirty
                    && !matches!(intent, Intent::Submit(Action::Copy | Action::CopyText, _))
                {
                    self.cell_error = Some("Apply or cancel the value field first.".into());
                    return;
                }
                match intent {
                    Intent::RequestPaste => {
                        ui.memory_mut(|m| m.request_focus(grid));
                        self.numeric_editor.focus = Some(grid);
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    }
                    Intent::Undo | Intent::Redo => {
                        let undo = matches!(intent, Intent::Undo);
                        let entry = self
                            .numeric_editor
                            .history
                            .get(target.name())
                            .and_then(|h| {
                                if undo { h.undo.last() } else { h.redo.last() }.cloned()
                            });
                        match entry {
                            None => {
                                self.cell_error = Some(format!(
                                    "Nothing to {}",
                                    if undo { "undo" } else { "redo" }
                                ))
                            }
                            Some(entry) if !entry.from.same_snapshot(target.expected_root()) => {
                                self.numeric_editor.history.remove(target.name());
                                self.cell_error = Some(format!(
                                    "{} refused: {} was changed outside the editor",
                                    if undo { "Undo" } else { "Redo" },
                                    target.name()
                                ));
                            }
                            Some(entry) => {
                                let rectangle = Rect::new(0, 0, 1, 1).unwrap();
                                let action = Action::Restore(entry.to.clone());
                                let inflight = if undo {
                                    Inflight::Undo(entry)
                                } else {
                                    Inflight::Redo(entry)
                                };
                                self.submit_variable_request(
                                    ui, target, rectangle, action, inflight, grid,
                                );
                            }
                        }
                    }
                    Intent::Submit(action, rectangle) => {
                        let inflight = match &action {
                            Action::Copy | Action::CopyText => Inflight::Read,
                            _ => Inflight::Edit(target.expected_root().clone()),
                        };
                        self.submit_variable_request(ui, target, rectangle, action, inflight, grid);
                    }
                }
            }
        }
    }
    fn submit_variable_request(
        &mut self,
        ui: &mut egui::Ui,
        target: Target,
        rectangle: Rect,
        action: Action,
        inflight: Inflight,
        grid: egui::Id,
    ) {
        let request = Request {
            revision: self.numeric_editor.revision.clone().unwrap(),
            editor: self.numeric_editor.editor.clone(),
            target,
            rectangle,
            action,
        };
        self.submit(Job::RootedVariable(Box::new(request)));
        self.numeric_editor.pending = self.busy;
        self.numeric_editor.inflight = inflight;
        if self.busy {
            // Cells have layout-dependent widget IDs and become disabled while a
            // worker runs. Keep keyboard ownership on the persistent grid before
            // either transition. Do not steal focus from the literal field or toolbar.
            let cell_focus = self.numeric_editor.focus;
            let retained = ui.memory_mut(|memory| {
                if memory.has_focus(grid) || cell_focus.is_some_and(|id| memory.has_focus(id)) {
                    memory.request_focus(grid);
                    true
                } else {
                    false
                }
            });
            if retained {
                self.numeric_editor.focus = Some(grid);
            }
            self.cell_error = None;
        } else {
            self.restore_toolbar_draft();
            self.cell_error = Some(self.status.clone());
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    fn value(n: f64) -> Array {
        matrust::Matrix::scalar(n).into()
    }

    fn edit(before: &Array, after: &Array) -> Entry {
        Entry {
            from: after.clone(),
            to: before.clone(),
        }
    }

    #[test]
    fn history_charges_shared_snapshots_once_and_preserves_the_nearest_undo() {
        let [a, b, c] = [value(1.), value(2.), value(3.)];
        let mut history = History::default();
        history.undo.push(edit(&a, &b));
        let one = history.retained_bytes();
        history.undo.push(edit(&b, &c));
        let two = history.retained_bytes();
        assert_eq!(two, one + std::mem::size_of::<Entry>() + c.retained_bytes());
        history.undo.pop();
        history.redo.push(edit(&c, &b));
        assert_eq!(history.retained_bytes(), two);
        // An external replacement may break the chain, even at the same value.
        history.redo[0].from = value(2.);
        assert_eq!(history.retained_bytes(), two + b.retained_bytes());
        history.redo.clear();
        history.undo.push(edit(&b, &c));
        let mut histories = BTreeMap::from([("A".into(), history)]);
        assert_eq!(
            limit_history(&mut histories, "A", one),
            Some(HISTORY_TRIMMED)
        );
        assert_eq!(histories["A"].bytes, one);
        assert!(histories["A"].undo[0].to.same_snapshot(&b));
    }

    #[test]
    fn history_budget_spans_variables_and_rejects_a_single_oversized_edit_locally() {
        let mut histories = BTreeMap::<String, History>::new();
        let entry = edit(&value(1.), &value(2.));
        histories.entry("A".into()).or_default().undo.push(entry);
        let limit = histories["A"].retained_bytes();
        assert_eq!(limit_history(&mut histories, "A", limit), None);
        let large = matrust::Matrix::filled(2, 2, 0.).unwrap().into();
        histories
            .entry("B".into())
            .or_default()
            .undo
            .push(edit(&large, &value(3.)));
        assert_eq!(limit_history(&mut histories, "B", limit), Some(NO_UNDO));
        assert!(!histories.contains_key("B"));
        let mut other = History::default();
        other.redo.push(edit(&value(4.), &value(5.)));
        histories.insert("C".into(), other);
        assert_eq!(
            limit_history(&mut histories, "C", limit),
            Some(HISTORY_TRIMMED)
        );
        assert!(!histories.contains_key("A"));
        assert_eq!(histories["C"].redo.len(), 1);
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::*;

    #[test]
    fn keyboard_navigation_scrolls_only_at_visible_grid_edges() {
        for col in 10..=17 {
            assert_eq!(reveal_column(10, col, GRID_COLUMNS), 10);
        }
        assert_eq!(reveal_column(10, 9, GRID_COLUMNS), 9);
        assert_eq!(reveal_column(10, 18, GRID_COLUMNS), 11);
        assert_eq!(reveal_column(10, 1, GRID_COLUMNS), 1);
        assert_eq!(reveal_column(1, 250, GRID_COLUMNS), 243);
        assert_eq!(grid_columns(630., 8., 12.), 5);
        assert_eq!(grid_columns(20., 8., 12.), 1);
        assert_eq!(grid_columns(1200., 8., 12.), GRID_COLUMNS);
        assert_eq!(reveal_column(3, 8, 5), 4);
        assert_eq!(reveal_column(3, 8, 1), 8);
        // Rows 3..=5 are fully visible. Preserve even fractional wheel offsets.
        let offset = |row| reveal_row(65.5, row, 24., 20., 80.);
        for row in 3..=5 {
            assert_eq!(offset(row), 65.5);
        }
        assert_eq!(offset(2), 48.);
        assert_eq!(offset(6), 84.);
        assert_eq!(offset(0), 0.);
        assert_eq!(reveal_row(1., 2, 24., 20., 0.), 48.);
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton};
    use std::time::{Duration, Instant};

    struct Ui {
        ctx: egui::Context,
        app: Workspace,
        time: f64,
        size: egui::Vec2,
    }
    impl Ui {
        fn open(source: &str) -> Self {
            let ctx = egui::Context::default();
            let app = Workspace::with_context(ctx.clone(), true);
            let mut ui = Self {
                ctx,
                app,
                time: 0.,
                size: egui::vec2(1100., 760.),
            };
            ui.app.run(source.into());
            ui.finish();
            ui.app.inspect_variable("A".into());
            ui.idle();
            ui
        }
        fn frame(&mut self, events: Vec<Event>) {
            self.draw(events);
        }
        fn draw(&mut self, events: Vec<Event>) -> egui::FullOutput {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            crate::headless::run(&self.ctx, input, |ctx| app.variable_editor(ctx))
        }
        fn idle(&mut self) {
            for _ in 0..4 {
                self.frame(vec![]);
            }
        }
        /// Receive one worker reply without drawing.
        fn finish(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while self.app.busy && Instant::now() < deadline {
                self.app.receive();
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!self.app.busy, "{}", self.app.status);
        }
        /// Draw and receive until all waiting input was replayed.
        fn settle(&mut self) {
            for _ in 0..200 {
                self.finish();
                self.frame(vec![]);
                if !self.app.busy && self.app.numeric_editor.queue.is_empty() {
                    self.idle();
                    if !self.app.busy {
                        return;
                    }
                }
            }
            panic!("queue never drained");
        }
        fn key(&mut self, key: Key) {
            self.frame(vec![press(key, Modifiers::NONE)]);
        }
        fn text(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
        }
        fn button(&mut self, pos: egui::Pos2, button: PointerButton, pressed: bool) {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        fn click_at(&mut self, pos: egui::Pos2) {
            self.button(pos, PointerButton::Primary, true);
            self.button(pos, PointerButton::Primary, false);
        }
        fn click_close(&mut self) {
            let id = self.app.numeric_editor.close_id.unwrap();
            let center = self.ctx.read_response(id).unwrap().rect.center();
            self.click_at(center);
        }
        fn toolbar_button(&mut self, label: &str) -> egui::Pos2 {
            self.draw(vec![])
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing toolbar button {label}"))
        }
        fn click(&mut self, row: usize, col: usize) {
            let pos = self.app.numeric_editor.cells[&(row, col)].center();
            self.click_at(pos);
        }
        fn value(&self, row: usize, col: usize) -> f64 {
            match self.app.variables["A"].scalar(row, col).unwrap() {
                matrust::Scalar::Real(value) => value,
                other => panic!("{other:?}"),
            }
        }
        fn nonzero(&self) -> Vec<(usize, usize, f64)> {
            let a = &self.app.variables["A"];
            (0..a.rows())
                .flat_map(|r| (0..a.cols()).map(move |c| (r, c)))
                .map(|(r, c)| (r, c, self.value(r, c)))
                .filter(|cell| cell.2 != 0.)
                .collect()
        }
        fn grid_focused(&self) -> bool {
            let focus = self.app.numeric_editor.focus;
            focus.is_some() && self.ctx.memory(|m| m.focused()) == focus
        }
    }
    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn switching_variables_running_and_quitting_do_not_replace_a_draft() {
        let mut ui = Ui::open("A=zeros(2); B=3;");
        ui.click(0, 0);
        ui.text("7");
        ui.idle();
        ui.app.inspect_variable("B".into());
        assert_eq!(ui.app.editing_variable.as_deref(), Some("A"));
        ui.app.run_document(None);
        assert!(!ui.app.busy);
        ui.app.request_quit(&ui.ctx);
        assert!(!ui.app.allow_close && !ui.app.pending_quit);
        assert_eq!(ui.app.edit_value, "7");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(
            ui.app.variables["A"].scalar(0, 0).unwrap(),
            matrust::Scalar::Real(7.)
        );
        ui.app.inspect_variable("B".into());
        assert_eq!(ui.app.editing_variable.as_deref(), Some("B"));
    }

    #[test]
    fn compact_editor_keeps_headers_and_keyboard_cursor_inside_the_viewport() {
        let mut ui = Ui::open("A=zeros(20,20);");
        // 1024 × 640 at 150% zoom, then a narrower logical viewport.
        for size in [egui::vec2(683., 427.), egui::vec2(480., 325.)] {
            ui.size = size;
            ui.idle();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let window = ui
                .ctx
                .memory(|m| m.area_rect(egui::Id::new("variable_editor")))
                .unwrap();
            assert!(screen.expand(1.).contains_rect(window), "{window:?}");
            let first = ui.app.first_col - 1;
            let view = ui.app.numeric_editor.view.as_ref().unwrap();
            assert!((1..GRID_COLUMNS).contains(&view.columns.len()));
            let last = view.columns.end - 1;
            let clip = ui.app.numeric_editor.grid_clip.unwrap();
            for col in first..=last {
                let cell = ui.app.numeric_editor.cells[&(0, col)];
                let header = ui.app.numeric_editor.col_headers[&col];
                assert!((cell.center().x - header.center().x).abs() < 1.);
                assert!(clip.expand(1.).contains_rect(cell), "{clip:?} {cell:?}");
            }
            ui.click(0, last);
            ui.key(Key::Tab);
            ui.idle();
            assert_eq!(ui.app.edit_col, last + 2);
            let grid = &ui.app.numeric_editor;
            assert!(
                grid.grid_clip
                    .unwrap()
                    .expand(1.)
                    .contains_rect(grid.cells[&(0, last + 1)])
            );
        }
    }

    #[test]
    fn closing_a_draft_keeps_both_the_blur_commit_and_earlier_undo() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("3");
        ui.key(Key::Enter);
        ui.settle();
        ui.click(1, 1);
        ui.text("7");
        ui.idle();
        ui.click_close();
        assert!(ui.app.busy);
        ui.settle();
        assert!(ui.app.editing_variable.is_none());
        assert_eq!(ui.nonzero(), [(0, 0, 3.), (1, 1, 7.)]);
        ui.app.inspect_variable("A".into());
        ui.idle();
        for count in [1, 0] {
            ui.frame(vec![press(Key::Z, Modifiers::CTRL)]);
            ui.settle();
            assert_eq!(ui.nonzero().len(), count);
        }
    }

    #[test]
    fn closing_invalid_or_queued_input_leaves_the_editor_open() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("(");
        ui.idle();
        ui.click_close();
        ui.settle();
        assert!(ui.app.cell_error.is_some());
        assert_eq!(ui.app.editing_variable.as_deref(), Some("A"));
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("1");
        ui.key(Key::Enter);
        ui.key(Key::ArrowDown);
        ui.text("2");
        ui.key(Key::Enter);
        ui.click_close();
        ui.settle();
        assert_eq!(ui.app.editing_variable.as_deref(), Some("A"));
        assert_eq!(ui.nonzero(), [(0, 0, 1.), (1, 0, 2.)]);
    }

    #[test]
    fn rename_moves_variable_history_and_delete_releases_it() {
        use super::workspace_edit::{Action, Request};
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("3");
        ui.key(Key::Enter);
        ui.settle();
        for (name, action) in [
            ("A", Action::Rename("B".into())),
            ("B", Action::Remove { all: false }),
        ] {
            let targets = BTreeMap::from([(name.into(), ui.app.variables[name].clone())]);
            ui.app
                .submit(Job::EditWorkspace(Box::new(Request { targets, action })));
            ui.settle();
            assert!(!ui.app.numeric_editor.history.contains_key(name));
            if name == "A" {
                assert_eq!(ui.app.numeric_editor.history["B"].undo.len(), 1);
                ui.frame(vec![press(Key::Z, Modifiers::CTRL)]);
                ui.settle();
                assert_eq!(ui.app.numeric_editor.history["B"].redo.len(), 1);
            }
        }
        assert!(ui.app.numeric_editor.history.is_empty());
    }

    #[test]
    fn tab_commits_and_moves_one_column_each_way() {
        for wait in [true, false] {
            let mut ui = Ui::open("A=zeros(5);");
            ui.click(4, 0);
            for digit in ["7", "8", "9"] {
                ui.text(digit);
                ui.key(Key::Tab);
                if wait {
                    ui.settle();
                    assert!(ui.grid_focused());
                }
            }
            ui.settle();
            assert_eq!(ui.nonzero(), [(4, 0, 7.), (4, 1, 8.), (4, 2, 9.)]);
            assert_eq!((ui.app.edit_row, ui.app.edit_col), (5, 4));
            ui.text("6");
            ui.frame(vec![press(Key::Tab, Modifiers::SHIFT)]);
            ui.settle();
            assert_eq!(ui.value(4, 3), 6.);
            assert_eq!((ui.app.edit_row, ui.app.edit_col), (5, 3));
            assert_eq!(ui.app.edit_value, "9");
        }
    }

    #[test]
    fn keys_of_one_frame_reach_the_cells_they_were_typed_for() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        let tab = press(Key::Tab, Modifiers::NONE);
        ui.frame(vec![
            Event::Text("1".into()),
            Event::Text("2".into()),
            tab.clone(),
            Event::Text("3".into()),
            tab,
        ]);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 12.), (0, 1, 3.)]);
    }

    #[test]
    fn clicking_another_cell_keeps_the_keyboard_through_commit_and_error() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 2);
        ui.text("5");
        ui.click(2, 2);
        ui.settle();
        assert!(ui.grid_focused());
        ui.text("6");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 2, 5.), (2, 2, 6.)]);
        // Click while the commit is still running.
        ui.text("7");
        ui.key(Key::Enter);
        assert!(ui.app.busy);
        ui.click(3, 3);
        ui.settle();
        assert!(ui.grid_focused());
        assert_eq!((ui.app.edit_row, ui.app.edit_col), (4, 4));
        // The error line disappears between press and release and moves the grid.
        ui.text("(");
        ui.key(Key::Enter);
        ui.settle();
        assert!(ui.app.cell_error.is_some());
        ui.click(1, 1);
        ui.idle();
        assert_eq!((ui.app.edit_row, ui.app.edit_col), (2, 2));
        ui.text("8");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 2, 5.), (1, 1, 8.), (2, 2, 7.)]);
    }

    #[test]
    fn typing_ahead_of_a_slow_commit_is_replayed_in_order() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("1");
        ui.key(Key::Enter);
        assert!(ui.app.busy);
        // No reply is received until everything was typed.
        for digit in ["2", "3", "4"] {
            ui.key(Key::ArrowDown);
            ui.text(digit);
            ui.text("5");
            ui.key(Key::Backspace);
            ui.key(Key::Enter);
        }
        ui.click(4, 4);
        ui.text("9");
        ui.key(Key::Enter);
        assert_eq!(ui.nonzero(), []);
        ui.settle();
        assert_eq!(
            ui.nonzero(),
            [(0, 0, 1.), (1, 0, 2.), (2, 0, 3.), (3, 0, 4.), (4, 4, 9.)]
        );
        assert!(ui.app.cell_error.is_none());
    }

    #[test]
    fn a_failed_commit_escape_or_focus_change_discards_waiting_input() {
        for case in 0..3 {
            let mut ui = Ui::open("A=zeros(5);");
            ui.click(0, 0);
            ui.text(if case == 0 { "(" } else { "1" });
            ui.key(Key::Enter);
            assert!(ui.app.busy);
            ui.key(Key::ArrowDown);
            ui.text("2");
            ui.key(Key::Enter);
            match case {
                0 => {}
                1 => ui.key(Key::Escape),
                _ => {
                    ui.ctx.memory_mut(|m| m.request_focus("elsewhere".into()));
                    ui.frame(vec![]);
                }
            }
            ui.settle();
            // Keys still arriving after the loss must not hit a wrong cell.
            ui.text("3");
            ui.key(Key::Enter);
            ui.settle();
            // On a busy computer Escape also stops the first commit.
            if case == 1 && ui.nonzero().is_empty() {
                continue;
            }
            let expected: &[_] = if case == 0 { &[] } else { &[(0, 0, 1.)] };
            assert_eq!(ui.nonzero(), expected, "case {case}");
        }
        // Waiting input never reaches another variable.
        let mut ui = Ui::open("A=zeros(5);B=zeros(5);");
        let b = ui.app.variables["B"].clone();
        ui.click(0, 0);
        ui.text("1");
        ui.key(Key::Enter);
        ui.key(Key::ArrowDown);
        ui.text("2");
        ui.key(Key::Enter);
        ui.app.inspect_variable("B".into());
        ui.settle();
        assert!(ui.app.variables["B"].same_snapshot(&b));
        // Switching away is refused until the original grid drains its edits.
        assert_eq!(ui.app.editing_variable.as_deref(), Some("A"));
        assert_eq!(ui.nonzero(), [(0, 0, 1.), (1, 0, 2.)]);
    }

    #[test]
    fn paste_and_typing_in_one_frame_publish_both_edits_in_order() {
        let mut ui = Ui::open("A=zeros(2);");
        ui.click(0, 0);
        ui.frame(vec![
            Event::Paste("1".into()),
            Event::Text("2".into()),
            Event::Text("3".into()),
            press(Key::Enter, Modifiers::NONE),
        ]);
        ui.finish();
        assert_eq!(ui.value(0, 0), 1.);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 23.)]);
        assert!(ui.app.cell_error.is_none());
    }

    #[test]
    fn queued_clicks_and_typed_text_share_the_input_limits() {
        let mut state = State::default();
        for _ in 0..TYPE_AHEAD_LIMIT {
            assert!(state.enqueue(Queued::Select([0, 1], false)));
        }
        assert!(!state.enqueue(Queued::Select([1, 1], false)));
        assert!(state.blocked && state.queue.is_empty());

        let mut state = State::default();
        let full = "x".repeat(variable_edit::MAX_TEXT_BYTES);
        assert!(state.enqueue(Queued::Event(Event::Paste(full))));
        assert!(!state.enqueue(Queued::Event(Event::Text("1".into()))));
        assert!(state.blocked && state.queue.is_empty());
    }

    #[test]
    fn waiting_input_is_bounded() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(0, 0);
        ui.text("1");
        ui.key(Key::Enter);
        ui.frame(vec![Event::Text("2".into()); TYPE_AHEAD_LIMIT + 1]);
        assert!(ui.app.numeric_editor.queue.is_empty());
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 1.)]);
        // The dropped tail stays dropped, and one click makes the grid usable.
        ui.key(Key::Tab);
        ui.text("3");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 1.)]);
        assert!(ui.grid_focused());
        ui.click(1, 1);
        ui.text("4");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 1.), (1, 1, 4.)]);
    }

    #[test]
    fn input_waiting_for_another_command_is_dropped_when_the_grid_refreshes() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(2, 2);
        ui.app.run("A=zeros(4);".into());
        ui.text("5");
        ui.key(Key::Enter);
        ui.finish();
        ui.frame(vec![]);
        // The selection is back at (1,1): the rest of the typing must not hit it.
        ui.text("6");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), []);
    }

    #[test]
    fn paste_typed_during_copy_never_uses_the_old_clipboard() {
        let mut ui = Ui::open("A=[1 2;3 4];");
        ui.click(0, 0);
        ui.frame(vec![Event::Copy]);
        assert!(ui.app.busy);
        ui.frame(vec![Event::Paste("99".into())]);
        ui.settle();
        assert_eq!(ui.value(0, 0), 1.);
        assert!(ui.app.cell_error.is_some());
    }

    #[test]
    fn paste_on_the_copy_reply_frame_cannot_write_stale_clipboard_text() {
        let mut ui = Ui::open("A=[1 2;3 4];");
        ui.click(0, 0);
        ui.frame(vec![Event::Copy]);
        ui.finish(); // Worker finished, but no frame has published its text.
        let output = ui.draw(vec![Event::Paste("99".into())]);
        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text.trim() == "1")
        }));
        ui.settle();
        assert_eq!(ui.value(0, 0), 1.);
        assert_eq!(
            ui.app.cell_error.as_deref(),
            Some("Paste ignored while Copy was running; paste again.")
        );
        ui.frame(vec![Event::Paste("42".into())]);
        ui.settle();
        assert_eq!(ui.value(0, 0), 42.);
    }

    #[test]
    fn scrolling_keeps_the_draft_and_the_keyboard() {
        let mut ui = Ui::open("A=zeros(200,3);");
        ui.click(0, 0);
        ui.text("4");
        ui.idle();
        let pos = ui.app.numeric_editor.cells[&(3, 1)].center();
        ui.frame(vec![
            Event::PointerMoved(pos),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -1500.),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            },
        ]);
        for _ in 0..10 {
            ui.idle();
        }
        assert!(ui.app.numeric_editor.view.as_ref().unwrap().next_offset.y > 300.);
        assert_eq!(ui.app.numeric_editor.editing, Some([0, 0]));
        ui.text("2");
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(0, 0, 42.)]);
    }

    #[test]
    fn opening_focuses_the_grid_once() {
        let mut ui = Ui::open("A=zeros(5);");
        assert!(ui.grid_focused());
        ui.key(Key::ArrowDown);
        assert_eq!(ui.app.edit_row, 2);
        // A refresh by another command must not take the keyboard again.
        let other = egui::Id::new("command");
        ui.ctx.memory_mut(|m| m.request_focus(other));
        ui.app.run("A=ones(3);".into());
        ui.finish();
        ui.ctx.memory_mut(|m| m.request_focus(other));
        ui.idle();
        // `other` is never drawn, so egui itself clears it; the grid must not claim it.
        assert_eq!(ui.app.variables["A"].rows(), 3);
        assert!(!ui.grid_focused());
    }

    #[test]
    fn workspace_click_opening_a_second_grid_keeps_the_keyboard() {
        let mut ui = Ui::open("A=zeros(5); B=zeros(5);");
        let outside = egui::pos2(1080., 45.);
        for name in ["B", "A"] {
            ui.app.editing_variable = None;
            ui.idle();
            ui.button(outside, PointerButton::Primary, true);
            ui.app.inspect_variable(name.into());
            ui.button(outside, PointerButton::Primary, false);
            // A different widget may process the opening click after the grid.
            ui.ctx
                .memory_mut(|m| m.request_focus(egui::Id::new("workspace_row")));
            ui.idle();
            assert!(ui.grid_focused(), "{name}");
            ui.key(Key::ArrowDown);
            ui.text("9");
            ui.key(Key::Enter);
            ui.settle();
            assert_eq!(
                ui.app.variables[name].as_numeric().unwrap().data()[1],
                9.,
                "{name}"
            );
        }
    }

    #[test]
    fn toolbar_click_cannot_replace_an_in_cell_commit() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(1, 1);
        ui.text("3");
        ui.key(Key::Enter);
        ui.settle();
        for (n, label) in ["Copy cell", "Copy selection", "Paste selection", "Undo"]
            .iter()
            .enumerate()
        {
            ui.click(1, 1);
            ui.text(&(n + 4).to_string());
            ui.idle();
            let button = ui.toolbar_button(label);
            ui.click_at(button);
            ui.settle();
            // A disabled button can leave the editor open or cause a blur.
            if ui.app.numeric_editor.editing.is_some() {
                ui.click(1, 1);
                ui.key(Key::Enter);
                ui.settle();
            }
            assert_eq!(ui.value(1, 1), (n + 4) as f64, "{label}");
        }
    }

    #[test]
    fn disabling_an_editor_preserves_the_draft_without_stealing_focus() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(1, 1);
        ui.text("7");
        ui.idle();
        let editor = ui.ctx.memory(|m| m.focused().unwrap());
        ui.app.pending_quit = true;
        ui.ctx.memory_mut(|m| m.surrender_focus(editor));
        ui.idle();
        assert_eq!(ui.app.numeric_editor.editing, Some([1, 1]));
        assert_eq!(ui.app.edit_value, "7");
        assert!(!ui.app.busy);
        ui.app.pending_quit = false;
        ui.idle();
        assert!(ui.ctx.memory(|m| m.has_focus(editor)));
        ui.text("8");
        ui.app.busy = true;
        ui.ctx.memory_mut(|m| m.surrender_focus(editor));
        ui.idle();
        ui.app.busy = false;
        ui.ctx
            .memory_mut(|m| m.request_focus(egui::Id::new("other_control")));
        ui.frame(vec![]);
        assert!(!ui.ctx.memory(|m| m.has_focus(editor)));
        assert_eq!(ui.app.edit_value, "78");
        assert_eq!(ui.value(1, 1), 0.);
        ui.click(1, 1);
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.value(1, 1), 78.);
    }

    #[test]
    fn unchanged_toolbar_value_leaves_the_snapshot_and_redo_intact() {
        let mut ui = Ui::open("A=zeros(5);");
        let original = ui.app.variables["A"].clone();
        ui.click(1, 1);
        ui.text("7");
        ui.key(Key::Enter);
        ui.settle();
        ui.frame(vec![press(Key::Z, Modifiers::CTRL)]);
        ui.settle();
        assert!(ui.app.variables["A"].same_snapshot(&original));
        ui.click_at(ui.app.numeric_editor.field_rect.unwrap().center());
        ui.key(Key::Enter);
        assert!(!ui.app.busy);
        ui.idle();
        assert!(ui.grid_focused());
        let apply = ui.toolbar_button("Apply cell");
        ui.click_at(apply);
        assert!(!ui.app.busy);
        assert!(ui.app.variables["A"].same_snapshot(&original));
        assert_eq!(ui.app.numeric_editor.history["A"].redo.len(), 1);
    }

    #[test]
    fn enter_in_the_value_field_applies_the_cell() {
        let mut ui = Ui::open("A=zeros(5);");
        ui.click(1, 1);
        let field = ui.app.numeric_editor.field_rect.unwrap().center();
        ui.click_at(field);
        ui.app.edit_value = "77".into();
        ui.key(Key::Enter);
        ui.settle();
        assert_eq!(ui.nonzero(), [(1, 1, 77.)]);
        assert!(ui.grid_focused());
    }

    #[test]
    fn undo_key_works_right_after_a_context_menu_action() {
        let mut ui = Ui::open("A=[1 2;3 4];");
        let original = ui.app.variables["A"].clone();
        let pos = ui.app.numeric_editor.cells[&(1, 0)].center();
        ui.button(pos, PointerButton::Secondary, true);
        ui.button(pos, PointerButton::Secondary, false);
        ui.idle();
        let item = ui
            .draw(vec![])
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "Insert row above" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("open context menu");
        ui.click_at(item);
        ui.settle();
        assert_eq!(ui.app.variables["A"].rows(), 3);
        assert!(ui.grid_focused());
        ui.frame(vec![press(Key::Z, Modifiers::CTRL)]);
        ui.settle();
        assert!(ui.app.variables["A"].same_snapshot(&original));
    }
}
