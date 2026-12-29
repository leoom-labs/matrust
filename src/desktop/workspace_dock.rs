//! One Workspace view, placed on the right or below the left navigation pane.
use super::*;
use crate::theme::ThemedScrollArea;
use matrust::session::WorkspaceDock;

/// Room for the list's own padding, so whole rows fit.
const LIST_SLACK: f32 = 6.;

#[path = "figure_workbench.rs"]
mod figure_workbench;

#[path = "inspector.rs"]
pub(super) mod inspector;

/// Height of the selected-value preview body.
const PREVIEW_BODY: f32 = 64.;
/// Most lines of the selected-value text; a longer value ends in "... (R x C)".
const PREVIEW_LINES: usize = 20;
/// Larger real arrays preview their leading rows and columns only.
const PREVIEW_ELEMENTS: usize = 100_000;
const PREVIEW_BLOCK_COLUMNS: usize = 50;
// A single string may carry 2 MiB. Bound both the work before formatting
// and the actual text egui will lay out, independently of the line limit.
const PREVIEW_FORMAT_ELEMENTS: usize = 10_000;
const PREVIEW_PAYLOAD_BYTES: usize = 64 * 1024;
const PREVIEW_TEXT_BYTES: usize = 4096;

/// Cached `disp` text of the selected variable.
pub(super) struct SelectedDisplay {
    value: matrust::Array,
    format: matrust::display_format::DisplayFormat,
    text: Arc<str>,
}

/// Preserve the full matrix's scale factor and column width by putting
/// its largest magnitude and a fractional value (if any) outside the
/// visible rows or columns. This shortcut cannot reproduce engineering
/// notation (width depends on every value) or enforce the full output limit.
fn leading_block(
    m: &matrust::Matrix,
    format: &matrust::display_format::DisplayFormat,
) -> Option<matrust::Matrix> {
    let (rows, cols) = (m.rows(), m.cols());
    // Each wrapped block consumes at least one heading and 'rows' lines.
    // The narrowest real cell takes six characters.
    let keep = (format.width / 6)
        .max(1)
        .saturating_mul(PREVIEW_LINES.div_ceil(rows + 1));
    let tall = rows > 2 * PREVIEW_LINES;
    let wide = cols > keep.saturating_add(2);
    if rows == 0
        || cols == 0
        || !(tall || wide)
        || format.notation == matrust::display_format::Notation::Engineering
    {
        return None;
    }
    // Worst-case numeric width, one newline per value, and room for a
    // heading per wrapped block (at most six digits per column index).
    let width = if format.long { 26 } else { 13 };
    let blocks = cols.div_ceil((format.width / width).max(1));
    if m.data().len().saturating_mul(width + 1) + 48 * (blocks + 1) > format.max_bytes {
        return None;
    }
    let (mut largest, mut fraction) = (0f64, 0f64);
    for &v in m.data().iter().filter(|v| v.is_finite()) {
        if v.abs() > largest.abs() {
            largest = v;
        }
        if v != v.trunc() {
            fraction = v;
        }
    }
    if !tall {
        // Two columns beyond the last visible block leave room even for a row vector.
        let mut block = m.data()[..rows * (keep + 2)].to_vec();
        block[rows * keep] = largest;
        block[rows * keep + 1] = fraction;
        return matrust::Matrix::from_column_vec(rows, keep + 2, block).ok();
    }
    // Tall matrices can instead hide the representatives below the visible rows.
    let cols = if wide { keep + 2 } else { cols };
    let mut block = Vec::with_capacity((PREVIEW_LINES + 2) * cols);
    for column in m.data().chunks_exact(rows).take(cols) {
        block.extend_from_slice(&column[..PREVIEW_LINES]);
        block.extend([largest, fraction]);
    }
    matrust::Matrix::from_column_vec(PREVIEW_LINES + 2, cols, block).ok()
}

/// Bound the number of formatted cells even when determining the original
/// column widths would require formatting every value. Keep column-major
/// order, integer precision and the complex single class in the sample.
fn preview_block(value: &matrust::Array) -> Option<matrust::Array> {
    use matrust::Array;
    let rows = value.rows();
    let (r, c) = (
        rows.min(PREVIEW_LINES),
        value.cols().min(PREVIEW_BLOCK_COLUMNS),
    );
    let indices = (0..c).flat_map(|j| j * rows..j * rows + r);
    let cancel = std::sync::atomic::AtomicBool::new(false);
    Some(match value {
        Array::Numeric(m) => {
            matrust::Matrix::from_column_vec(r, c, indices.map(|i| m.data()[i]).collect())
                .ok()?
                .into()
        }
        Array::Logical(m) => matrust::LogicalMatrix::from_column_vec(
            r,
            c,
            indices.map(|i| m.data()[i]).collect(),
            &cancel,
        )
        .ok()?
        .into(),
        Array::Complex(m) => matrust::ComplexMatrix::from_column_vec(
            r,
            c,
            indices.map(|i| m.data()[i]).collect(),
            &cancel,
        )
        .ok()?
        .with_single_class(m.is_single())
        .into(),
        Array::Typed(m) => m.select(r, c, &indices.collect::<Vec<_>>()).ok()?.into(),
        Array::Datetime(m) => m.select(r, c, &indices.collect::<Vec<_>>()).ok()?.into(),
        Array::Duration(m) => m.select(r, c, &indices.collect::<Vec<_>>()).ok()?.into(),
        _ => return None,
    })
}

/// Display a bounded preview in the current format. Large containers use a
/// summary, large numeric arrays use their leading rows and columns.
pub(super) fn selected_value_display(
    value: &matrust::Array,
    format: &matrust::display_format::DisplayFormat,
) -> String {
    use matrust::Array;
    if value.is_empty() {
        return matrust::display_format::empty_caption(value.dims().as_ref(), value.class());
    }
    if value.is_nd() {
        let size = value
            .dims()
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("x");
        return format!(
            "{size} {}\nN-D array: use indexing, e.g. A(:,:,1)",
            value.class()
        );
    }
    let (rows, cols) = (value.rows(), value.cols());
    let leading = match value {
        Array::Numeric(m) if value.len() <= PREVIEW_ELEMENTS && format.width <= 256 => {
            leading_block(m, format).map(Array::from)
        }
        _ => None,
    };
    let sample = leading.is_none()
        && match value {
            Array::Numeric(_) => value.len() > PREVIEW_FORMAT_ELEMENTS,
            _ => {
                value.len() > PREVIEW_LINES * PREVIEW_BLOCK_COLUMNS
                    || value.bytes() > PREVIEW_PAYLOAD_BYTES
            }
        };
    let block = if sample {
        preview_block(value)
    } else {
        leading
    };
    let source = block.as_ref().or((!sample).then_some(value));
    let text = source
        .and_then(|v| matrust::display_format::disp(v, format).ok().flatten())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match value {
            Array::Character(c) => c.preview(256),
            Array::Str(s) => s.preview(8),
            Array::Numeric(m) => m.preview(8),
            _ => format!("{rows}x{cols} {}", workspace_type_label(value)),
        });
    let end = text.floor_char_boundary(PREVIEW_TEXT_BYTES);
    let mut cut = end < text.len()
        || (sample && (block.is_some() || matches!(value, Array::Str(_) | Array::Character(_))));
    let text = &text[..end];
    let mut lines: Vec<&str> = text.lines().take(PREVIEW_LINES + 1).collect();
    if lines.len() + usize::from(cut) > PREVIEW_LINES {
        lines.truncate(PREVIEW_LINES - 1);
        cut = true;
    }
    let mut shown = lines.join("\n");
    if cut {
        if !shown.is_empty() {
            shown.push('\n');
        }
        shown.push_str(&format!("... ({rows} x {cols})"));
    }
    shown
}

impl Workspace {
    pub(super) fn workspace_on_left(&self) -> bool {
        self.layout.workspace_dock == Some(WorkspaceDock::BelowFiles)
    }
    pub(super) fn set_workspace_dock(&mut self, ctx: &egui::Context, dock: WorkspaceDock) {
        if self.file_action_pending() || self.allow_close {
            return;
        }
        let next = (dock != WorkspaceDock::Right).then_some(dock);
        if self.layout.workspace_dock == next {
            return;
        }
        self.layout.workspace_dock = next;
        self.recovery_dirty = true;
        ctx.data_mut(|data| {
            for panel in [
                "workspace",
                "workspace_variables",
                "workspace_variables_left",
                "editor_split",
            ] {
                data.remove::<egui::containers::panel::PanelState>(egui::Id::new(panel));
            }
        });
        ctx.request_repaint();
    }
    pub(super) fn workspace_position_menu(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.file_action_pending() && !self.allow_close, |ui| {
            ui.menu_button("Workspace position", |ui| {
                for (dock, label) in [
                    (WorkspaceDock::Right, "Right"),
                    (WorkspaceDock::BelowFiles, "Below Files"),
                ] {
                    if ui
                        .selectable_label(
                            self.workspace_on_left() == (dock == WorkspaceDock::BelowFiles),
                            label,
                        )
                        .clicked()
                    {
                        self.set_workspace_dock(ui.ctx(), dock);
                        ui.close();
                    }
                }
            });
        });
    }
    /// Natural height of the docked Workspace card: its header, the column
    /// row and one row per variable (at least three), plus the selected-value
    /// line. Includes the card frame.
    fn workspace_card_height(&self, ui: &egui::Ui) -> f32 {
        let ctx = ui.ctx();
        let row = workspace_tools::workspace_row_height(ui);
        let rows = self.variables.len().max(3) as f32;
        let frame = tokens::card(ctx).inner_margin(1).total_margin().sum().y;
        panels::header_height(ctx)
            + row * (1. + rows)
            + self.workspace_preview_reserve(ui)
            + frame
            + LIST_SLACK
    }
    /// Space below the list for the selected-value line and its preview.
    /// Reserved whenever variables exist, so the first click on a row does
    /// not grow the card and move the row under the pointer.
    fn workspace_preview_reserve(&self, ui: &egui::Ui) -> f32 {
        if self.variables.is_empty() {
            return 0.;
        }
        let line = ui.text_style_height(&egui::TextStyle::Body);
        let header = line.max(ui.spacing().interact_size.y);
        let spacing = ui.spacing().item_spacing.y;
        let open = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            egui::Id::new("workspace_selected_preview"),
            false,
        )
        .is_open();
        header
            + spacing
            + if open {
                2. * (line + spacing) + PREVIEW_BODY + spacing
            } else {
                0.
            }
    }
    /// Navigator (left, 240 px) and Inspector (right, 300 px) of the current
    /// mode, both on surface 2 with a 1 px pane_border towards the work area.
    pub(super) fn desktop_side_panels(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        let mode = self.mode();
        if mode == modes::Mode::Figures && self.layout.center.is_some() {
            figure_workbench::panels(self, root);
            return;
        }
        let workspace_minimum = workspace_tools::minimum_dock_width(&ctx);
        let sidebar_minimum = if self.workspace_on_left() && mode != modes::Mode::Apps {
            workspace_minimum
        } else {
            170.
        };
        let navigator = if tokens::compact(&ctx) {
            tokens::LEFT_COLUMN_COMPACT
        } else {
            tokens::LEFT_COLUMN
        };
        egui::Panel::left("workspace")
            .frame(tokens::side_pane(&ctx))
            .default_size(
                self.layout
                    .sidebar_width
                    .unwrap_or(navigator.max(sidebar_minimum)),
            )
            .min_size(sidebar_minimum)
            .max_size((ctx.content_rect().width() * 0.25).max(sidebar_minimum))
            .resizable(true)
            .show_pane(root, |ui| {
                if mode == modes::Mode::Apps {
                    self.apps_navigator(ui);
                    return;
                }
                if self.workspace_on_left() {
                    let available = ui.available_height().max(1.);
                    let natural = self.workspace_card_height(ui);
                    let row = workspace_tools::workspace_row_height(ui);
                    // Three rows at least; up to 60 % of the column, but never
                    // fewer than twelve rows when the variables need them.
                    let frame = tokens::card(&ctx).inner_margin(1).total_margin().sum().y;
                    let minimum = (panels::header_height(&ctx) + 4. * row + frame)
                        .min(available * 0.5)
                        .max(available * 0.2);
                    let twelve = panels::header_height(&ctx)
                        + 13. * row
                        + frame
                        + LIST_SLACK
                        + self.workspace_preview_reserve(ui);
                    let maximum = (available * 0.6)
                        .max(twelve)
                        .min(available * 0.75)
                        .max(minimum);
                    // Until the divider is dragged the card follows its rows.
                    let preferred = match self.layout.left_workspace_fraction {
                        Some(fraction) => (available * fraction).clamp(minimum, maximum),
                        None => natural.clamp(minimum, maximum),
                    };
                    let key = egui::Id::new("workspace_card_auto_height");
                    if self.layout.left_workspace_fraction.is_none()
                        && ctx.data(|d| d.get_temp::<f32>(key)) != Some(preferred)
                    {
                        ctx.data_mut(|d| {
                            d.insert_temp(key, preferred);
                            d.remove::<egui::containers::panel::PanelState>(egui::Id::new(
                                "workspace_variables_left",
                            ));
                        });
                    }
                    egui::Panel::bottom("workspace_variables_left")
                        .frame(tokens::side_pane(&ctx))
                        .default_size(preferred)
                        .min_size(minimum)
                        .max_size(maximum)
                        .resizable(true)
                        .show_pane(ui, |ui| {
                            ui.set_min_height(ui.available_height());
                            self.workspace_dock_contents(ui);
                        });
                    if let Some(size) = layout::resized_panel(&ctx, "workspace_variables_left") {
                        self.layout.left_workspace_fraction =
                            Some((size.y / available).clamp(0.2, 0.8));
                    }
                }
                egui::CentralPanel::default()
                    .frame(tokens::side_pane(&ctx))
                    .show(ui, |ui| self.left_navigation_contents(ui));
            });
        // Each app owns its parameter inspector; never duplicate Workspace beside it.
        if mode == modes::Mode::Apps {
            return;
        }
        if inspector::uses_sheet(self, &ctx) {
            inspector::sheet(self, root);
            return;
        }
        // The current figure previews in the Inspector of Command and Editor.
        let figure = self.figure_column();
        let compact = tokens::compact(&ctx);
        // A compact window gives a tool app the whole width.
        let workspace = (!self.workspace_on_left() || mode == modes::Mode::Apps)
            && !(compact && mode == modes::Mode::Apps);
        if !workspace && !figure {
            return;
        }
        let inspector = if compact {
            tokens::RIGHT_COLUMN_COMPACT
        } else {
            tokens::RIGHT_COLUMN
        };
        egui::Panel::right("workspace_variables")
            .frame(tokens::side_pane(&ctx))
            .default_size(
                self.layout
                    .workspace_width
                    .unwrap_or(inspector.max(workspace_minimum)),
            )
            .min_size(workspace_minimum)
            .max_size((ctx.content_rect().width() * 0.3).max(workspace_minimum))
            .resizable(true)
            .show_pane(root, |ui| {
                if !figure {
                    self.workspace_dock_contents(ui);
                    return;
                }
                if !workspace {
                    self.figure_pane(ui);
                    return;
                }
                let available = ui.available_height().max(1.);
                egui::Panel::bottom("figure_column")
                    .frame(tokens::card(&ctx))
                    .default_size((available * 0.5).max(220.))
                    .size_range(160.0..=(available * 0.7).max(160.))
                    .resizable(true)
                    .show_pane(ui, |ui| self.figure_pane(ui));
                egui::CentralPanel::default()
                    .frame(tokens::side_pane(&ctx))
                    .show(ui, |ui| self.workspace_dock_contents(ui));
            });
    }
    fn left_navigation_contents(&mut self, ui: &mut egui::Ui) {
        // Capture the finite panel edge before ScrollArea gives its child unbounded height.
        let files_bottom = ui.max_rect().bottom().min(ui.clip_rect().bottom());
        egui::ScrollArea::vertical()
            .id_salt("sidebar_all")
            .auto_shrink([false, false])
            .show_themed(ui, |ui| self.folder_browser_ui(ui, files_bottom));
    }
    fn debug_call_stack_ui(&mut self, ui: &mut egui::Ui) {
        let Some(stack) = self.debug_ui.snapshot.stack.clone() else {
            return;
        };
        panels::header(ui, "Function Call Stack", None, |_| {});
        let can_switch = self.answer.waiting() && !self.file_action_pending();
        let p = tokens::palette(ui.ctx());
        let row_height = if tokens::compact(ui.ctx()) {
            tokens::COMPACT_ROW
        } else {
            tokens::ROW
        }
        .max(ui.text_style_height(&egui::TextStyle::Body) + 4.);
        let mut clicked_frame: Option<usize> = None;
        let max_rows = stack.frames.len().clamp(1, 5) as f32;
        egui::ScrollArea::vertical()
            .id_salt("debug_call_stack")
            .auto_shrink([false, true])
            .max_height((row_height * max_rows).max(row_height))
            .show_themed(ui, |ui| {
                let item_spacing = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = 0.;
                for (idx, frame) in stack.frames.iter().enumerate() {
                    let selected = stack.selected == Some(idx);
                    let label = format!("{} (line {})", frame.name, frame.line);
                    let width = ui.available_width().max(1.);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(width, row_height),
                        if can_switch {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            can_switch,
                            selected,
                            &label,
                        )
                    });
                    if ui.is_rect_visible(rect) {
                        let fill = if selected {
                            p.accent_soft
                        } else if can_switch && response.hovered() {
                            p.canvas
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(rect, 0., fill);
                        if selected {
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(rect.min, egui::vec2(2., rect.height())),
                                0.,
                                p.accent,
                            );
                        }
                        let text_rect = rect.shrink2(egui::vec2(tokens::M, 0.));
                        let font = if selected {
                            panels::semibold_font(ui, tokens::BODY)
                        } else {
                            egui::FontId::proportional(tokens::BODY)
                        };
                        let color = if selected { p.accent_text } else { p.text };
                        let mut job = egui::text::LayoutJob::single_section(
                            label.clone(),
                            egui::TextFormat::simple(font, color),
                        );
                        job.wrap =
                            egui::text::TextWrapping::truncate_at_width(text_rect.width().max(0.));
                        job.wrap.overflow_character = Some('…');
                        let galley = ui.painter().layout_job(job);
                        let origin = egui::pos2(
                            text_rect.left(),
                            text_rect.center().y - galley.size().y * 0.5,
                        );
                        ui.painter()
                            .with_clip_rect(ui.clip_rect().intersect(text_rect))
                            .galley(origin, galley, color);
                    }
                    if can_switch && response.clicked() {
                        clicked_frame = Some(idx);
                    }
                }
                ui.spacing_mut().item_spacing.y = item_spacing;
            });
        if let Some(target_idx) = clicked_frame {
            self.select_debug_frame(target_idx);
        }
    }
    fn workspace_dock_contents(&mut self, ui: &mut egui::Ui) {
        // Resolve a finite pane before entering any ScrollArea. Its content UI
        // is deliberately unbounded and cannot be used as a height budget.
        let body = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let spacing = ui.spacing().item_spacing.y;
        ui.allocate_rect(body, egui::Sense::hover());
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(body));
            egui::ScrollArea::vertical()
                .id_salt("workspace_values_sidebar")
                // The finite body can be shorter than egui's default 64px minimum.
                .min_scrolled_height(0.)
                .max_height(body.height())
                .auto_shrink([false, false])
                .show_themed(ui, |ui| {
                    let start = ui.cursor().top();
                    if self.debug_ui.paused {
                        self.debug_call_stack_ui(ui);
                        let frame_name = self.debug_ui.paused_frame_label();
                        let title = format!("Workspace — {frame_name}");
                        let count = chrome::variable_count(self.debug_ui.snapshot.variables.len());
                        panels::header(ui, &title, Some(&count), |ui| {
                            self.workspace_header_tools(ui);
                        });
                        let remaining = body.height() - (ui.cursor().top() - start);
                        self.debug_variables_ui_bounded(ui, remaining.max(0.));
                        return;
                    }
                    let count = chrome::variable_count(self.variables.len());
                    panels::header(ui, "Workspace", Some(&count), |ui| {
                        self.workspace_header_tools(ui);
                    });
                    let preview_id = egui::Id::new("workspace_selected_preview");
                    let preview = egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        preview_id,
                        false,
                    );
                    let preview_reserve = self.workspace_preview_reserve(ui);
                    let remaining = body.height() - (ui.cursor().top() - start) - preview_reserve;
                    self.workspace_variables_ui_bounded(ui, remaining.max(0.), false);
                    if let Some((name, value)) = self.selected.clone().and_then(|name| {
                        let value = self.variables.get(&name)?.clone();
                        Some((name, value))
                    }) {
                        // The same left inset as the variable rows' text.
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: tokens::M as i8,
                                right: tokens::S as i8,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                let mut label_clicked = false;
                                let mut header = preview.show_header(ui, |ui| {
                                    label_clicked = ui
                                        .add(
                                            egui::Label::new("Selected value")
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text("Show or hide the selected variable preview")
                                        .clicked();
                                });
                                // show_header already toggles its separate arrow response.
                                // Only the custom label response needs this second route.
                                if label_clicked {
                                    header.toggle();
                                }
                                let (_, _, body) = header.body_unindented(|ui| {
                                    // Formatted only while the preview is unfolded.
                                    let object = self.object_classes.get(&name).cloned();
                                    let text = match &object {
                                        Some(class) => {
                                            workspace_tools::object_preview(&value, class).into()
                                        }
                                        None => self.selected_value_text(&value),
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&name)
                                                .strong()
                                                .color(tokens::palette(ui.ctx()).accent),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&name);
                                    ui.add(
                                        egui::Label::new(format!(
                                            "{} | {} bytes",
                                            object
                                                .as_deref()
                                                .unwrap_or(workspace_type_label(&value)),
                                            value.bytes()
                                        ))
                                        .truncate(),
                                    );
                                    // Keep the Command Window's column spacing in narrow docks.
                                    egui::ScrollArea::both()
                                        .id_salt(("matrix_preview", &name))
                                        .max_width(ui.available_width())
                                        // The horizontal scroll bar shares the 64px preview allowance.
                                        .min_scrolled_height(0.)
                                        .auto_shrink([false, true])
                                        .max_height(PREVIEW_BODY.max(spacing))
                                        .show_themed(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(RichText::new(&*text).monospace())
                                                    .wrap_mode(egui::TextWrapMode::Extend),
                                            );
                                        });
                                });
                                if body.is_none() {
                                    // Folded: release the cached array's storage.
                                    self.selected_display = None;
                                }
                            });
                    } else {
                        // Nothing to show: release the cached array's storage.
                        self.selected_display = None;
                        if !self.variables.is_empty() {
                            egui::Frame::new()
                                .inner_margin(egui::Margin {
                                    left: tokens::M as i8,
                                    right: tokens::S as i8,
                                    ..Default::default()
                                })
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new("Click a variable to preview it").weak(),
                                        )
                                        .truncate(),
                                    );
                                });
                        }
                    }
                });
        });
    }
    /// `disp` text of the selected value in the engine's current `format`,
    /// recomputed only when the value or the format changes.
    pub(super) fn selected_value_text(&mut self, value: &matrust::Array) -> Arc<str> {
        let format = self.display_format;
        if let Some(cached) = &self.selected_display
            && cached.format == format
            && cached.value.same_snapshot(value)
        {
            return cached.text.clone();
        }
        let text: Arc<str> = selected_value_display(value, &format).into();
        self.selected_display = Some(SelectedDisplay {
            value: value.clone(),
            format,
            text: text.clone(),
        });
        text
    }
    // Paused frames expose debugger metadata only. Keep the base selection for resume.
    fn workspace_action_selection(&self) -> Option<&String> {
        self.selected
            .as_ref()
            .filter(|name| !self.debug_ui.paused && self.variables.contains_key(*name))
    }

    /// Header tools of the Workspace card: the overflow menu (variable
    /// actions) and the filter, which is a "Filter" button until it is used.
    fn workspace_header_tools(&mut self, ui: &mut egui::Ui) {
        let more = panels::header_tool(ui, "More", "Workspace actions", "Workspace actions");
        let mut export = false;
        egui::Popup::menu(&more).show(|ui| {
            let selected = self.workspace_action_selection().is_some();
            let paused_hint = "Resume debugging to access the base workspace";
            if ui
                .add_enabled(selected, egui::Button::new("Inspect / edit…"))
                .on_hover_text("Inspect or edit the selected variable")
                .on_disabled_hover_text(if self.debug_ui.paused {
                    paused_hint
                } else {
                    "Select a variable in the workspace"
                })
                .clicked()
                && let Some(name) = self.workspace_action_selection().cloned()
            {
                self.inspect_variable(name);
                ui.close();
            }
            if ui
                .add_enabled(
                    selected && self.can_export_workspace_csv_from_menu(ui.ctx()),
                    egui::Button::new("Export variable CSV…"),
                )
                .on_hover_text("Export the selected real or logical variable as CSV")
                .on_disabled_hover_text(if self.debug_ui.paused {
                    paused_hint
                } else {
                    "Select a real or logical variable and finish pending file operations"
                })
                .clicked()
            {
                // Admission needs the menu closed: queue it after `show`.
                export = true;
                ui.close();
            }
        });
        if export {
            self.queue_workspace_csv(ui.ctx());
        }
        self.workspace_filter_control(ui);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use matrust::display_format::{DisplayFormat, Notation};

    #[test]
    fn preview_bounds_single_lines_and_unicode_strings() {
        let chars =
            matrust::CharacterRow::from_text(&"x".repeat(60_000), &Default::default()).unwrap();
        let text = selected_value_display(&chars.into(), &DisplayFormat::default());
        assert!(text.contains("xxx") && text.ends_with("... (1 x 60000)"));
        assert!(text.len() < PREVIEW_TEXT_BYTES);
        for n in [2_000, 300_000] {
            let string = matrust::StringArray::scalar("界".repeat(n)).unwrap();
            let text =
                selected_value_display(&matrust::Array::Str(string), &DisplayFormat::default());
            assert!(text.contains("界") && text.ends_with("... (1 x 1)"));
            assert!(text.len() <= PREVIEW_TEXT_BYTES + 32);
        }
    }

    #[test]
    fn preview_samples_large_arrays_in_column_order() {
        let mut engine = matrust::Engine::default();
        engine
            .execute("m=reshape(1:100000,50000,2); i=int32(m); z=complex(m,m); l=logical(m);")
            .unwrap();
        let vars = engine.workspace();
        for name in ["m", "i", "z", "l"] {
            let value = &vars[name];
            let block = preview_block(value).unwrap();
            assert_eq!(block.class(), value.class());
            assert_eq!((block.rows(), block.cols()), (20, 2));
            let format = DisplayFormat {
                long: true,
                notation: Notation::Engineering,
                ..Default::default()
            };
            let text = selected_value_display(value, &format);
            assert!(text.ends_with("... (50000 x 2)"));
            assert_eq!(text.lines().count(), PREVIEW_LINES);
        }
        let matrust::Array::Typed(first) = preview_block(&vars["i"]).unwrap() else {
            panic!()
        };
        assert_eq!(first.int(20), 50_001);
    }

    #[test]
    fn paused_workspace_cannot_inspect_base_selection() {
        let mut app = Workspace::with_context(egui::Context::default(), true);
        app.selected = Some("x".into());
        assert!(app.workspace_action_selection().is_none());
        app.variables
            .insert("x".into(), matrust::Matrix::scalar(7.).into());
        assert!(app.workspace_action_selection().is_some());
        app.debug_ui.paused = true;
        assert!(app.workspace_action_selection().is_none());
    }
}
