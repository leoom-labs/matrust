use crate::theme::ThemedScrollArea;
use eframe::egui::{
    self, FontId,
    text::{CCursor, CCursorRange, CharIndex},
    text_edit::TextEditState,
};
use matrust::{
    document::Document,
    editor::{self, Style},
};
use std::{ops::Range, sync::Arc};

pub fn id(document: u64) -> egui::Id {
    egui::Id::new(("script_buffer", document))
}
pub fn gutter_id(document: u64, line: usize) -> egui::Id {
    egui::Id::new(("script_gutter", document, line))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GutterMarker {
    pub line: usize,
    pub condition: String,
    pub enabled: bool,
    pub valid: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GutterAction {
    Toggle(usize),
    EditCondition(usize),
    SetEnabled(usize, bool),
    Clear(usize),
    ClearAll,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineEdit {
    Insert {
        line: usize,
        at_line_start: bool,
        added_lines: usize,
    },
    Delete {
        start_line: usize,
        at_line_start: bool,
        removed_lines: usize,
        ends_with_newline: bool,
    },
}
pub struct DebugGutter<'a> {
    pub markers: &'a [GutterMarker],
    pub current_line: Option<usize>,
    pub caller_line: Option<usize>,
    pub dirty_or_unsaved: bool,
    pub hover_paused: bool,
    pub hovered_ident: Option<(String, egui::Pos2)>,
    pub action: Option<GutterAction>,
    pub line_edits: Vec<LineEdit>,
}

/// Extract a MATLAB identifier or scalar struct field chain (`a.b.c`) at
/// `char_idx` in `text`. Rejects comments, strings, keywords, numbers, and
/// indexed chains such as `a(1).b`.
pub fn identifier_at_char(text: &str, char_idx: usize) -> Option<String> {
    let byte_idx = editor::char_byte(text, char_idx);
    if byte_idx >= text.len() {
        return None;
    }
    let ch = text[byte_idx..].chars().next()?;
    if !(ch.is_ascii_alphanumeric() || ch == '_') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut line_start = byte_idx;
    while line_start > 0 && !matches!(bytes[line_start - 1], b'\n' | b'\r') {
        line_start -= 1;
    }
    let mut line_end = byte_idx;
    while line_end < bytes.len() && !matches!(bytes[line_end], b'\n' | b'\r') {
        line_end += 1;
    }
    let rel_byte = byte_idx - line_start;
    for (range, style) in editor::highlights(&text[line_start..line_end]) {
        if range.contains(&rel_byte) {
            if matches!(
                style,
                Style::Comment | Style::String | Style::Keyword | Style::Number
            ) {
                return None;
            }
            break;
        }
    }
    let mut ident_start = byte_idx;
    while ident_start > line_start
        && (bytes[ident_start - 1].is_ascii_alphanumeric() || bytes[ident_start - 1] == b'_')
    {
        ident_start -= 1;
    }
    let mut ident_end = byte_idx + 1;
    while ident_end < line_end
        && (bytes[ident_end].is_ascii_alphanumeric() || bytes[ident_end] == b'_')
    {
        ident_end += 1;
    }
    if !bytes[ident_start].is_ascii_alphabetic() {
        return None;
    }
    let mut chain_start = ident_start;
    let mut parts = 1usize;
    while let Some(without_dot) = text[line_start..chain_start].strip_suffix('.') {
        if parts >= 16 || without_dot.is_empty() {
            return None;
        }
        let wbytes = without_dot.as_bytes();
        let last = wbytes[wbytes.len() - 1];
        if !(last.is_ascii_alphanumeric() || last == b'_') {
            return None;
        }
        let mut seg_start = wbytes.len();
        while seg_start > 0
            && (wbytes[seg_start - 1].is_ascii_alphanumeric() || wbytes[seg_start - 1] == b'_')
        {
            seg_start -= 1;
        }
        if !wbytes[seg_start].is_ascii_alphabetic() {
            return None;
        }
        chain_start = line_start + seg_start;
        parts += 1;
    }
    if ident_end - chain_start > 256 {
        return None;
    }
    Some(text[chain_start..ident_end].to_owned())
}

/// Hit-test `pointer_pos` against the TextEdit galley at `galley_pos` and
/// return the hovered identifier or struct field chain (`a.b.c`), if any.
pub fn hovered_identifier(
    text: &str,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    pointer_pos: egui::Pos2,
) -> Option<String> {
    let rel = pointer_pos - galley_pos;
    if rel.x < 0.0 || rel.y < 0.0 {
        return None;
    }
    let row = galley
        .rows
        .iter()
        .find(|r| rel.y >= r.pos.y && rel.y < r.pos.y + r.size.y)?;
    if rel.x < row.pos.x || rel.x > row.pos.x + row.size.x {
        return None;
    }
    let ccursor = galley.cursor_from_pos(rel);
    let mut char_idx = ccursor.index.0;
    let caret = galley.pos_from_cursor(ccursor);
    if char_idx > 0 && rel.x < caret.left() {
        char_idx -= 1;
    }
    identifier_at_char(text, char_idx)
}
fn count_line_breaks(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut count = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                count += 1;
                i += 1;
            }
            b'\r' => {
                count += 1;
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
            }
            _ => i += 1,
        }
    }
    count
}
fn diff_line_edit(before: &str, after: &str) -> Option<LineEdit> {
    if before == after {
        return None;
    }
    let mut prefix = 0;
    for (a, b) in before.chars().zip(after.chars()) {
        if a != b {
            break;
        }
        prefix += a.len_utf8();
    }
    let mut suffix = 0;
    let b_rem = &before[prefix..];
    let a_rem = &after[prefix..];
    for (a, b) in b_rem.chars().rev().zip(a_rem.chars().rev()) {
        if a != b {
            break;
        }
        suffix += a.len_utf8();
    }
    let removed_slice = &before[prefix..before.len() - suffix];
    let added_slice = &after[prefix..after.len() - suffix];
    let removed_lines = count_line_breaks(removed_slice);
    let added_lines = count_line_breaks(added_slice);
    if removed_lines == 0 && added_lines == 0 {
        return None;
    }
    let line = 1 + count_line_breaks(&before[..prefix]);
    let at_line_start = prefix == 0 || before[..prefix].ends_with(['\n', '\r']);
    if added_lines >= removed_lines {
        Some(LineEdit::Insert {
            line,
            at_line_start,
            added_lines: added_lines - removed_lines,
        })
    } else {
        Some(LineEdit::Delete {
            start_line: line,
            at_line_start,
            removed_lines: removed_lines - added_lines,
            ends_with_newline: removed_slice.ends_with(['\n', '\r']),
        })
    }
}
fn cursor(range: Range<usize>) -> CCursorRange {
    CCursorRange::two(CCursor::new(range.start), CCursor::new(range.end))
}
#[derive(Default)]
pub struct Editor {
    cache: Option<Arc<egui::Galley>>,
    scale: f32,
    dark: bool,
    pub jump: Option<(u64, Range<usize>)>,
    pub scroll_to_line: Option<(u64, usize)>,
    pending_line_edits: Vec<LineEdit>,
    search_open: bool,
    replace_open: bool,
    focus_search: bool,
    query: String,
    replacement: String,
    search_direction: Option<bool>,
    message: String,
    context: Option<egui::Context>,
    #[cfg(test)]
    search_observation: Option<(egui::Id, egui::Rect, bool, egui::ViewportId, u64)>,
    #[cfg(test)]
    pub(super) last_galley_pos: Option<egui::Pos2>,
    #[cfg(test)]
    pub(super) last_galley: Option<Arc<egui::Galley>>,
}
impl Editor {
    #[cfg(test)]
    pub fn input_diagnostic(&self) -> String {
        format!(
            "search_open={} focus_search={} query={:?} field={:?}",
            self.search_open, self.focus_search, self.query, self.search_observation
        )
    }
    pub fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            self.open(false);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::H)) {
            self.open(true);
        }
        if self.search_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.search_open = false;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F3)) {
            self.search_direction = Some(true);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F3)) {
            self.search_direction = Some(false);
        }
    }
    pub fn open(&mut self, replace: bool) {
        self.search_open = true;
        self.replace_open = replace;
        self.focus_search = true;
    }
    pub fn forget(&mut self, document: u64) {
        if let Some(ctx) = &self.context {
            ctx.data_mut(|data| data.remove::<TextEditState>(id(document)));
        }
        if self.jump.as_ref().is_some_and(|(doc, _)| *doc == document) {
            self.jump = None;
        }
        if self
            .scroll_to_line
            .as_ref()
            .is_some_and(|(doc, _)| *doc == document)
        {
            self.scroll_to_line = None;
        }
    }
    pub(super) fn selection(&self, ctx: &egui::Context, doc: &Document) -> Range<usize> {
        self.jump
            .as_ref()
            .filter(|(d, _)| *d == doc.id)
            .map(|(_, r)| r.clone())
            .unwrap_or_else(|| {
                TextEditState::load(ctx, id(doc.id))
                    .and_then(|s| s.cursor.char_range())
                    .map(|r| {
                        let r = r.as_sorted_char_range();
                        r.start.0..r.end.0
                    })
                    .unwrap_or(0..0)
            })
    }
    fn find(&mut self, ctx: &egui::Context, doc: &Document, backwards: bool) {
        let selected = self.selection(ctx, doc);
        let from = editor::char_byte(
            &doc.text,
            if backwards {
                selected.start
            } else {
                selected.end
            },
        );
        if let Some(range) = editor::find(&doc.text, &self.query, from, backwards) {
            self.jump = Some((doc.id, editor::byte_chars(&doc.text, range)));
            self.message.clear();
        } else {
            self.message = if self.query.is_empty() {
                "Enter text to find"
            } else {
                "No matches"
            }
            .into();
        }
    }
    // Record replacement as a separate undo step, preserving the editor's
    // existing history. The normal text widget handles subsequent Ctrl+Z/Y.
    fn replace_text(
        &mut self,
        ctx: &egui::Context,
        doc: &mut Document,
        text: String,
        range: Range<usize>,
    ) {
        let mut state = TextEditState::load(ctx, id(doc.id)).unwrap_or_default();
        let before = cursor(self.selection(ctx, doc));
        let mut undo = state.undoer();
        undo.add_undo(&(before, doc.text.clone()));
        if let Some(edit) = diff_line_edit(&doc.text, &text) {
            self.pending_line_edits.push(edit);
        }
        doc.text = text;
        doc.changed();
        let after = cursor(range.clone());
        state.set_undoer(undo);
        state.cursor.set_char_range(Some(after));
        state.store(ctx, id(doc.id));
        self.jump = Some((doc.id, range));
    }
    fn replace(&mut self, ctx: &egui::Context, doc: &mut Document, all: bool) -> bool {
        if all {
            match editor::replace_all(&doc.text, &self.query, &self.replacement) {
                Ok((text, count)) if count > 0 => {
                    self.replace_text(ctx, doc, text, 0..0);
                    self.message = format!("Replaced {count} matches");
                    return true;
                }
                Ok(_) => self.message = "No matches".into(),
                Err(error) => self.message = error,
            }
        } else {
            let range = self.selection(ctx, doc);
            let bytes =
                editor::char_byte(&doc.text, range.start)..editor::char_byte(&doc.text, range.end);
            if !self.query.is_empty() && doc.text[bytes.clone()] == self.query {
                if doc.text.len() - bytes.len() + self.replacement.len() > editor::MAX_BYTES {
                    self.message = "Replacement exceeds 1 MB".into();
                    return false;
                }
                let mut text = doc.text.clone();
                text.replace_range(bytes, &self.replacement);
                let end = range.start + self.replacement.chars().count();
                self.replace_text(ctx, doc, text, end..end);
                self.find(ctx, doc, false);
                return true;
            }
            self.find(ctx, doc, false);
        }
        false
    }
    /// Returns the current character selection and whether content changed.
    #[cfg(test)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        error_line: Option<usize>,
    ) -> (Option<Range<usize>>, bool) {
        self.show_with_debug(ui, doc, error_line, None)
    }
    /// Returns the current character selection and whether content changed,
    /// rendering optional debugger gutter markers and capturing gutter actions/line edits.
    pub fn show_with_debug(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        error_line: Option<usize>,
        mut debug: Option<&mut DebugGutter<'_>>,
    ) -> (Option<Range<usize>>, bool) {
        self.context = Some(ui.ctx().clone());
        let ctx = ui.ctx().clone();
        let editor_id = id(doc.id);
        if TextEditState::load(&ctx, editor_id).is_none() {
            let mut state = TextEditState::default();
            state.set_undoer(egui::util::undoer::Undoer::with_settings(
                egui::util::undoer::Settings {
                    max_undos: 16,
                    ..Default::default()
                },
            ));
            state.store(&ctx, editor_id);
        }
        let mut changed = false;
        if self.search_open {
            ui.horizontal_wrapped(|ui| {
                ui.label("Find");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id_salt("editor_search")
                        .desired_width(140.)
                        .char_limit(4096)
                        .hint_text("Match case, literal"),
                );
                if field.changed() {
                    self.message.clear();
                }
                if self.focus_search {
                    field.request_focus();
                    self.focus_search = false;
                }
                #[cfg(test)]
                {
                    self.search_observation = Some((
                        field.id,
                        field.interact_rect,
                        field.has_focus(),
                        ctx.viewport_id(),
                        ctx.cumulative_frame_nr(),
                    ));
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .small_button("Previous")
                    .on_hover_text("Shift+F3")
                    .clicked()
                {
                    self.search_direction = Some(true);
                }
                if ui.small_button("Next").on_hover_text("F3").clicked() || enter {
                    self.search_direction = Some(false);
                }
                ui.checkbox(&mut self.replace_open, "Replace");
                if ui
                    .small_button("×")
                    .on_hover_text("Close search (Escape)")
                    .clicked()
                {
                    self.search_open = false;
                }
            });
            if self.replace_open {
                ui.horizontal_wrapped(|ui| {
                    ui.label("With");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.replacement)
                            .desired_width(140.)
                            .char_limit(65_536),
                    );
                    if ui.button("Replace next").clicked() {
                        changed |= self.replace(&ctx, doc, false);
                    }
                    if ui.button("Replace all").clicked() {
                        changed |= self.replace(&ctx, doc, true);
                    }
                });
            }
            if !self.message.is_empty() {
                ui.label(&self.message);
            }
        }
        if let Some(backwards) = self.search_direction.take() {
            self.find(&ctx, doc, backwards);
        }
        let jump = self
            .jump
            .take()
            .filter(|(d, _)| *d == doc.id)
            .map(|(_, r)| r);
        if let Some(range) = &jump {
            let mut state = TextEditState::load(&ctx, editor_id).unwrap_or_default();
            state.cursor.set_char_range(Some(cursor(range.clone())));
            state.store(&ctx, editor_id);
            ctx.memory_mut(|m| m.request_focus(editor_id));
        }
        let scroll_to_line = self
            .scroll_to_line
            .take()
            .filter(|(d, _)| *d == doc.id)
            .map(|(_, line)| line);
        if let Some(d) = debug.as_deref_mut() {
            d.line_edits.append(&mut self.pending_line_edits);
        } else {
            self.pending_line_edits.clear();
        }
        let mut selection = None;
        let font = FontId::monospace(super::tokens::EDITOR);
        let scale = ctx.pixels_per_point();
        // Only the active document holds a layout cache. Unchanged frames share
        // the galley without retokenizing or reconstructing the layout job.
        let cache = &mut self.cache;
        let old_scale = &mut self.scale;
        let dark = ui.visuals().dark_mode;
        let palette = super::tokens::palette_for(dark);
        let old_dark = &mut self.dark;
        #[cfg(test)]
        let mut last_galley_snap: Option<(egui::Pos2, Arc<egui::Galley>)> = None;
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _width: f32| {
            let text = buf.as_str();
            if let Some(galley) = cache
                && (galley.job.text == text || editor::layout_matches(&galley.job.text, text))
                && *old_scale == scale
                && *old_dark == dark
            {
                return galley.clone();
            }
            let display = editor::layout_text(text);
            let mut job = egui::text::LayoutJob::default();
            for (range, style) in editor::highlights(text) {
                let syntax = &palette.syntax;
                let color = match style {
                    Style::Plain => syntax.plain,
                    Style::Comment => syntax.comment,
                    Style::String => syntax.string,
                    Style::Number => syntax.number,
                    Style::Keyword => syntax.keyword,
                    Style::Function => syntax.function,
                    Style::Operator => syntax.operator,
                };
                job.append(
                    &display[range],
                    0.,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color,
                        ..Default::default()
                    },
                );
            }
            if text.is_empty() {
                job.append(
                    "",
                    0.,
                    egui::TextFormat {
                        font_id: font.clone(),
                        ..Default::default()
                    },
                );
            }
            job.wrap.max_width = f32::INFINITY;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            *old_scale = scale;
            *old_dark = dark;
            *cache = Some(galley.clone());
            galley
        };
        egui::ScrollArea::both()
            .id_salt(("script_scroll", doc.id))
            .auto_shrink([false, false])
            .show_themed(ui, |ui| {
                ui.spacing_mut().item_spacing.x = super::tokens::S;
                ui.horizontal_top(|ui| {
                    let gutter = ui.allocate_space(egui::vec2(50., 0.)).1;
                    let mut line_edits = Vec::new();
                    let mut buffer = BoundedBuffer(&mut doc.text, false, &mut line_edits);
                    let output = egui::TextEdit::multiline(&mut buffer)
                        .id(editor_id)
                        .code_editor()
                        // Flat editor: the pane is the surface; no outline.
                        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(4, 2)))
                        .desired_width(f32::INFINITY)
                        .desired_rows(28)
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui);
                    // TextEdit can flag cursor-only IME mutations as changed.
                    // Track actual bounded-buffer writes without copying text.
                    changed |= buffer.1;
                    #[cfg(test)]
                    let test_galley_snap = (output.galley_pos, output.galley.clone());
                    if let Some(d) = debug.as_deref_mut() {
                        d.line_edits.extend(line_edits);
                        if d.hover_paused
                            && output.response.hovered()
                            && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
                            && let Some(ident) = hovered_identifier(
                                &doc.text,
                                &output.galley,
                                output.galley_pos,
                                pos,
                            )
                        {
                            d.hovered_ident = Some((ident, pos));
                        }
                    }
                    let clip = ui.clip_rect();
                    let first = output.galley.rows.partition_point(|row| {
                        output.galley_pos.y + row.pos.y + row.size.y < clip.top()
                    });
                    for (i, row) in output.galley.rows.iter().enumerate().skip(first) {
                        let y = output.galley_pos.y + row.pos.y;
                        if y > clip.bottom() {
                            break;
                        }
                        let line = i + 1;
                        let row_h = row.size.y.max(14.);
                        let color = if error_line == Some(line) {
                            palette.error
                        } else {
                            palette.text_muted
                        };
                        ui.painter().text(
                            egui::pos2(gutter.right() - 4., y),
                            egui::Align2::RIGHT_TOP,
                            line.to_string(),
                            FontId::monospace(super::tokens::CODE),
                            color,
                        );
                        let has_debug_marker = debug.as_deref().is_some_and(|d| {
                            d.current_line == Some(line)
                                || d.caller_line == Some(line)
                                || d.markers.iter().any(|m| m.line == line)
                        });
                        if error_line == Some(line) && !has_debug_marker {
                            ui.painter().circle_filled(
                                egui::pos2(gutter.left() + 4., y + 7.),
                                3.,
                                color,
                            );
                        }
                        if let Some(d) = debug.as_deref_mut() {
                            let row_rect = egui::Rect::from_min_max(
                                egui::pos2(gutter.left(), y),
                                egui::pos2(gutter.right(), y + row_h),
                            );
                            let resp = ui.interact(
                                row_rect,
                                gutter_id(doc.id, line),
                                egui::Sense::click(),
                            );
                            let marker = d.markers.iter().find(|m| m.line == line);
                            let resp = if let Some(m) = marker
                                && !m.condition.is_empty()
                            {
                                resp.on_hover_text(format!("Condition: {}", m.condition))
                            } else {
                                resp
                            };
                            if let Some(m) = marker {
                                let center = egui::pos2(gutter.left() + 10., y + row_h * 0.5);
                                let dot_color = if d.dirty_or_unsaved || !m.valid {
                                    palette.text_disabled
                                } else {
                                    palette.breakpoint
                                };
                                if m.enabled {
                                    ui.painter().circle_filled(center, 4.5, dot_color);
                                } else {
                                    ui.painter().circle_stroke(
                                        center,
                                        4.5,
                                        egui::Stroke::new(1.5, dot_color),
                                    );
                                }
                            }
                            if d.current_line == Some(line) {
                                let cy = y + row_h * 0.5;
                                let pts = vec![
                                    egui::pos2(gutter.left() + 4., cy - 4.5),
                                    egui::pos2(gutter.left() + 15., cy),
                                    egui::pos2(gutter.left() + 4., cy + 4.5),
                                ];
                                ui.painter().add(egui::Shape::convex_polygon(
                                    pts,
                                    palette.debug_current,
                                    egui::Stroke::NONE,
                                ));
                            } else if d.caller_line == Some(line) {
                                let cy = y + row_h * 0.5;
                                let pts = vec![
                                    egui::pos2(gutter.left() + 4., cy - 4.5),
                                    egui::pos2(gutter.left() + 15., cy),
                                    egui::pos2(gutter.left() + 4., cy + 4.5),
                                ];
                                ui.painter().add(egui::Shape::closed_line(
                                    pts,
                                    egui::Stroke::new(1.5, palette.debug_current),
                                ));
                            }
                            if resp.clicked() {
                                d.action = Some(GutterAction::Toggle(line));
                            }
                            let menu_marker = marker.cloned();
                            resp.context_menu(|ui| {
                                if let Some(m) = &menu_marker {
                                    if ui.button("Set/Modify Condition...").clicked() {
                                        d.action = Some(GutterAction::EditCondition(line));
                                        ui.close();
                                    }
                                    let toggle_label = if m.enabled { "Disable" } else { "Enable" };
                                    if ui.button(toggle_label).clicked() {
                                        d.action = Some(GutterAction::SetEnabled(line, !m.enabled));
                                        ui.close();
                                    }
                                    if ui.button("Clear").clicked() {
                                        d.action = Some(GutterAction::Clear(line));
                                        ui.close();
                                    }
                                } else if ui.button("Clear All Breakpoints in File").clicked() {
                                    d.action = Some(GutterAction::ClearAll);
                                    ui.close();
                                }
                            });
                        }
                    }
                    if let Some(range) = output.cursor_range {
                        let r = range.as_sorted_char_range();
                        selection = Some(r.start.0..r.end.0);
                    }
                    if let Some(range) = &jump {
                        let rect = output
                            .galley
                            .pos_from_cursor(CCursor::new(range.start))
                            .translate(output.galley_pos.to_vec2());
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    } else if let Some(target_line) = scroll_to_line {
                        let row_idx = target_line
                            .saturating_sub(1)
                            .min(output.galley.rows.len().saturating_sub(1));
                        if let Some(row) = output.galley.rows.get(row_idx) {
                            let rect = egui::Rect::from_min_size(
                                output.galley_pos + row.pos.to_vec2(),
                                egui::vec2(1., row.size.y.max(1.)),
                            );
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                    }
                    #[cfg(test)]
                    {
                        last_galley_snap = Some(test_galley_snap);
                    }
                });
            });
        #[cfg(test)]
        if let Some((pos, galley)) = last_galley_snap {
            self.last_galley_pos = Some(pos);
            self.last_galley = Some(galley);
        }
        if changed {
            doc.changed();
        }
        (selection, changed)
    }
}

/// TextEdit limits characters by default; scripts are bounded in UTF-8 bytes.
struct BoundedBuffer<'a>(&'a mut String, bool, &'a mut Vec<LineEdit>);
impl egui::TextBuffer for BoundedBuffer<'_> {
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<BoundedBuffer<'static>>()
    }
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        self.0
    }
    fn insert_text(&mut self, text: &str, char_index: CharIndex) -> usize {
        let mut end = text
            .len()
            .min(editor::MAX_BYTES.saturating_sub(self.0.len()));
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let slice = &text[..end];
        let added_lines = count_line_breaks(slice);
        if added_lines > 0 {
            let byte = editor::char_byte(self.0, char_index.0);
            let line = 1 + count_line_breaks(&self.0[..byte]);
            let at_line_start = byte == 0 || self.0[..byte].ends_with(['\n', '\r']);
            self.2.push(LineEdit::Insert {
                line,
                at_line_start,
                added_lines,
            });
        }
        let inserted = egui::TextBuffer::insert_text(self.0, slice, char_index);
        self.1 |= inserted != 0;
        inserted
    }
    fn delete_char_range(&mut self, range: Range<CharIndex>) {
        let before = self.0.len();
        let start_byte = editor::char_byte(self.0, range.start.0);
        let end_byte = editor::char_byte(self.0, range.end.0);
        if start_byte < end_byte {
            let deleted = &self.0[start_byte..end_byte];
            let removed_lines = count_line_breaks(deleted);
            if removed_lines > 0 {
                let start_line = 1 + count_line_breaks(&self.0[..start_byte]);
                let at_line_start = start_byte == 0 || self.0[..start_byte].ends_with(['\n', '\r']);
                let ends_with_newline = deleted.ends_with(['\n', '\r']);
                self.2.push(LineEdit::Delete {
                    start_line,
                    at_line_start,
                    removed_lines,
                    ends_with_newline,
                });
            }
        }
        egui::TextBuffer::delete_char_range(self.0, range);
        self.1 |= self.0.len() != before;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(
        editor: &mut Editor,
        ctx: &egui::Context,
        doc: &mut Document,
        events: Vec<egui::Event>,
    ) {
        let _ = crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 400.),
                )),
                events,
                ..Default::default()
            },
            |root| {
                let ctx = &root.ctx().clone();
                editor.shortcuts(ctx);
                egui::CentralPanel::default().show(root, |ui| {
                    editor.show(ui, doc, Some(2));
                });
            },
        );
    }
    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }
    #[test]
    fn search_replace_and_undo_use_the_actual_text_widget() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        let mut doc = Document::new();
        doc.text = "% α\na=1; a=2;".into();
        frame(&mut editor, &ctx, &mut doc, vec![]);
        let original = doc.text.clone();
        let cached = editor.cache.as_ref().unwrap().clone();
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert!(
            Arc::ptr_eq(&cached, editor.cache.as_ref().unwrap()),
            "Unchanged frame must share cached layout"
        );
        frame(
            &mut editor,
            &ctx,
            &mut doc,
            vec![key(egui::Key::H, egui::Modifiers::CTRL)],
        );
        assert!(editor.search_open && editor.replace_open);
        editor.query = "a=".into();
        editor.replacement = "value=".into();
        editor.find(&ctx, &doc, false);
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert_eq!(editor.selection(&ctx, &doc), 4..6);
        assert!(editor.replace(&ctx, &mut doc, false));
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert_eq!(doc.text, "% α\nvalue=1; a=2;");
        assert!(doc.dirty);
        frame(
            &mut editor,
            &ctx,
            &mut doc,
            vec![key(egui::Key::Z, egui::Modifiers::COMMAND)],
        );
        assert_eq!(doc.text, original, "One Ctrl+Z must undo a replacement");
        frame(
            &mut editor,
            &ctx,
            &mut doc,
            vec![key(egui::Key::Y, egui::Modifiers::COMMAND)],
        );
        assert_eq!(doc.text, "% α\nvalue=1; a=2;");
        assert!(editor.replace(&ctx, &mut doc, true));
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert_eq!(doc.text, "% α\nvalue=1; value=2;");
        frame(
            &mut editor,
            &ctx,
            &mut doc,
            vec![key(egui::Key::Z, egui::Modifiers::COMMAND)],
        );
        assert_eq!(doc.text, "% α\nvalue=1; a=2;");
    }
    #[test]
    fn text_buffer_enforces_byte_limit_without_splitting_utf8() {
        use egui::TextBuffer;
        let mut text = "x".repeat(editor::MAX_BYTES - 1);
        let mut edits = Vec::new();
        let mut buffer = BoundedBuffer(&mut text, false, &mut edits);
        assert_eq!(buffer.insert_text("α", CharIndex(0)), 0);
        assert_eq!(buffer.insert_text("aα", CharIndex(0)), 1);
        assert_eq!(buffer.as_str().len(), editor::MAX_BYTES);
        buffer.delete_char_range(CharIndex(0)..CharIndex(2));
        assert_eq!(buffer.insert_text("β", CharIndex(0)), 1);
        assert!(buffer.as_str().starts_with('β'));
    }
    #[test]
    fn shaped_accents_preserve_original_text_and_match_composed_glyphs() {
        let ctx = egui::Context::default();
        let _ = crate::headless::run(&ctx, Default::default(), |_| {});
        let size = crate::tokens::TITLE;
        for font in [FontId::proportional(size), FontId::monospace(size)] {
            let original = "Cafe\u{301} a\u{301} e\u{302}";
            let composed = "Caf\u{e9} \u{e1} \u{ea}";
            let (a, b) = ctx.fonts_mut(|f| {
                (
                    f.layout_no_wrap(original.into(), font.clone(), egui::Color32::BLACK),
                    f.layout_no_wrap(composed.into(), font.clone(), egui::Color32::BLACK),
                )
            });
            assert_eq!(a.text(), original);
            assert_eq!(a.rows[0].glyphs.len(), original.chars().count());
            assert_eq!(a.size(), b.size());
            assert_eq!(a.rows[0].visuals.mesh, b.rows[0].visuals.mesh);
            let end = a.pos_from_cursor(CCursor::new(original.chars().count()));
            assert_eq!(end.left(), a.size().x);
        }
    }
    #[test]
    fn shaped_editor_selection_replace_and_undo_preserve_utf8() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        let mut doc = Document::new();
        let original = "% Cafe\u{301} a\u{301}\nx=1;";
        doc.text = original.into();
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert_eq!(doc.text, original);
        editor.query = "a\u{301}".into();
        editor.replacement = "\u{3a9}".into();
        editor.find(&ctx, &doc, false);
        frame(&mut editor, &ctx, &mut doc, vec![]);
        let selected = editor.selection(&ctx, &doc);
        assert_eq!(
            doc.text
                .chars()
                .skip(selected.start)
                .take(selected.len())
                .collect::<String>(),
            editor.query
        );
        assert!(editor.replace(&ctx, &mut doc, false));
        frame(&mut editor, &ctx, &mut doc, vec![]);
        assert_eq!(doc.text, "% Cafe\u{301} \u{3a9}\nx=1;");
        frame(
            &mut editor,
            &ctx,
            &mut doc,
            vec![key(egui::Key::Z, egui::Modifiers::COMMAND)],
        );
        assert_eq!(doc.text, original);
    }
}

#[cfg(test)]
mod theme_cache_tests {
    use super::*;
    #[test]
    fn switching_theme_rebuilds_syntax_colors_without_editing_or_copying_text() {
        let ctx = egui::Context::default();
        let mut editor = Editor::default();
        let mut doc = Document::new();
        doc.text = "% comment\nA = sin(1); s = 'text';".into();
        let original = doc.text.clone();
        for dark in [false, true, false] {
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            crate::headless::run(&ctx, egui::RawInput::default(), |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    editor.show(ui, &mut doc, None);
                });
            });
            assert_eq!(editor.dark, dark);
            assert_eq!(doc.text, original);
            assert!(!doc.dirty);
            let galley = editor.cache.clone().unwrap();
            let plain = galley
                .job
                .sections
                .iter()
                .find(|s| &original[s.byte_range.start.0..s.byte_range.end.0] == "A")
                .map(|s| s.format.color);
            // Plain identifiers may be grouped with punctuation; the entire
            // syntax job must still use the selected palette's plain color.
            assert!(
                galley
                    .job
                    .sections
                    .iter()
                    .any(|s| s.format.color == crate::tokens::palette_for(dark).syntax.plain),
                "{plain:?}"
            );
            crate::headless::run(&ctx, egui::RawInput::default(), |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    editor.show(ui, &mut doc, None);
                });
            });
            assert!(
                Arc::ptr_eq(&galley, editor.cache.as_ref().unwrap()),
                "Unchanged same-theme frames must reuse the galley"
            );
        }
    }
}

#[cfg(test)]
mod logical_line_tests {
    use super::*;

    fn frame(
        editor: &mut Editor,
        ctx: &egui::Context,
        doc: &mut Document,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960., 650.),
                )),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    editor.show(ui, doc, Some(2));
                });
            },
        )
    }

    #[test]
    fn cr_editor_rows_cursor_copy_edit_undo_keep_original_buffer() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            let mut editor = Editor::default();
            let mut doc = Document::new();
            let raw = "% \u{3bb}\rA=1;\r\nB=2;\nC=3;";
            doc.text = raw.into();
            frame(&mut editor, &ctx, &mut doc, vec![]);
            let galley = editor.cache.as_ref().unwrap().clone();
            assert_eq!(galley.rows.len(), 4);
            assert_eq!(doc.text, raw);
            let start = raw.chars().position(|c| c == 'A').unwrap();
            let cursor = galley.pos_from_cursor(CCursor::new(start));
            assert!(cursor.top() > galley.pos_from_cursor(CCursor::new(0)).top());
            frame(&mut editor, &ctx, &mut doc, vec![]);
            assert!(Arc::ptr_eq(&galley, editor.cache.as_ref().unwrap()));
            editor.jump = Some((doc.id, 0..raw.chars().count()));
            frame(&mut editor, &ctx, &mut doc, vec![]);
            let copied = frame(&mut editor, &ctx, &mut doc, vec![egui::Event::Copy]);
            assert!(
                copied
                    .platform_output
                    .commands
                    .iter()
                    .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text==raw))
            );
            editor.jump = Some((doc.id, start..start + 1));
            frame(&mut editor, &ctx, &mut doc, vec![]);
            frame(
                &mut editor,
                &ctx,
                &mut doc,
                vec![egui::Event::Text("Z".into())],
            );
            assert_eq!(doc.text, raw.replacen('A', "Z", 1));
            frame(
                &mut editor,
                &ctx,
                &mut doc,
                vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: Some(egui::Key::Z),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
            );
            assert_eq!(doc.text, raw);
        }
    }

    #[test]
    fn identifier_at_char_extracts_chains_and_rejects_indexing_and_literals() {
        let code = "val = s.a.b + arr(1).field + 123; % val comment\nstr = 'val';\nif val\nend\n";
        let at = |needle: &str, offset: usize| {
            let byte = code.find(needle).unwrap() + offset;
            let ch = code[..byte].chars().count();
            identifier_at_char(code, ch)
        };
        assert_eq!(at("val =", 0).as_deref(), Some("val"));
        assert_eq!(at("s.a.b", 0).as_deref(), Some("s"));
        assert_eq!(at("s.a.b", 2).as_deref(), Some("s.a"));
        assert_eq!(at("s.a.b", 4).as_deref(), Some("s.a.b"));
        // Indexed chain must not return `field` as a standalone variable.
        assert_eq!(at("arr(1).field", 7), None);
        // Numbers, comments, strings, keywords return None.
        assert_eq!(at("123", 1), None);
        assert_eq!(at("% val", 2), None);
        assert_eq!(at("'val'", 1), None);
        assert_eq!(at("if val", 0), None);
        assert_eq!(at("if val", 3).as_deref(), Some("val"));
    }
}
