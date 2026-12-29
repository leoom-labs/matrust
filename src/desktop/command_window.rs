use super::*;
use crate::theme::ThemedScrollArea;
use unicode_segmentation::UnicodeSegmentation;

// epaint advances a tab by four spaces and U+2009/U+202F by half a
// space. Use half cells so checkpoints retain the exact fractional origin.
const HALF_CELLS_PER_BLOCK: usize = 2 * 512;

/// Append-only index. Clearing, changing an existing string or discarding
/// retained output must also invalidate the cache.
#[derive(Default)]
pub(super) struct ConsoleRows {
    key: Option<(usize, usize)>,
    first_rows: Vec<usize>,
    // Sparse (absolute row, half cells, entry-local byte) checkpoints. Indexing
    // every newline would cost 128 MiB for a 32 MiB entry of blank lines.
    anchors: Vec<(usize, usize, usize)>,
    rows: usize,
    columns: usize,
    #[cfg(test)]
    rebuilds: usize,
}

impl ConsoleRows {
    pub(super) fn has_length(&self, len: usize) -> bool {
        self.key.is_some_and(|(cached, _)| cached == len)
    }

    pub(super) fn invalidate(&mut self) {
        self.key = None;
    }

    pub(super) fn retain_output(&mut self, console: &mut Vec<String>) {
        let before = console.len();
        worker::keep_newest_output(console);
        // Inserting an omission notice can replace exactly one old entry.
        if console.len() != before || console.first().is_some_and(|s| s.starts_with("... ")) {
            self.invalidate();
        }
    }

    fn update(&mut self, console: &[String], skip: usize) {
        if self.key == Some((console.len(), skip)) {
            return;
        }
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        let from = match self.key {
            Some((len, old_skip)) if old_skip == skip && len <= console.len() => len,
            _ => {
                self.first_rows.clear();
                self.anchors.clear();
                self.rows = 0;
                self.columns = 0;
                skip
            }
        };
        for entry in &console[from..] {
            self.first_rows.push(self.rows);
            let mut byte = 0;
            let mut next_anchor = 0;
            for line in entry.split('\n') {
                let previous = self.anchors.len();
                let columns = self.index_line(line, byte);
                if self.anchors.len() != previous {
                    next_anchor = byte + line.len() + 1;
                } else if byte >= next_anchor || self.rows.is_multiple_of(64) {
                    self.anchors.push((self.rows, 0, byte));
                    next_anchor = byte + 4096;
                }
                self.rows += 1;
                self.columns = self.columns.max(columns);
                byte += line.len() + 1;
            }
        }
        self.key = Some((console.len(), skip));
    }

    /// Keep plain ASCII linear in bytes with no per-character layout work.
    /// Other lines use the monospace advance of each grapheme, so a base and
    /// its combining marks stay together even at a checkpoint boundary.
    fn index_line(&mut self, line: &str, byte: usize) -> usize {
        let ascii = line.is_ascii();
        if ascii && !line.as_bytes().contains(&b'\t') {
            if line.len() > HALF_CELLS_PER_BLOCK / 2 {
                self.anchors.extend(
                    (0..line.len())
                        .step_by(HALF_CELLS_PER_BLOCK / 2)
                        .map(|i| (self.rows, 2 * i, byte + i)),
                );
            }
            return line.len();
        }
        let mut width = 0;
        let mut checkpoint = 0;
        let mut advance = |at, units| {
            if width - checkpoint >= HALF_CELLS_PER_BLOCK {
                if checkpoint == 0 {
                    self.anchors.push((self.rows, 0, byte));
                }
                self.anchors.push((self.rows, width, byte + at));
                checkpoint = width;
            }
            width += units;
        };
        if ascii {
            for (at, ch) in line.bytes().enumerate() {
                advance(at, if ch == b'\t' { 8 } else { 2 });
            }
        } else {
            for (at, grapheme) in line.grapheme_indices(true) {
                let units = match grapheme {
                    "\t" => 8,
                    "\u{2009}" | "\u{202f}" => 1,
                    _ => 2,
                };
                advance(at, units);
            }
        }
        // A very long combining sequence may occupy a single cell. Mark
        // its row explicitly so it cannot bypass the per-label byte cap.
        if checkpoint == 0 && line.len() > 4096 {
            self.anchors.push((self.rows, 0, byte));
        }
        width.div_ceil(2)
    }

    /// Return a horizontal origin in half cells and the full blocks touching
    /// the viewport. Never truncate by scalar count inside a grapheme block.
    fn line<'a>(
        &self,
        entry: &'a str,
        row: usize,
        visible: std::ops::Range<usize>,
    ) -> (usize, &'a str) {
        let end = self
            .anchors
            .partition_point(|&(r, col, _)| (r, col) <= (row, 2 * visible.start));
        let (start, origin, byte) = self.anchors[end - 1];
        let text = &entry[byte..];
        if start != row {
            return (0, text.split('\n').nth(row - start).unwrap());
        }
        let mut limit = text.len();
        for &(r, col, next) in &self.anchors[end..] {
            if r != row {
                break;
            }
            if col >= 2 * visible.end {
                limit = next - byte;
                break;
            }
        }
        // Bound the pathological case of thousands of marks in a single
        // grapheme, as well as the search for the newline on a final block.
        let cap = visible.len().saturating_add(1024).saturating_mul(8);
        let prefix = &text[..text.floor_char_boundary(limit.min(cap))];
        (origin, prefix.split('\n').next().unwrap())
    }

    fn entry_at(&self, row: usize) -> usize {
        self.first_rows
            .partition_point(|&first| first <= row)
            .saturating_sub(1)
    }
}

pub(super) fn set_cursor(ctx: &egui::Context, at: usize) {
    let command_id = egui::Id::new("command_input");
    let mut state = egui::text_edit::TextEditState::load(ctx, command_id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(at),
        )));
    state.store(ctx, command_id);
}

fn apply_completion(command: &mut String, range: std::ops::Range<usize>, item: &str) -> usize {
    // completion_at returns byte offsets, but TextEdit counts characters.
    let caret = command[..range.start].chars().count() + item.chars().count();
    command.replace_range(range, item);
    caret
}

impl Workspace {
    pub(super) fn command_window(&mut self, ui: &mut egui::Ui) {
        let collapsed = self.navigation.drawer_collapsed && self.mode() != modes::Mode::Command;
        ui.scope_builder(
            egui::UiBuilder::new().id(egui::Id::new("command_window_contents")),
            |ui| {
                // Fill the requested panel so the visible border and resize
                // handle coincide, including when the output log is short.
                ui.set_min_height(ui.available_height());

                let mut focus_prompt = false;
                if !collapsed && panels::header(ui, "Command Window", None, |ui| {
                    let clear = panels::tool_link(ui, "Clear").clicked();
                    focus_prompt = self.command_history_menu(ui);
                    clear
                }) {
                    self.console.clear();
                    self.console_rows.invalidate();
                }
                if self.welcome_visible() {
                    self.welcome(ui);
                }
                let palette = tokens::palette(ui.ctx());
                // The body is sunken; it keeps the card's bottom corners.
                let body = ui.available_rect_before_wrap();
                ui.painter().rect_filled(
                    body,
                    egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: tokens::PANEL_RADIUS,
                        se: tokens::PANEL_RADIUS,
                    },
                    palette.surface,
                );
                let console_font = egui::FontId::monospace(tokens::CONSOLE);
                let line_height = tokens::CONSOLE * tokens::CONSOLE_LINE;
                let completion_height = if self.suggestions.is_empty() {
                    0.
                } else {
                    (body.height() - 120.).clamp(20., 74.)
                };
                let glyph = ui.painter().layout_no_wrap(
                    "0".into(),
                    console_font.clone(),
                    egui::Color32::WHITE,
                );
                let row_height = ui.painter().layout_job(console_line(
                    "0", true, "0", &console_font, line_height, palette,
                )).size().y;
                // One line is the 34 px field; a multi-line block grows it
                // upward by the rows the input painted last frame (up to 8),
                // within the room the card leaves above for the history.
                let text_height = ui
                    .data(|d| d.get_temp::<f32>(egui::Id::new("command_input").with("height")))
                    .unwrap_or(0.);
                let rows = (text_height / glyph.size().y).round().max(1.);
                let field_height = (tokens::INPUT_HEIGHT
                    + text_height / rows * (rows.min(8.) - 1.))
                    .min(body.height() - completion_height - 2. * tokens::M - tokens::S - 40.)
                    .max(tokens::INPUT_HEIGHT);
                // The input sits at the bottom of the card; the history
                // scrolls above it. Both get explicit rects, so the card's
                // content height never depends on its own size.
                let input_margin = if collapsed { 2. } else { tokens::M };
                let input_rect = egui::Rect::from_min_max(
                    egui::pos2(
                        body.left() + tokens::M,
                        body.bottom() - input_margin - completion_height - field_height,
                    ),
                    egui::pos2(
                        body.right() - tokens::M,
                        body.bottom() - input_margin - completion_height,
                    ),
                );
                let history_rect = egui::Rect::from_min_max(
                    egui::pos2(body.left(), body.top() + tokens::M),
                    egui::pos2(
                        body.right(),
                        (input_rect.top() - tokens::S).max(body.top() + tokens::M + 40.),
                    ),
                );
                // The engine wraps wide matrices to the characters that fit this pane:
                // 16 px output indent, the vertical scrollbar and 12 px right padding,
                // so wrapped rows never reach under the scrollbar or scroll sideways.
                self.worker.console_width = ((history_rect.width() - 40.0) / glyph.size().x.max(1.0))
                    .floor()
                    .clamp(20.0, 400.0) as usize;
                #[cfg(test)]
                let trace_command_scroll = ui.ctx().data(|data| {
                    data.get_temp::<bool>(egui::Id::new("flowing_command_scroll_diagnostic")).unwrap_or(false)
                });
                #[cfg(test)]
                if trace_command_scroll {
                    eprintln!("COMMAND_SCROLL before frame={} time={:.6} scrolling={} raw={:?} smooth={:?} since_scroll={:.6} pointer={:?} wanted={} focused={} viewport={:?} available={:?}",
                        ui.ctx().cumulative_frame_nr(), ui.input(|i| i.time), ui.input(|i| i.is_scrolling()),
                        ui.input(|i| i.raw.events.iter().filter_map(|event| {
                            if let egui::Event::MouseWheel { unit, delta, phase, .. } = event { Some((*unit, *delta, *phase)) } else { None }
                        }).collect::<Vec<_>>()), ui.input(|i| i.smooth_scroll_delta()), ui.input(|i| i.time_since_last_scroll()),
                        ui.input(|i| i.pointer.hover_pos()), self.navigation.command_focus_requested(ui.ctx().cumulative_frame_nr()),
                        ui.memory(|m| m.has_focus(egui::Id::new("command_input"))), ui.ctx().content_rect(), ui.available_rect_before_wrap());
                }
                // Lines keep the width they were printed at, like MATLAB: a pane
                // that narrows later scrolls sideways instead of re-wrapping rows.
                // Count text rows without copying the output or laying out hidden text.
                // An entry can contain many matrix rows, including trailing blank lines.
                let banner = chrome::banner();
                let skip = if self.welcome_visible() && self.console.starts_with(&banner) {
                    banner.len()
                } else {
                    0
                };
                self.console_rows.update(&self.console, skip);
                let (rows, columns) = (self.console_rows.rows, self.console_rows.columns);
                let command_id = egui::Id::new("command_input");
                let reveal_id = command_id.with("reveal_output");
                let _command_scroll = if collapsed { None } else { Some(ui.scope_builder(egui::UiBuilder::new().max_rect(history_rect), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .animated(false)
                    .max_height(history_rect.height())
                    .show_rows_themed(ui, row_height, rows, |ui, visible| {
                        // The command echo is added after layout. Reveal it once, then let
                        // stick_to_bottom follow output only while the user stays there.
                        if ui.data_mut(|d| d.remove_temp::<bool>(reveal_id)) == Some(true) {
                            ui.scroll_with_delta(egui::vec2(0., -(rows as f32) * row_height));
                        } else if ui.memory(|m| m.has_focus(command_id))
                            && !ui.input(|i| i.modifiers.any())
                        {
                            let pages = ui.input_mut(|i| {
                                i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageUp) as f32
                                    - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageDown) as f32
                            });
                            if pages != 0. {
                                let page = (ui.clip_rect().height() - row_height).max(row_height);
                                ui.scroll_with_delta(egui::vec2(0., pages * page));
                            }
                        }
                        // Keep the horizontal extent stable when wide rows scroll out of view.
                        let width = ui.fonts_mut(|f| f.glyph_width(&console_font, '0')).max(1.);
                        ui.set_min_width(tokens::L + columns as f32 * width);
                        // Output is indented under the prompt.
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: tokens::L as i8,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                let left = ui.max_rect().left();
                                let start = ((ui.clip_rect().left() - left) / width) as usize;
                                let end = ((ui.clip_rect().right() - left) / width) as usize + 32;
                                for row in visible {
                                    let index = self.console_rows.entry_at(row);
                                    let entry = &self.console[skip + index];
                                    let (half_cells, line) = self.console_rows.line(entry, row, start.saturating_sub(32)..end);
                                    let job = console_line(
                                        entry,
                                        row == self.console_rows.first_rows[index] && half_cells == 0,
                                        line,
                                        &console_font,
                                        line_height,
                                        palette,
                                    );
                                    let label = egui::Label::new(job).extend();
                                    if half_cells == 0 {
                                        ui.add(label);
                                    } else {
                                        // Keep glyph coordinates close to the viewport even at
                                        // offsets beyond the single-precision integer range.
                                        let mut rect = ui.available_rect_before_wrap();
                                        rect.min.x = left + half_cells as f32 * (width * 0.5);
                                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| ui.add(label));
                                    }
                                }
                            });
                    })}).inner) };
                ui.scope_builder(egui::UiBuilder::new().max_rect(input_rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                        // 34 px input: border colour by default, the 1.5 px
                        // accent frame only while the prompt has focus.
                        let prompt_focused = ui.memory(|m| m.has_focus(egui::Id::new("command_input")));
                        egui::Frame::new()
                            .stroke(if prompt_focused {
                                egui::Stroke::new(1.5, palette.accent)
                            } else {
                                egui::Stroke::new(1.5, palette.border)
                            })
                            .corner_radius(tokens::CONTROL_RADIUS)
                            .fill(palette.surface)
                            .inner_margin(egui::Margin::symmetric(tokens::M as i8, 0))
                            .show(ui, |ui| {
                        ui.set_min_height(field_height - 3.);
                        ui.horizontal_centered(|ui| {
                            // `>>` stays beside the first line of a multi-line block.
                            ui.allocate_ui_with_layout(
                                egui::vec2(0., ui.available_height()),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.add_space(
                                        ((tokens::INPUT_HEIGHT - 3. - glyph.size().y) / 2.).max(0.),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(if self.debug_ui.paused {
                                                "K>>"
                                            } else {
                                                ">>"
                                            })
                                            .color(palette.accent)
                                            .font(console_font.clone()),
                                        )
                                        .extend(),
                                    );
                                },
                            );
                            // Escape closes the names and keeps the prompt. egui takes the
                            // focus away on Escape before this code runs; give it back.
                            if !self.suggestions.is_empty()
                                && ui.memory(|m| {
                                    m.has_focus(command_id) || m.had_focus_last_frame(command_id)
                                })
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                                })
                            {
                                self.suggestions.clear();
                                ui.memory_mut(|m| m.request_focus(command_id));
                            }
                            let focused = ui.memory(|m| m.has_focus(command_id));
                            let mut moved = false;
                            let mut cursor_to = None;
                            let mut consumed_navigation = false;
                            // Keys typed after an Enter wait one pass, so they land after
                            // its newline; the TextEdit applies the keys before it first.
                            let deferred_id = command_id.with("after_enter");
                            let pass = ui.ctx().cumulative_pass_nr();
                            if let Some((at, events)) = ui.data_mut(|d| {
                                d.remove_temp::<(u64, Vec<egui::Event>)>(deferred_id)
                            }) && at + 1 == pass
                            {
                                ui.input_mut(|i| {
                                    i.events.splice(0..0, events);
                                });
                            }
                            let mut enter = None;
                            let answering = self.answer.waiting();
                            if focused && self.debug_ui.paused {
                                let has_selection = egui::text_edit::TextEditState::load(
                                    ui.ctx(),
                                    command_id,
                                )
                                .and_then(|state| state.cursor.char_range())
                                .is_some_and(|r| r.primary.index != r.secondary.index);
                                if !has_selection
                                    && ui.input_mut(|i| {
                                        i.consume_key(egui::Modifiers::CTRL, egui::Key::C)
                                    })
                                {
                                    self.stop_work();
                                }
                            }
                            if focused && (!self.main_busy() || answering) {
                                let mut after = Vec::new();
                                ui.input_mut(|i| {
                                    let Some(at) = i.events.iter().position(|e| {
                                        matches!(
                                            e,
                                            egui::Event::Key {
                                                key: egui::Key::Enter,
                                                pressed: true,
                                                ..
                                            }
                                        )
                                    }) else {
                                        return;
                                    };
                                    let mut tail = i.events.split_off(at);
                                    if let egui::Event::Key { modifiers, .. } = tail.remove(0) {
                                        enter = Some(modifiers);
                                    }
                                    for event in tail {
                                        if matches!(
                                            event,
                                            egui::Event::Text(_)
                                                | egui::Event::Paste(_)
                                                | egui::Event::Key { .. }
                                                | egui::Event::Cut
                                                | egui::Event::Copy
                                                | egui::Event::Ime(_)
                                        ) {
                                            after.push(event);
                                        } else {
                                            i.events.push(event);
                                        }
                                    }
                                });
                                if !after.is_empty() {
                                    ui.data_mut(|d| d.insert_temp(deferred_id, (pass, after)));
                                    ui.ctx().request_repaint();
                                }
                            }
                            let cursor_char = egui::text_edit::TextEditState::load(
                                ui.ctx(),
                                command_id,
                            )
                            .and_then(|state| state.cursor.char_range())
                            .map_or(self.command.chars().count(), |r| r.primary.index.0);
                            let byte_at = |text: &str, chars: usize| {
                                text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
                            };
                            let cursor_byte = byte_at(&self.command, cursor_char);
                            // Arrows recall history only from the first/last line of a block.
                            let on_first_line = !self.command[..cursor_byte].contains('\n');
                            let on_last_line = !self.command[cursor_byte..].contains('\n');
                            let mut run_now = false;
                            if focused
                                && self.can_recall_history()
                                && on_first_line
                                && !ui.input(|i| i.modifiers.any())
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                                })
                            {
                                consumed_navigation = true;
                                if let Some(command) = self.history.previous(&self.command) {
                                    self.command = command;
                                    moved = true;
                                }
                            }
                            if focused
                                && self.can_recall_history()
                                && on_last_line
                                && !ui.input(|i| i.modifiers.any())
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                                })
                            {
                                if let Some(command) = self.history.next_from(&self.command) {
                                    self.command = command;
                                    moved = true;
                                }
                                consumed_navigation = true;
                            }
                            if focused
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                                })
                            {
                                consumed_navigation = true;
                                let cursor =
                                    egui::text_edit::TextEditState::load(ui.ctx(), command_id)
                                        .and_then(|state| state.cursor.char_range())
                                        .map_or(self.command.chars().count(), |r| {
                                            r.primary.index.0
                                        });
                                if let Ok((prefix, range)) =
                                    session::completion_at(&self.command, cursor)
                                {
                                    self.suggestions = session::completions(
                                        &prefix,
                                        self.variables.keys().map(String::as_str),
                                    );
                                    ui.ctx().request_repaint();
                                    self.completion_range = Some(range.clone());
                                    if self.suggestions.len() == 1 {
                                        let completion = self.suggestions.remove(0);
                                        cursor_to = Some(apply_completion(&mut self.command, range, &completion));
                                        moved = true;
                                    }
                                }
                            }
                            // Focus traversal is computed at frame start, before key consumption.
                            if consumed_navigation {
                                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                            }
                            if moved {
                                self.suggestions.clear();
                                set_cursor(
                                    ui.ctx(),
                                    cursor_to.unwrap_or_else(|| self.command.chars().count()),
                                );
                            }
                            let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                            // Rounding to whole pixels can make one line a little higher than
                            // the field; only a block that is too long shows a scroll bar.
                            let height_id = command_id.with("height");
                            let last_height = ui.data(|d| d.get_temp::<f32>(height_id));
                            let bar = last_height.is_some_and(|h| h > ui.available_height() + 1.);
                            let input = egui::ScrollArea::vertical()
                                .scroll_bar_visibility(if bar {
                                    egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                                } else {
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden
                                })
                                .id_salt("command_input_scroll")
                                .auto_shrink([false, true])
                                .max_height(row_height * 8. + 4.)
                                // The default 64 px minimum would centre one line
                                // below the 34 px field and grow the card.
                                .min_scrolled_height(0.)
                                .show_themed(ui, |ui| {
                                    ui.add_enabled(
                                        !self.main_busy() || answering,
                                        egui::TextEdit::multiline(&mut self.command)
                                            .id(command_id)
                                            .lock_focus(true)
                                            .return_key(None)
                                            .desired_rows(1)
                                            .char_limit(1_000_000)
                                            .font(console_font.clone())
                                            .frame(egui::Frame::NONE)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(if self.debug_ui.paused {
                                                RichText::new(
                                                    "Debug command (dbcont, dbstep, dbquit)",
                                                )
                                                .font(console_font.clone())
                                                .color(palette.text_disabled)
                                            } else if answering {
                                                RichText::new("Answer for input")
                                                    .font(console_font.clone())
                                                    .color(palette.text_disabled)
                                            } else if self.history.entries.is_empty() {
                                                RichText::new(if ui.available_width() >= 260. {
                                                    "Type a command and press Enter"
                                                } else {
                                                    "Type a command"
                                                })
                                                    .font(console_font.clone())
                                                    .color(palette.text_disabled)
                                            } else {
                                                RichText::new("")
                                            }),
                                    )
                                })
                                .inner;
                            #[cfg(test)]
                            ui.data_mut(|d| d.insert_temp(command_id.with("scroll_bar"), bar));
                            #[cfg(test)]
                            if trace_command_scroll {
                                eprintln!("COMMAND_SCROLL input frame={} rect={:?} clip={:?} gained={} has_focus={} moved={} wanted={}",
                                    ui.ctx().cumulative_frame_nr(), input.rect, ui.clip_rect(), input.gained_focus(), input.has_focus(), moved,
                                    self.navigation.command_focus_requested(ui.ctx().cumulative_frame_nr()));
                            }
                            if last_height != Some(input.rect.height()) {
                                ui.data_mut(|d| d.insert_temp(height_id, input.rect.height()));
                                ui.ctx().request_repaint();
                            }
                            focus_areas::register(ui, &input, focus_areas::Area::Command);
                            // Request focus after TextEdit handles the menu click outside
                            // the field, otherwise it immediately surrenders focus again.
                            if focus_prompt && input.enabled() {
                                input.request_focus();
                                input.scroll_to_me(None);
                            }
                            if !self.busy
                                && ui.data_mut(|d| d.remove_temp::<bool>(command_id.with("refocus")))
                                    == Some(true)
                                && ui.memory(|m| m.focused().is_none())
                            {
                                // Unless the user moved focus elsewhere during the run.
                                input.request_focus();
                            }
                            // A script's prompt moves focus to the line once.
                            if answering && self.answer.take_focus() {
                                input.request_focus();
                                input.scroll_to_me(None);
                            }
                            // Reveal the prompt for explicit focus/history actions, not
                            // every focused frame: users can still inspect older output.
                            if input.gained_focus()
                                || moved
                                || self
                                    .navigation
                                    .command_focus_requested(ui.ctx().cumulative_frame_nr())
                            {
                                input.scroll_to_me(None);
                            }
                            // Enter is decided on the text as edited by the keys before it.
                            if let Some(modifiers) = enter {
                                // An answer is one line: Enter always sends it.
                                if answering
                                    || modifiers.command
                                    || (!modifiers.shift
                                        && !matrust::syntax::is_incomplete_in_workspace(
                                            &self.command,
                                            &|name| self.variables.contains_key(name),
                                        ))
                                {
                                    run_now = true;
                                } else {
                                    let end = self.command.chars().count();
                                    let (from, to) = egui::text_edit::TextEditState::load(
                                        ui.ctx(),
                                        command_id,
                                    )
                                    .and_then(|state| state.cursor.char_range())
                                    .map_or((end, end), |r| {
                                        let (a, b) = (r.primary.index.0, r.secondary.index.0);
                                        (a.min(b), a.max(b))
                                    });
                                    let bytes =
                                        byte_at(&self.command, from)..byte_at(&self.command, to);
                                    self.command.replace_range(bytes, "\n");
                                    set_cursor(ui.ctx(), from + 1);
                                    self.suggestions.clear();
                                    ui.ctx().request_repaint();
                                }
                            }
                            if run_now && answering {
                                let text = std::mem::take(&mut self.command);
                                if let Some(text) = self.answer.answer(&mut self.console, text) {
                                    // The echo extends the last line in place.
                                    self.console_rows.invalidate();
                                    let _ = self.worker.answers.send(text);
                                    ui.data_mut(|d| d.insert_temp(reveal_id, true));
                                }
                                self.suggestions.clear();
                                input.scroll_to_me(None);
                            } else if run_now && !self.command.trim().is_empty() && self.busy {
                                self.status =
                                    "Stop the Block Diagram run before running commands".into();
                            } else if run_now && !self.command.trim().is_empty() {
                                let command = std::mem::take(&mut self.command);
                                for (n, line) in command.lines().enumerate() {
                                    self.console.push(if n == 0 {
                                        format!(">> {line}")
                                    } else {
                                        line.to_owned()
                                    });
                                }
                                self.history.push(command.clone());
                                self.recovery_dirty = true;
                                self.suggestions.clear();
                                self.run(command);
                                ui.data_mut(|d| d.insert_temp(reveal_id, true));
                                input.scroll_to_me(None);
                                input.request_focus();
                                // The field is disabled while the run is busy and
                                // egui drops its focus; hand it back afterwards.
                                ui.data_mut(|d| d.insert_temp(command_id.with("refocus"), true));
                            }
                            if input.changed()
                                || input.clicked()
                                || (input.has_focus()
                                    && ui.input(|i| {
                                        [
                                            egui::Key::ArrowLeft,
                                            egui::Key::ArrowRight,
                                            egui::Key::Home,
                                            egui::Key::End,
                                        ]
                                        .iter()
                                        .any(|key| i.key_pressed(*key))
                                    }))
                            {
                                self.suggestions.clear();
                            }
                        });
                            });
                        });
                if !self.suggestions.is_empty() {
                    let choices = egui::Rect::from_min_max(
                        egui::pos2(body.left() + tokens::M, input_rect.bottom() + tokens::XS),
                        egui::pos2(body.right() - tokens::M, body.bottom() - tokens::M),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(choices), |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("completion_choices")
                                .max_height((completion_height - 10.).max(20.))
                                .show_themed(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        let mut chosen = None;
                                        for item in &self.suggestions {
                                            if ui.small_button(item).clicked() {
                                                chosen = Some(item.clone());
                                            }
                                        }
                                        if let Some(item) = chosen {
                                            if let Some(range) = self.completion_range.take()
                                                && self.command.get(range.clone()).is_some()
                                            {
                                                let caret = apply_completion(&mut self.command, range, &item);
                                                set_cursor(ui.ctx(), caret);
                                            }
                                            self.suggestions.clear();
                                            ui.memory_mut(|m| {
                                                m.request_focus(egui::Id::new("command_input"))
                                            });
                                        }
                                    });
                                });
                    });
                }
                ui.allocate_rect(body, egui::Sense::hover());
                #[cfg(test)]
                if trace_command_scroll && let Some(_command_scroll) = _command_scroll {
                    eprintln!("COMMAND_SCROLL after frame={} discard={} scroll_id={:?} inner={:?} content={:?} state={:?} remaining_smooth={:?}",
                        ui.ctx().cumulative_frame_nr(), ui.ctx().will_discard(), _command_scroll.id,
                        _command_scroll.inner_rect, _command_scroll.content_size, _command_scroll.state,
                        ui.input(|i| i.smooth_scroll_delta()));
                }
            },
        );
    }
}

fn history_preview(command: &str) -> String {
    let mut chars = command.chars();
    let mut preview: String = chars
        .by_ref()
        .take(96)
        .map(|c| match c {
            '\n' => '↵',
            '\r' | '\t' => ' ',
            c => c,
        })
        .collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

impl Workspace {
    fn can_recall_history(&self) -> bool {
        !self.main_busy() && !self.answer.waiting()
    }

    /// "History" in the Command Window header: earlier commands in a menu;
    /// picking one fills the input.
    fn command_history_menu(&mut self, ui: &mut egui::Ui) -> bool {
        let mut recalled = false;
        let link = panels::tool_link(ui, "History");
        let menu = egui::Popup::menu(&link);
        let restore_id = menu.get_id().with("restore_prompt");
        if link.clicked() && !menu.is_open() {
            let command_id = egui::Id::new("command_input");
            let focused =
                ui.memory(|m| m.had_focus_last_frame(command_id) || m.has_focus(command_id));
            ui.data_mut(|d| d.insert_temp(restore_id, focused));
        }
        let escape = menu.is_open() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        menu.show(|ui| {
            ui.set_width((ui.ctx().content_rect().width() - 48.).clamp(180., 360.));
            if self.history.entries.is_empty() {
                ui.weak("No commands yet");
                return;
            }
            let can_recall = self.can_recall_history();
            if !can_recall {
                ui.weak("Recall is available when the prompt is ready.");
            }
            let row_height = ui.spacing().interact_size.y.max(tokens::ROW);
            egui::ScrollArea::vertical()
                .id_salt("command_history")
                .max_height((ui.ctx().content_rect().height() - 64.).clamp(0., 280.))
                .show_rows_themed(ui, row_height, self.history.entries.len(), |ui, visible| {
                    ui.spacing_mut().interact_size.y = row_height;
                    for index in visible {
                        let item = &self.history.entries[self.history.entries.len() - 1 - index];
                        let button =
                            egui::Button::selectable(false, history_preview(item)).truncate();
                        if ui.add_enabled(can_recall, button).clicked() && can_recall {
                            self.command = item.clone();
                            self.suggestions.clear();
                            set_cursor(ui.ctx(), item.chars().count());
                            recalled = true;
                            ui.close();
                        }
                    }
                });
            ui.separator();
            if ui.button("Clear history").clicked() {
                self.history.clear();
                self.recovery_dirty = true;
                ui.close();
            }
        });
        recalled || (escape && ui.data_mut(|d| d.remove_temp::<bool>(restore_id)) == Some(true))
    }
}

/// One Command Window line: `>>` in accent, errors in the error colour,
/// `name =` headers muted and values in text.
fn console_line(
    entry: &str,
    at_start: bool,
    line: &str,
    font: &egui::FontId,
    line_height: f32,
    palette: &tokens::Palette,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    // Empty labels still need the same explicit height as every virtual row.
    let line = if line.is_empty() { " " } else { line };
    let format = |color| egui::TextFormat {
        font_id: font.clone(),
        color,
        line_height: Some(line_height),
        ..Default::default()
    };
    if at_start && let Some(command) = line.strip_prefix("K>>") {
        job.append("K>>", 0., format(palette.accent));
        job.append(command, 0., format(palette.text));
    } else if at_start && let Some(command) = line.strip_prefix(">>") {
        job.append(">>", 0., format(palette.accent));
        job.append(command, 0., format(palette.text));
    } else if entry.starts_with("K>>") || entry.starts_with(">>") {
        job.append(line, 0., format(palette.text));
    } else if entry.starts_with("Error:") || entry.starts_with("Error in ") {
        job.append(line, 0., format(palette.error));
    } else if line.trim_end().ends_with(" =") || line.trim().is_empty() {
        job.append(line, 0., format(palette.text_muted));
    } else {
        job.append(line, 0., format(palette.text));
    }
    job
}

/// The command line answers a running script's `input` or `pause` instead of
/// running commands. The prompt is the last console line; the answer is
/// appended to it as MATLAB echoes typed text after the prompt.
#[derive(Default)]
pub(super) struct AnswerState {
    prompt: Option<String>,
    focus: bool,
}

impl AnswerState {
    pub(super) fn waiting(&self) -> bool {
        self.prompt.is_some()
    }
    /// Show the script's output so far, then its prompt, and wait.
    pub(super) fn begin(&mut self, console: &mut Vec<String>, request: worker::InputRequest) {
        if request.clear {
            console.clear();
        }
        console.extend(request.output);
        let mut lines = request.prompt.split('\n');
        let mut last = lines.next().unwrap_or_default().to_owned();
        for line in lines {
            console.push(std::mem::replace(&mut last, line.to_owned()));
        }
        console.push(last.clone());
        self.prompt = Some(last);
        self.focus = true;
    }
    /// Echo the answer after its prompt; the text to send to the worker.
    pub(super) fn answer(&mut self, console: &mut Vec<String>, text: String) -> Option<String> {
        let prompt = self.prompt.take()?;
        self.focus = false;
        let echo = text.replace('\n', " ");
        match console.last_mut() {
            Some(line) if *line == prompt => line.push_str(&echo),
            _ => console.push(prompt + &echo),
        }
        Some(text)
    }
    /// The run ended or was stopped: the command line runs commands again.
    pub(super) fn cancel(&mut self) {
        self.prompt = None;
        self.focus = false;
    }
    /// Whether the command line should take focus this frame (once per prompt).
    pub(super) fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus)
    }
}

#[cfg(test)]
mod answer_tests {
    use super::{AnswerState, worker::InputRequest};

    fn request(output: &[&str], prompt: &str) -> InputRequest {
        InputRequest {
            output: output.iter().map(|s| (*s).to_owned()).collect(),
            clear: false,
            prompt: prompt.into(),
        }
    }

    #[test]
    fn answering_input_shows_output_then_prompt_and_echoes_the_answer() {
        let mut state = AnswerState::default();
        let mut console = vec![">> x = input('n? ')".to_owned()];
        assert!(!state.waiting());
        state.begin(&mut console, request(&["Hello"], "n? "));
        assert!(state.waiting());
        assert!(state.take_focus());
        assert!(!state.take_focus(), "focus moves once per prompt");
        assert_eq!(console, [">> x = input('n? ')", "Hello", "n? "]);
        assert_eq!(state.answer(&mut console, "3".into()).as_deref(), Some("3"));
        assert!(!state.waiting());
        assert_eq!(console.last().unwrap(), "n? 3");
        // No prompt is open any more: a second Enter sends nothing.
        assert_eq!(state.answer(&mut console, "4".into()), None);
    }

    #[test]
    fn answering_input_splits_multiline_prompts_clears_and_cancels() {
        let mut state = AnswerState::default();
        let mut console = vec!["old".to_owned()];
        let mut first = request(&["after clc"], "Line one\nValue: ");
        first.clear = true;
        state.begin(&mut console, first);
        assert_eq!(console, ["after clc", "Line one", "Value: "]);
        state.cancel();
        assert!(!state.waiting() && !state.take_focus());
        // A bare pause has an empty prompt; any answer, even empty, ends it.
        state.begin(&mut console, request(&[], ""));
        assert_eq!(console.last().unwrap(), "");
        assert_eq!(
            state.answer(&mut console, String::new()).as_deref(),
            Some("")
        );
        assert!(!state.waiting());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt_frame(
        app: &mut Workspace,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 400.),
                )),
                events,
                ..Default::default()
            },
            |ui| app.command_window(ui),
        )
    }

    fn prompt_fixture() -> (Workspace, egui::Context) {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.history.push("a=1".into());
        app.console = (0..100).map(|n| format!("row {n}")).collect();
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("command_input")));
        for _ in 0..3 {
            prompt_frame(&mut app, &ctx, vec![]);
        }
        (app, ctx)
    }

    fn prompt_key(app: &mut Workspace, ctx: &egui::Context, key: egui::Key) -> egui::FullOutput {
        for pressed in [true, false] {
            prompt_frame(
                app,
                ctx,
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        prompt_frame(app, ctx, vec![])
    }

    fn label_pos(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
    }

    fn click_prompt_label(app: &mut Workspace, ctx: &egui::Context, label: &str) {
        let pos = label_pos(&prompt_frame(app, ctx, vec![]), label).unwrap();
        for pressed in [true, false] {
            prompt_frame(
                app,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn clicked_completion_places_caret_after_identifier_in_character_coordinates() {
        let (mut app, ctx) = prompt_fixture();
        app.command = "disp('λ'); linOld;".into();
        set_cursor(&ctx, "disp('λ'); lin".chars().count());
        prompt_key(&mut app, &ctx, egui::Key::Tab);
        click_prompt_label(&mut app, &ctx, "linspace");
        prompt_frame(&mut app, &ctx, vec![egui::Event::Text("(0,1)".into())]);
        assert_eq!(app.command, "disp('λ'); linspace(0,1);");
    }

    #[test]
    fn escape_closes_the_names_and_keeps_the_prompt() {
        let (mut app, ctx) = prompt_fixture();
        prompt_frame(&mut app, &ctx, vec![egui::Event::Text("interp".into())]);
        prompt_key(&mut app, &ctx, egui::Key::Tab);
        assert!(app.suggestions.len() > 1);
        prompt_key(&mut app, &ctx, egui::Key::Escape);
        assert!(app.suggestions.is_empty());
        assert_eq!(app.command, "interp");
        prompt_frame(&mut app, &ctx, vec![egui::Event::Text("1".into())]);
        assert_eq!(app.command, "interp1");
    }

    #[test]
    fn letters_typed_with_the_click_into_the_prompt_stay_in_order() {
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // On a busy computer the click and the first letters share frames.
        for case in 0..8 {
            let (mut app, ctx) = prompt_fixture();
            if case < 4 {
                ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("command_input")));
            }
            prompt_frame(&mut app, &ctx, vec![]);
            let field = ctx
                .read_response(egui::Id::new("command_input"))
                .unwrap()
                .rect;
            let pos = egui::pos2(field.left() + 60., field.center().y);
            let letter = |text: &str| egui::Event::Text(text.into());
            let moved = egui::Event::PointerMoved(pos);
            let (down, up) = (click(pos, true), click(pos, false));
            let frames = match case % 4 {
                0 => vec![vec![moved, down, up, letter("r")]],
                1 => vec![vec![moved, down], vec![up, letter("r")]],
                2 => vec![vec![moved, down, letter("r")], vec![up]],
                _ => vec![vec![moved], vec![down], vec![letter("r")], vec![up]],
            };
            for events in frames {
                prompt_frame(&mut app, &ctx, events);
            }
            for text in ["o", "v", "e", "r"] {
                prompt_frame(&mut app, &ctx, vec![letter(text)]);
            }
            assert_eq!(app.command, "rover", "case {case}");
        }
    }

    #[test]
    fn history_escape_restores_prompt_focus_and_down_keeps_an_edited_recall() {
        let (mut app, ctx) = prompt_fixture();
        click_prompt_label(&mut app, &ctx, "History");
        assert!(egui::Popup::is_any_open(&ctx));
        prompt_key(&mut app, &ctx, egui::Key::Escape);
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("command_input"))));
        prompt_key(&mut app, &ctx, egui::Key::ArrowUp);
        prompt_frame(&mut app, &ctx, vec![egui::Event::Text("+2".into())]);
        prompt_key(&mut app, &ctx, egui::Key::ArrowDown);
        assert_eq!(app.command, "a=1+2");
        assert_eq!(app.history.entries, ["a=1"]);
    }

    #[test]
    fn prompt_pages_output_and_submit_reveals_the_bottom_once() {
        let (mut app, ctx) = prompt_fixture();
        prompt_frame(&mut app, &ctx, vec![egui::Event::Text("a=2".into())]);
        let up = prompt_key(&mut app, &ctx, egui::Key::PageUp);
        assert!(label_pos(&up, "row 99").is_none());
        let down = prompt_key(&mut app, &ctx, egui::Key::PageDown);
        assert!(label_pos(&down, "row 99").is_some());
        prompt_key(&mut app, &ctx, egui::Key::PageUp);
        assert_eq!(app.command, "a=2");
        let submitted = prompt_key(&mut app, &ctx, egui::Key::Enter);
        assert!(label_pos(&submitted, ">> a=2").is_some());
        app.console.push("result".into());
        prompt_frame(&mut app, &ctx, vec![]);
        assert!(label_pos(&prompt_frame(&mut app, &ctx, vec![]), "result").is_some());
        app.busy = false;
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("command_input")));
        prompt_key(&mut app, &ctx, egui::Key::PageUp);
        app.console.push("later output".into());
        prompt_frame(&mut app, &ctx, vec![]);
        assert!(label_pos(&prompt_frame(&mut app, &ctx, vec![]), "later output").is_none());
    }

    #[test]
    fn command_output_seeks_inside_wide_unicode_and_multiline_entries() {
        let mut cache = ConsoleRows::default();
        let mut console = vec![
            "banner".into(),
            format!(
                "{}{}end\nnext\n",
                "x\n".repeat(200_000),
                "α😀".repeat(100_000)
            ),
        ];
        cache.update(&console, 1);
        assert_eq!((cache.rows, cache.columns), (200_003, 200_003));
        assert!(cache.anchors.len() < 4000);
        assert_eq!(cache.line(&console[1], 199_999, 0..50), (0, "x"));
        let (half_cells, text) = cache.line(&console[1], 200_000, 199_950..200_040);
        assert!(half_cells > 2 * 199_000 && half_cells <= 2 * 199_950);
        assert!(text.starts_with("α😀") && text.ends_with("end"));
        assert_eq!(cache.line(&console[1], 200_001, 0..50), (0, "next"));
        assert_eq!(cache.line(&console[1], 200_002, 0..50), (0, ""));
        console.push(format!("{}tail", "z".repeat(1_000_000)));
        cache.retain_output(&mut console);
        assert!(cache.key.is_some());
        cache.update(&console, 1);
        let row = cache.rows - 1;
        assert_eq!(cache.entry_at(row), 1);
        let (half_cells, text) = cache.line(&console[2], row, 999_950..1_000_030);
        assert_eq!(half_cells + 2 * text.len(), 2 * 1_000_004);
        assert!(text.len() <= 600 && text.ends_with("tail"));
        cache.update(&console, 0);
        assert_eq!(cache.line(&console[0], 0, 0..50), (0, "banner"));
    }

    #[test]
    fn horizontal_checkpoints_preserve_tabs_combining_marks_and_thin_spaces() {
        let console = vec![
            (1..=800).map(|i| format!("{i:03}\t")).collect::<String>(),
            format!("{}END", "a\u{301}".repeat(4000)),
            format!("{}END", "i\u{2009}".repeat(4000)),
            format!("{}END", "\u{202f}".repeat(4000)),
        ];
        let mut rows = ConsoleRows::default();
        rows.update(&console, 0);
        assert_eq!(rows.columns, 6003);
        for (row, expected) in [(0, 5600), (1, 4003), (2, 6003), (3, 2003)] {
            let line = &console[row];
            for start in (0..expected).step_by(43) {
                let (origin, slice) = rows.line(line, row, start..start + 100);
                let offset = slice.as_ptr() as usize - line.as_ptr() as usize;
                let units = |s: &str| -> usize {
                    s.chars()
                        .map(|c| match c {
                            '\t' => 8,
                            '\u{301}' => 0,
                            '\u{2009}' | '\u{202f}' => 1,
                            _ => 2,
                        })
                        .sum()
                };
                assert_eq!(origin, units(&line[..offset]));
                assert!(origin <= 2 * start);
                assert!(origin + units(slice) >= 2 * expected.min(start + 100));
                assert!(!slice.starts_with('\u{301}'));
                assert!(!slice.ends_with('a'));
            }
        }
    }

    #[test]
    fn very_long_combining_sequence_cannot_force_unbounded_layout() {
        let console = vec![format!("first\nx{}\nlast", "\u{301}".repeat(100_000))];
        let mut rows = ConsoleRows::default();
        rows.update(&console, 0);
        let (origin, text) = rows.line(&console[0], 1, 0..100);
        assert_eq!(origin, 0);
        assert!(text.starts_with('x') && text.len() < 10_000);
        assert_eq!(rows.line(&console[0], 2, 0..100), (0, "last"));
    }

    #[test]
    fn script_diagnostics_and_multiline_headers_have_distinct_colours() {
        let palette = tokens::palette_for(false);
        let color = |entry, line| {
            console_line(
                entry,
                false,
                line,
                &egui::FontId::monospace(tokens::CONSOLE),
                20.,
                palette,
            )
            .sections[0]
                .format
                .color
        };
        assert_eq!(color("Error in script.m: bad", "bad"), palette.error);
        let entry = "\nx =\n\n     1";
        assert_eq!(color(entry, "x ="), palette.text_muted);
        assert_eq!(color(entry, "     1"), palette.text);
    }

    #[test]
    fn history_is_bounded_and_never_replaces_a_pending_answer() {
        let mut app = Workspace::with_context(egui::Context::default(), true);
        assert!(app.can_recall_history());
        app.busy = true;
        assert!(!app.can_recall_history());
        app.busy = false;
        app.answer.prompt = Some("n? ".into());
        assert!(!app.can_recall_history());
        let command = format!("a=1;\n{}", "😀".repeat(100_000));
        let preview = history_preview(&command);
        assert!(preview.starts_with("a=1;↵") && preview.ends_with('…'));
        assert_eq!(preview.chars().count(), 97);
    }

    #[test]
    fn command_window_cache_updates_after_push_and_twenty_thousand_entry_trim() {
        let mut console = vec!["one\ntwo".into()];
        let mut cache = ConsoleRows::default();
        cache.update(&console, 0);
        assert_eq!((cache.rows, cache.columns), (2, 3));
        console.push("longer".into());
        cache.update(&console, 0);
        assert_eq!((cache.rows, cache.columns), (3, 6));
        assert_eq!(cache.first_rows, [0, 2]);
        assert_eq!(cache.entry_at(2), 1);
        console.extend((0..19_998).map(|_| "x".into()));
        cache.update(&console, 0);
        // Retention can restore the previous length, so invalidate explicitly.
        console.extend(["new".into(), "newest".into()]);
        cache.retain_output(&mut console);
        cache.update(&console, 0);
        assert_eq!(console.len(), 20_001);
        assert!(console[0].starts_with("... 3 earlier output lines"));
        assert_eq!(cache.rows, 20_001);
        assert_eq!(cache.columns, console[0].len());
        assert_eq!(cache.entry_at(20_000), 20_000);
        assert_eq!(console[cache.entry_at(20_000)], "newest");
        // A later trim keeps the same length but changes the entries and dimensions.
        console.push("z".repeat(100));
        worker::keep_newest_output(&mut console);
        assert_eq!(console.len(), 20_001);
        cache.invalidate();
        cache.update(&console, 0);
        assert_eq!((cache.rows, cache.columns), (20_001, 100));
        assert!(console[0].starts_with("... 4 earlier output lines"));
        // An unchanged frame reuses the index rather than rebuilding it.
        let rebuilds = cache.rebuilds;
        cache.update(&console, 0);
        assert_eq!(cache.rebuilds, rebuilds);
    }
}
