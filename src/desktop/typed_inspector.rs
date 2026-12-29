//! Shared typed navigation, with numeric leaves delegated to the rooted editor.
use super::*;
use crate::theme::ThemedScrollArea;
use matrust::{Array, GraphicsKind, display_format::DisplayFormat};

const MAX_DEPTH: usize = 16;
const ROW_HEIGHT: f32 = 24.;
/// The one field an object of a user class is stored in; its content is internal.
const OBJECT_FIELD: &str = "MatRustHandle";

/// The value one step further in: the content of a cell or a field of a struct.
fn child(value: &Array, index: usize) -> Option<&Array> {
    match value {
        Array::Cell(cell) => cell.get_linear(index).ok().map(|v| v.as_ref()),
        Array::Struct(s) => s.slot(index).ok().map(|v| v.as_ref()),
        _ => None,
    }
}
/// The index of an element as it is written in code: `(3)`, or `(2,1)` in a matrix.
fn position(rows: usize, cols: usize, element: usize) -> String {
    if rows == 1 || cols == 1 {
        format!("({})", element + 1)
    } else {
        format!("({},{})", element % rows + 1, element / rows + 1)
    }
}
/// The name of that step in the breadcrumb.
fn step_name(value: &Array, index: usize) -> Option<String> {
    match value {
        Array::Cell(cell) => Some(format!(
            "Cell {{{},{}}}",
            index % cell.rows() + 1,
            index / cell.rows() + 1
        )),
        Array::Struct(s) => {
            let element = index / s.field_count().max(1);
            let field = s.field_names().get(index % s.field_count().max(1))?;
            let place = if s.len() == 1 {
                String::new()
            } else {
                position(s.rows(), s.cols(), element)
            };
            Some(format!("{place}.{field}"))
        }
        _ => None,
    }
}
/// A struct with something in it to open.
fn as_open_struct(value: &Array) -> Option<&matrust::StructArray> {
    match value {
        Array::Struct(s) if s.slot_count() != 0 && s.field_names() != [OBJECT_FIELD] => Some(s),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct State {
    root: Option<(String, Array)>,
    pub(super) path: Vec<usize>,
    pub(super) replacement: cell_replace_ui::State,
    replacement_open: Option<(u64, Vec<usize>)>,
    first: usize,
    changed: bool,
    action_frame: Option<u64>,
    /// `disp` text of the last text-only value (tables, structs, ...), per snapshot.
    text: Option<(Array, DisplayFormat, Preview)>,
}
impl State {
    pub(super) fn reset_navigation(&mut self) {
        self.path.clear();
        self.first = 1;
        // Retain prior root so sync still distinguishes a genuine changed value.
    }
    pub(super) fn open_cell(&mut self, index: usize, frame: u64) {
        if self.path.len() < MAX_DEPTH && self.action_frame != Some(frame) {
            self.path.push(index);
            self.first = 1;
            self.action_frame = Some(frame);
        }
    }
    pub(super) fn accept_edit(&mut self, before: &Array, after: &Array) {
        if let Some((_, root)) = &mut self.root
            && root.same_snapshot(before)
        {
            *root = after.clone();
        }
    }
    fn sync(&mut self, name: &str, root: &Array) {
        let same = self
            .root
            .as_ref()
            .is_some_and(|(n, old)| n == name && old.same_snapshot(root));
        if !same {
            self.changed = self.root.as_ref().is_some_and(|(n, _)| n == name);
            self.root = Some((name.into(), root.clone()));
            self.path.clear();
            self.first = 1;
        }
    }
    fn leaf<'a>(&self, root: &'a Array) -> Option<&'a Array> {
        let mut leaf = root;
        for &index in self.path.iter().take(MAX_DEPTH) {
            leaf = child(leaf, index)?;
        }
        Some(leaf)
    }
    /// The grid can only write to variables and cells, so a value inside a struct is shown.
    fn inside_struct(&self, root: &Array) -> bool {
        let mut value = root;
        for &index in self.path.iter().take(MAX_DEPTH) {
            if matches!(value, Array::Struct(_)) {
                return true;
            }
            let Some(next) = child(value, index) else {
                return false;
            };
            value = next;
        }
        false
    }
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        root: &Array,
        figures: &BTreeMap<u32, Figure>,
        format: DisplayFormat,
        enabled: bool,
    ) -> Option<(Array, Vec<usize>)> {
        self.sync(name, root);
        if matches!(root, Array::Cell(_) | Array::Graphics(_)) {
            ui.label(
                "Edit scalar cell contents in the grid. Double-click other contents to open them. Replace uses a workspace value.",
            );
        }
        if self.changed {
            ui.small("Variable changed; returned to the root value.");
        }
        let mut truncate = None;
        ui.add_enabled_ui(enabled, |ui| {
            // Breadcrumb: frameless path segments in text 2.
            ui.horizontal_wrapped(|ui| {
                ui.visuals_mut().widgets.inactive.fg_stroke.color =
                    tokens::palette(ui.ctx()).text_muted;
                if ui.add(egui::Button::new("Root").frame(false)).clicked() {
                    truncate = Some(0);
                }
                let mut value = root;
                for (depth, &index) in self.path.iter().enumerate() {
                    let (Some(name), Some(next)) = (step_name(value, index), child(value, index))
                    else {
                        break;
                    };
                    ui.label("/");
                    if ui.add(egui::Button::new(name).frame(false)).clicked() {
                        truncate = Some(depth + 1);
                    }
                    value = next;
                }
            });
        });
        let frame = ui.ctx().cumulative_frame_nr();
        if enabled
            && !ui.ctx().will_discard()
            && self.action_frame != Some(frame)
            && let Some(depth) = truncate.take()
        {
            self.path.truncate(depth);
            self.first = 1;
            self.action_frame = Some(frame);
        }
        let Some(value) = self.leaf(root) else {
            self.path.clear();
            self.first = 1;
            return None;
        };
        if let Some(s) = as_open_struct(value) {
            let enabled = enabled && self.path.len() < MAX_DEPTH;
            if let Some(index) = struct_view(ui, s, &self.path, enabled)
                && !ui.ctx().will_discard()
            {
                self.open_cell(index, frame);
            }
            return None;
        }
        if self.inside_struct(root) {
            self.text_view(ui, value, format);
            return None;
        }
        if value.is_numeric_array()
            || matches!(value, Array::Character(_) | Array::Typed(_) | Array::Str(_))
            || matches!(value, Array::Table(t) if !t.is_timetable())
        {
            return Some((value.clone(), self.path.clone()));
        }
        if text_only(value) {
            self.text_view(ui, value, format);
            return None;
        }
        if let Array::Cell(cell) = value {
            self.cell_navigation(ui, name, cell, enabled);
            let value = self.leaf(root)?;
            return Some((value.clone(), self.path.clone()));
        }
        ui.label(format!(
            "{} rows x {} columns | {}",
            value.rows(),
            value.cols(),
            workspace_type_label(value)
        ));
        if matches!(value, Array::Str(_)) {
            ui.label("String values are read-only.");
        }
        if value.is_empty() {
            ui.label("Empty value; no elements.");
        }
        let count = value.len();
        ui.add_enabled_ui(enabled && count != 0, |ui| {
            ui.horizontal(|ui| {
                ui.label("First item (column-major)");
                ui.add(egui::DragValue::new(&mut self.first).range(1..=count.max(1)));
            });
        });
        self.first = self.first.clamp(1, count.max(1));
        if matches!(value, Array::Graphics(_)) {
            ui.small("State refers to the current workspace figure snapshot. Handles are not numeric IDs.");
        }
        let mut descend = None;
        let mut replace = None;
        let start = self.first - 1;
        let height = ui.available_height().clamp(48., 320.);
        egui::ScrollArea::both()
            .id_salt(("typed_items", name, &self.path, self.first))
            .max_height(height)
            .show_rows_themed(ui, ROW_HEIGHT, count.saturating_sub(start), |ui, rows| {
                for offset in rows.take(32) {
                    let index = start + offset;
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(ROW_HEIGHT);
                            match value {
                                Array::Str(s) => {
                                    ui.label(format!(
                                        "({},{})",
                                        index % s.rows() + 1,
                                        index / s.rows() + 1
                                    ));
                                    ui.monospace(matrust::StringArray::preview_item(
                                        &s.data()[index],
                                    ));
                                }
                                Array::Cell(cell) => {
                                    let Ok(child) = cell.get_linear(index) else {
                                        return;
                                    };
                                    let row = index % cell.rows() + 1;
                                    let col = index / cell.rows() + 1;
                                    if ui
                                        .add_enabled(
                                            enabled && self.path.len() < MAX_DEPTH,
                                            egui::Button::new(format!("Open {{{row},{col}}}")),
                                        )
                                        .clicked()
                                    {
                                        descend = Some(index);
                                    }
                                    if ui
                                        .add_enabled(
                                            enabled && self.path.len() < MAX_DEPTH,
                                            egui::Button::new(format!("Replace {{{row},{col}}}")),
                                        )
                                        .clicked()
                                    {
                                        replace = Some(index);
                                    }
                                    ui.label(format!(
                                        "{} x {} | {}",
                                        child.rows(),
                                        child.cols(),
                                        workspace_type_label(child)
                                    ));
                                }
                                Array::Graphics(handles) => {
                                    let Ok(handle) = handles.get_linear(index) else {
                                        return;
                                    };
                                    let live = figures
                                        .iter()
                                        .take(16)
                                        .find(|(_, figure)| handle.is_live_in(figure))
                                        .map(|(&id, _)| id);
                                    let state = live.map_or_else(
                                        || "Deleted / unavailable".into(),
                                        |id| format!("Live in Figure {id}"),
                                    );
                                    ui.monospace(format!(
                                        "Handle {} | {} | {state}",
                                        index + 1,
                                        graphics_kind(handle.kind())
                                    ));
                                }
                                _ => {
                                    let row = index % value.rows();
                                    let col = index / value.rows();
                                    let Ok(scalar) = value.scalar(row, col) else {
                                        return;
                                    };
                                    ui.label(format!("({},{})", row + 1, col + 1));
                                    let _ = scalar_cell_button(ui, scalar, false);
                                    if ui
                                        .add_enabled(enabled, egui::Button::new("Copy value"))
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(scalar.to_string());
                                    }
                                }
                            }
                        });
                    });
                }
            });
        let frame = ui.ctx().cumulative_frame_nr();
        if let Some(index) = replace
            && self.replacement_open.is_none()
            && self.action_frame != Some(frame)
        {
            let mut path = Vec::with_capacity(self.path.len() + 1);
            path.extend_from_slice(&self.path);
            path.push(index);
            self.replacement_open = Some((frame, path));
        }
        if enabled && !ui.ctx().will_discard() && self.action_frame != Some(frame) {
            if let Some(depth) = truncate {
                self.path.truncate(depth);
                self.first = 1;
                self.action_frame = Some(frame);
            } else if let Some(index) = descend {
                self.path.push(index);
                self.first = 1;
                self.action_frame = Some(frame);
            }
        }
        None
    }
    /// Compact, virtualized access to the established Open/Replace workflow.
    /// Three items per row leave space for the spreadsheet in a normal window.
    fn cell_navigation(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        cell: &matrust::CellArray,
        enabled: bool,
    ) {
        let count = cell.len();
        ui.add_enabled_ui(enabled && count != 0, |ui| {
            ui.horizontal(|ui| {
                ui.label("First item (column-major)");
                ui.add(egui::DragValue::new(&mut self.first).range(1..=count.max(1)));
            });
        });
        self.first = self.first.clamp(1, count.max(1));
        let start = self.first - 1;
        let mut open = None;
        let mut replace = None;
        egui::ScrollArea::vertical()
            .id_salt(("cell_navigation", name, &self.path, self.first))
            .max_height(60.)
            .show_rows_themed(
                ui,
                ROW_HEIGHT,
                count.saturating_sub(start).div_ceil(3),
                |ui, rows| {
                    for row in rows.take(8) {
                        ui.horizontal(|ui| {
                            for offset in 0..3 {
                                let index = start + row * 3 + offset;
                                if index >= count {
                                    break;
                                }
                                let (r, c) = (index % cell.rows() + 1, index / cell.rows() + 1);
                                ui.push_id(index, |ui| {
                                    ui.add_enabled_ui(
                                        enabled && self.path.len() < MAX_DEPTH,
                                        |ui| {
                                            if ui.button(format!("Open {{{r},{c}}}")).clicked() {
                                                open = Some(index);
                                            }
                                            if ui.button(format!("Replace {{{r},{c}}}")).clicked() {
                                                replace = Some(index);
                                            }
                                        },
                                    );
                                });
                            }
                        });
                    }
                },
            );
        let frame = ui.ctx().cumulative_frame_nr();
        if enabled && self.action_frame != Some(frame) {
            if let Some(index) = replace
                && self.replacement_open.is_none()
            {
                let mut path = self.path.clone();
                path.push(index);
                self.replacement_open = Some((frame, path));
            }
            if !ui.ctx().will_discard()
                && let Some(index) = open
            {
                self.open_cell(index, frame);
            }
        }
    }
}
/// Kinds with no per-element editor: shown as their `disp` text, read-only.
fn text_only(value: &Array) -> bool {
    matches!(
        value,
        Array::Struct(_)
            | Array::Categorical(_)
            | Array::Datetime(_)
            | Array::Duration(_)
            | Array::Sparse(_)
            | Array::Handle(_)
            | Array::Sym(_)
    ) || matches!(value, Array::Table(t) if t.is_timetable())
}
/// Above this the preview would stall the UI thread; `head` shows part of it.
const TEXT_PREVIEW_BYTES: usize = 8 << 20;
// Long lines are split at UTF-8 boundaries so a single visible label cannot
// make egui shape an entire multi-megabyte value.
const LINE_BYTES: usize = 512;

enum Preview {
    Grid(TextGrid),
    Lines {
        text: String,
        offsets: Vec<usize>,
        columns: usize,
    },
}

impl Preview {
    fn new(value: &Array, format: &DisplayFormat) -> Self {
        let too_large = "Too large to preview here. Inspect a smaller slice in the Command Window.";
        let text = if value.bytes() > TEXT_PREVIEW_BYTES {
            too_large.into()
        } else if let Array::Sym(s) = value {
            // Array::bytes counts only the shared handles. Limit expression
            // work separately before printing, including repeated subtrees.
            let budget = s
                .data
                .iter()
                .try_fold(65_536usize, |left, e| left.checked_sub(e.size()));
            if budget.is_none() {
                too_large.into()
            } else {
                // This printer also supports N-D symbolic arrays.
                let body = matrust::display_format::sym_body_with_prefs(
                    s,
                    &Default::default(),
                    matsym::float::DEFAULT_DIGITS,
                );
                if body.len() > format.max_bytes {
                    too_large.into()
                } else {
                    body
                }
            }
        } else {
            match matrust::display_format::disp(value, format) {
                Ok(Some(text)) => text,
                Ok(None) => "Empty value; no elements.".into(),
                Err(e) => format!("Cannot display this value: {e}"),
            }
        };
        if matches!(value, Array::Table(_))
            && let Some(grid) = text_grid(&text)
        {
            return Self::Grid(grid);
        }
        Self::lines(text)
    }

    fn lines(text: String) -> Self {
        let mut offsets = vec![0];
        let mut columns = 0;
        let mut start = 0;
        while start < text.len() {
            let end = text.floor_char_boundary((start + LINE_BYTES).min(text.len()));
            let chunk = &text[start..end];
            let line = chunk.split_once('\n').map_or(chunk, |(line, _)| line);
            columns = columns.max(line.chars().count());
            start += line.len();
            if text.as_bytes().get(start) == Some(&b'\n') {
                start += 1;
            }
            offsets.push(start);
        }
        Self::Lines {
            text,
            offsets,
            columns,
        }
    }
}

impl State {
    fn preview(&mut self, value: &Array, mut format: DisplayFormat) -> &Preview {
        // The horizontal scrollbar replaces Command Window column paging.
        // Resizing the console alone should not invalidate the cached grid.
        format.width = 10_000;
        format.max_bytes = format.max_bytes.min(DisplayFormat::default().max_bytes);
        if self
            .text
            .as_ref()
            .is_some_and(|(v, f, _)| *f != format || !v.same_snapshot(value))
        {
            self.text = None;
        }
        &self
            .text
            .get_or_insert_with(|| (value.clone(), format, Preview::new(value, &format)))
            .2
    }

    fn text_view(&mut self, ui: &mut egui::Ui, value: &Array, format: DisplayFormat) {
        let muted = tokens::palette(ui.ctx()).text_muted;
        ui.label(
            egui::RichText::new(
                "Read-only view. Change values with commands in the Command Window.",
            )
            .color(muted),
        );
        match self.preview(value, format) {
            Preview::Grid(grid) => grid_view(ui, grid),
            Preview::Lines {
                text,
                offsets,
                columns,
            } => {
                let font = egui::TextStyle::Monospace.resolve(ui.style());
                let width = ui.fonts_mut(|f| f.glyph_width(&font, '0')) * *columns as f32;
                let height = ui.text_style_height(&egui::TextStyle::Monospace);
                ui.spacing_mut().item_spacing.y = 0.;
                egui::ScrollArea::both()
                    .id_salt("typed_text")
                    .auto_shrink([false, false])
                    .show_rows_themed(ui, height, offsets.len() - 1, |ui, rows| {
                        ui.set_min_width(width);
                        for row in rows {
                            let line =
                                text[offsets[row]..offsets[row + 1]].trim_end_matches(['\r', '\n']);
                            ui.add(
                                egui::Label::new(egui::RichText::new(line).monospace()).extend(),
                            );
                        }
                    });
            }
        }
    }
}

/// A table's `disp` text as a caption header and cells. The rule line
/// (underscores) under the header gives each column's extent; text left of the first column is
/// the row-name column.
pub(super) struct TextGrid {
    pub(super) header: Vec<String>,
    pub(super) rows: Vec<Vec<String>>,
    /// Columns whose every non-empty cell is a number (right-aligned).
    pub(super) numeric: Vec<bool>,
    /// Widest cell per column, in characters.
    chars: Vec<usize>,
}

pub(super) fn text_grid(text: &str) -> Option<TextGrid> {
    // Bound parsing and cell allocations. Wide or very large timetables
    // keep their full formatted contents in the virtualized text view.
    if text.len() > 512 * 1024 || text.lines().any(|l| l.len() > LINE_BYTES) {
        return None;
    }
    let lines: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
    let rule = |c: char| c == '_' || c == '-';
    let dash = lines
        .iter()
        .position(|l| l.iter().any(|&c| rule(c)) && l.iter().all(|&c| rule(c) || c == ' '))?;
    if dash == 0 {
        return None;
    }
    let mut runs = Vec::new();
    let line = &lines[dash];
    let mut i = 0;
    while i < line.len() {
        if rule(line[i]) {
            let start = i;
            while i < line.len() && rule(line[i]) {
                i += 1;
            }
            runs.push((start, i));
        } else {
            i += 1;
        }
    }
    if runs.is_empty() || runs.len() > 512 {
        return None;
    }
    let body: Vec<&Vec<char>> = lines[dash + 1..]
        .iter()
        .filter(|l| l.iter().any(|c| !c.is_whitespace()))
        .collect();
    if body.len().saturating_mul(runs.len() + 1) > 65_536 {
        return None;
    }
    let first = runs[0].0;
    let names = body
        .iter()
        .any(|l| l.iter().take(first).any(|c| !c.is_whitespace()));
    let mut bounds = vec![if names { first } else { 0 }];
    for pair in runs.windows(2) {
        bounds.push((pair[0].1 + pair[1].0).div_ceil(2));
    }
    bounds.push(usize::MAX);
    let cut = |line: &[char]| -> Vec<String> {
        let mut cells = Vec::with_capacity(bounds.len());
        if names {
            let end = first.min(line.len());
            cells.push(line[..end].iter().collect::<String>().trim().to_owned());
        }
        for pair in bounds.windows(2) {
            let (a, b) = (pair[0].min(line.len()), pair[1].min(line.len()));
            cells.push(line[a..b].iter().collect::<String>().trim().to_owned());
        }
        cells
    };
    let header = cut(&lines[dash - 1]);
    let rows: Vec<Vec<String>> = body.iter().map(|l| cut(l)).collect();
    let columns = header.len();
    let numeric = (0..columns)
        .map(|k| {
            rows.iter().any(|r| !r[k].is_empty())
                && rows
                    .iter()
                    .all(|r| r[k].is_empty() || r[k].parse::<f64>().is_ok())
        })
        .collect();
    let chars = (0..columns)
        .map(|k| rows.iter().map(|r| r[k].chars().count()).max().unwrap_or(0))
        .collect();
    Some(TextGrid {
        header,
        rows,
        numeric,
        chars,
    })
}

/// Plan section 9 table: 24 px rows, caption header with one divider under
/// it, values in mono (numbers right-aligned), no zebra.
fn grid_view(ui: &mut egui::Ui, grid: &TextGrid) {
    let p = tokens::palette(ui.ctx());
    let mono = egui::FontId::monospace(tokens::CODE);
    let caption = crate::panels::caption_semibold(ui);
    let digit = ui.fonts_mut(|f| f.glyph_width(&mono, '0'));
    let widths: Vec<f32> = (0..grid.header.len())
        .map(|k| {
            let head = ui.fonts_mut(|f| {
                f.layout_no_wrap(grid.header[k].to_uppercase(), caption.clone(), p.text)
                    .size()
                    .x
            });
            (grid.chars[k] as f32 * digit).max(head).max(32.) + 2. * tokens::M
        })
        .collect();
    let total: f32 = widths.iter().sum();
    ui.add_space(tokens::XS);
    ui.spacing_mut().item_spacing.y = 0.;
    egui::ScrollArea::both()
        .id_salt("typed_grid")
        .auto_shrink([false, false])
        .show_rows_themed(ui, ROW_HEIGHT, grid.rows.len() + 1, |ui, range| {
            let width = total.max(ui.available_width());
            for index in range {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), egui::Sense::hover());
                let (cells, font, color) = match index.checked_sub(1) {
                    None => (&grid.header, caption.clone(), p.text_muted),
                    Some(row) => (&grid.rows[row], mono.clone(), p.text),
                };
                let mut x = rect.left();
                for (k, cell) in cells.iter().enumerate() {
                    let w = widths[k];
                    if x > ui.clip_rect().right() {
                        break;
                    }
                    if x + w < ui.clip_rect().left() {
                        x += w;
                        continue;
                    }
                    let text = if index == 0 {
                        cell.to_uppercase()
                    } else {
                        cell.clone()
                    };
                    let (pos, align) = if grid.numeric[k] {
                        (
                            egui::pos2(x + w - tokens::M, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                        )
                    } else {
                        (
                            egui::pos2(x + tokens::M, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                        )
                    };
                    ui.painter().text(pos, align, text, font.clone(), color);
                    x += w;
                }
                if index == 0 {
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 0.5,
                        egui::Stroke::new(1., p.hairline),
                    );
                }
            }
        });
}
/// A struct as a table: the fields of a single struct below each other, of an
/// array one row per element and one column per field. Returns the slot to open.
fn struct_view(
    ui: &mut egui::Ui,
    value: &matrust::StructArray,
    path: &[usize],
    enabled: bool,
) -> Option<usize> {
    const COLUMN: f32 = 144.;
    let p = tokens::palette(ui.ctx());
    let mono = egui::FontId::monospace(tokens::CODE);
    let digit = ui.fonts_mut(|f| f.glyph_width(&mono, '0'));
    let wide = |chars: usize| chars as f32 * digit + 2. * tokens::M;
    let names = value.field_names();
    let single = value.len() == 1;
    let longest = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    ui.label(
        egui::RichText::new(
            "Double-click a value to open it. Change values with commands in the Command Window.",
        )
        .color(p.text_muted),
    );
    ui.add_space(tokens::XS);
    ui.spacing_mut().item_spacing.y = 0.;
    // The first column holds the names of the rows, the others can be opened.
    let first = if single {
        wide(longest.max("Field".len()))
    } else {
        wide(position(value.rows(), value.cols(), value.len() - 1).len())
    };
    let columns: Vec<f32> = if single {
        vec![(ui.available_width() - first - tokens::L).max(COLUMN)]
    } else {
        names
            .iter()
            .map(|n| wide(n.chars().count()).max(COLUMN))
            .collect()
    };
    let total = first + columns.iter().sum::<f32>();
    let rows = if single { names.len() } else { value.len() };
    let mut open = None;
    egui::ScrollArea::both()
        .id_salt(("struct_view", path))
        .auto_shrink([false, false])
        .show_rows_themed(ui, ROW_HEIGHT, rows + 1, |ui, range| {
            for index in range {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(total, ROW_HEIGHT), egui::Sense::hover());
                let text = |x: f32, width: f32, text: String, color| {
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(x, rect.top()),
                        egui::vec2(width - tokens::XS, ROW_HEIGHT),
                    );
                    ui.painter()
                        .with_clip_rect(cell.intersect(ui.clip_rect()))
                        .text(
                            egui::pos2(x + tokens::M, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            text,
                            mono.clone(),
                            color,
                        );
                };
                let head = match index.checked_sub(1) {
                    None if single => "Field".to_owned(),
                    None => String::new(),
                    Some(row) if single => names[row].clone(),
                    Some(row) => position(value.rows(), value.cols(), row),
                };
                text(rect.left(), first, head, p.text_muted);
                let mut x = rect.left() + first;
                for (k, &width) in columns.iter().enumerate() {
                    let left = x;
                    x += width;
                    if left > ui.clip_rect().right() || x < ui.clip_rect().left() {
                        continue;
                    }
                    let Some(row) = index.checked_sub(1) else {
                        let name = if single { "Value" } else { &names[k] };
                        text(left, width, name.to_owned(), p.text_muted);
                        continue;
                    };
                    let slot = if single { row } else { row * names.len() + k };
                    let Ok(content) = value.slot(slot) else {
                        continue;
                    };
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(left, rect.top()),
                        egui::vec2(width, ROW_HEIGHT),
                    );
                    let response = ui.interact(
                        cell,
                        ui.id().with(("slot", slot)),
                        if enabled {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    let shown = workspace_tools::value_preview(content);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &shown)
                    });
                    let visuals = ui.style().interact(&response);
                    if enabled && (response.hovered() || response.has_focus()) {
                        ui.painter().rect_filled(
                            cell.shrink(1.),
                            visuals.corner_radius,
                            visuals.weak_bg_fill,
                        );
                    }
                    text(left, width, shown, p.text);
                    if response.double_clicked()
                        || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        open = Some(slot);
                    }
                }
                if index == 0 {
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 0.5,
                        egui::Stroke::new(1., p.hairline),
                    );
                }
            }
        });
    open
}
fn graphics_kind(kind: GraphicsKind) -> &'static str {
    match kind {
        GraphicsKind::Placeholder => "GraphicsPlaceholder",
        GraphicsKind::Root => "Root",
        GraphicsKind::Figure => "Figure",
        GraphicsKind::Axes => "Axes",
        GraphicsKind::Series => "Series",
        GraphicsKind::TextBox => "TextBox",
        GraphicsKind::Annotation => "Annotation",
        GraphicsKind::Legend => "Legend",
        GraphicsKind::Baseline => "Baseline",
        GraphicsKind::Text => "Text",
        GraphicsKind::Colorbar => "Colorbar",
        GraphicsKind::Image => "Image",
        GraphicsKind::Volume => "Volume",
        GraphicsKind::SliceViewer => "SliceViewer",
        GraphicsKind::OrthosliceViewer => "OrthosliceViewer",
        GraphicsKind::TiledLayout => "TiledChartLayout",
        GraphicsKind::NumericRuler => "NumericRuler",
        GraphicsKind::ConstantLine => "ConstantLine",
        GraphicsKind::Rectangle => "Rectangle",
        GraphicsKind::Roi(shape) => shape.class_name(),
        GraphicsKind::UiComponent => "UIComponent",
    }
}

impl Workspace {
    pub(super) fn variable_editor(&mut self, ctx: &egui::Context) {
        let Some(name) = self.editing_variable.clone() else {
            self.numeric_editor.invalidate(false);
            self.typed_inspector = Default::default();
            return;
        };
        let Some(matrix) = self.variables.get(&name).cloned() else {
            self.editing_variable = None;
            self.numeric_editor.invalidate(false);
            self.typed_inspector = Default::default();
            return;
        };
        let mut open = true;
        // Limit restored sizes too, including after changing desktop zoom.
        let screen = ctx.content_rect();
        let limit = (screen.size() - egui::vec2(16., 16.)).max(egui::Vec2::splat(1.));
        let size = egui::vec2(900., 440.).min(limit);
        let title = format!("Variable Editor — {name}");
        egui::Window::new(title.as_str())
            .id(egui::Id::new("variable_editor"))
            // Keep the initial inspector clear of the desktop menu row.
            .default_pos(screen.center() - size / 2.)
            .collapsible(false)
            .title_bar(false)
            .frame(dialog_windows::dialog_frame(ctx))
            .min_size(egui::vec2(360., 320.).min(limit))
            .max_size(limit)
            .default_size(size)
            .show(ctx, |ui| {
                self.numeric_editor.close_id = Some(ui.id().with("window_chrome_close"));
                let body = |ui: &mut egui::Ui| {
                    ui.label(format!(
                        "{} × {} · {}",
                        apps::count(matrix.rows(), "row"),
                        apps::count(matrix.cols(), "column"),
                        workspace_type_label(&matrix)
                    ));
                    let enabled = !self.busy && !self.file_action_pending() && !self.allow_close;
                    self.cell_replacement_ui(ui, enabled);
                    let enabled = !self.busy && !self.file_action_pending() && !self.allow_close;
                    if matrix.is_numeric_array()
                        || matches!(matrix, Array::Character(_) | Array::Typed(_))
                    {
                        self.typed_inspector.sync(&name, &matrix);
                        self.numeric_variable_ui(ui, &name, &matrix, &matrix, vec![], enabled);
                    } else if let Some((leaf, path)) = self.typed_inspector.show(
                        ui,
                        &name,
                        &matrix,
                        &self.all_figures,
                        self.display_format,
                        enabled && !self.numeric_editor.has_draft(),
                    ) {
                        self.numeric_variable_ui(ui, &name, &matrix, &leaf, path, enabled);
                    } else {
                        self.numeric_editor.invalidate(false);
                    }
                    if !ctx.will_discard()
                        && let Some((frame, path)) = self.typed_inspector.replacement_open.take()
                        && enabled
                        && frame == ctx.cumulative_frame_nr()
                    {
                        use matrust::variable_edit::cell_replace::{Binding, CellTarget};
                        if let Ok(target) = Binding::new(name.clone(), matrix.clone())
                            .and_then(|binding| CellTarget::new(binding, path))
                        {
                            self.typed_inspector
                                .replacement
                                .open(target, self.numeric_editor.revision());
                            self.typed_inspector.action_frame = Some(frame);
                            ctx.request_repaint();
                        }
                    }
                };
                // Keep Close accessible even when a long breadcrumb or an
                // expanded replacement form leaves little space for the grid.
                dialog_windows::window_chrome(ui, &title, Some(&mut open), |ui| {
                    egui::ScrollArea::both()
                        .id_salt("variable_editor_body")
                        .auto_shrink([false, false])
                        .min_scrolled_width(0.)
                        .min_scrolled_height(0.)
                        .scroll_source(
                            egui::scroll_area::ScrollSource::SCROLL_BAR
                                | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
                        )
                        .show_themed(ui, body);
                })
            });
        if !ctx.will_discard() {
            if !open {
                self.request_variable_editor_close();
            }
            self.numeric_editor.edit_failed = false;
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    fn body(preview: &Preview) -> &str {
        let Preview::Lines { text, .. } = preview else {
            panic!("expected plain text")
        };
        text
    }

    #[test]
    fn symbolic_values_use_read_only_text_and_refresh_on_rebind() {
        let mut state = State::default();
        let symbol = Array::Sym(matsym::SymArray::scalar(matsym::Expr::sym("x")));
        assert!(text_only(&symbol));
        assert_eq!(body(state.preview(&symbol, Default::default())).trim(), "x");
        let pair = Array::Sym(matsym::SymArray::row(vec![
            matsym::Expr::sym("y"),
            matsym::Expr::int(2),
        ]));
        assert_eq!(
            body(state.preview(&pair, Default::default())).trim(),
            "[y, 2]"
        );
    }

    #[test]
    fn read_only_preview_follows_session_precision_without_reformatting_every_frame() {
        use matrust::sparse::{SparseMatrix, SparseValues};
        let value = Array::Sparse(
            SparseMatrix::from_parts(
                1,
                1,
                vec![0, 1],
                vec![0],
                SparseValues::Double(vec![1.23456789]),
            )
            .unwrap(),
        );
        let mut state = State::default();
        let fmt = DisplayFormat::default();
        let short = body(state.preview(&value, fmt));
        assert!(!short.contains("1.234567"));
        let ptr = short.as_ptr();
        assert_eq!(body(state.preview(&value.clone(), fmt)).as_ptr(), ptr);
        let long = body(state.preview(&value, DisplayFormat { long: true, ..fmt }));
        assert!(long.contains("1.234567"));
    }

    #[test]
    fn timetable_grid_is_reused_after_command_window_resize() {
        use matrust::{DurationArray, Matrix, TableArray, table_array::TableParts};
        let mut parts = TableParts::new(
            vec!["Height".into()],
            vec![Array::Numeric(Matrix::scalar(12.))],
            1,
        );
        parts.row_times = Some(Array::Duration(
            DurationArray::new(1, 1, vec![0.], "hh:mm:ss").unwrap(),
        ));
        let table = Array::Table(TableArray::new(parts).unwrap());
        assert!(text_only(&table));
        let mut state = State::default();
        let fmt = DisplayFormat::default();
        let Preview::Grid(first) = state.preview(&table, fmt) else {
            panic!("missing timetable grid")
        };
        assert_eq!(first.rows.len(), 1);
        assert_eq!(first.header[1], "Height");
        let rows = first.rows.as_ptr();
        let Preview::Grid(next) = state.preview(&table, DisplayFormat { width: 80, ..fmt }) else {
            panic!("lost timetable grid")
        };
        assert_eq!(rows, next.rows.as_ptr());
    }

    #[test]
    fn oversized_rows_are_indexed_without_splitting_utf8_or_losing_text() {
        let text = format!(
            "first\n\n{}🌏{}\nlast",
            "a".repeat(LINE_BYTES - 1),
            "é".repeat(20_000)
        );
        let Preview::Lines { text, offsets, .. } = Preview::lines(text) else {
            unreachable!()
        };
        let lines = offsets
            .windows(2)
            .map(|w| &text[w[0]..w[1]])
            .collect::<Vec<_>>();
        assert_eq!(&lines[..2], &["first\n", "\n"]);
        assert_eq!(lines.last(), Some(&"last"));
        assert!(
            lines
                .iter()
                .all(|l| l.trim_end_matches('\n').len() <= LINE_BYTES)
        );
        assert_eq!(lines.concat(), text);
        assert!(text_grid(&format!("a\n_\n{text}")).is_none());
    }
}
