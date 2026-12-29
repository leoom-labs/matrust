//! Block Diagram library browser side panel (stage 3 c): lists
//! `matrust::blocksim::library::LIBRARY` grouped by sublibrary plus a
//! "Commonly Used" group, with case-insensitive search, keyboard navigation
//! (Ctrl+F, Up/Down, Enter), double-click to add at canvas centre, and drag
//! onto the canvas to add at the drop point.
use super::layout;
use super::panels::PaneBorder;
use super::tokens;
use crate::theme::ThemedScrollArea;
use eframe::egui::{self, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use matrust::blocksim::library::{LIBRARY, LibBlock};
use std::collections::{BTreeMap, BTreeSet};

pub const PANEL_ID: &str = "bd_library";
pub const SEARCH_ID: &str = "bd_library_search";
pub const DEFAULT_WIDTH: f32 = 224.0;
pub const MIN_WIDTH: f32 = 160.0;
pub const MAX_WIDTH: f32 = 480.0;
/// Below this tool width the panel collapses by itself so the canvas keeps
/// room (N12); it comes back when the tool is wide again.
pub const NARROW_TOOL_WIDTH: f32 = 640.0;
pub const COMMONLY_USED_TITLE: &str = "Commonly Used";

/// Action emitted by the library browser panel during a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibraryAction {
    /// Add `LIBRARY[lib_idx]` at the visible canvas centre (Enter or double-click).
    AddAtCenter(usize),
    /// Drop `LIBRARY[lib_idx]` at `screen_pos` (end of a drag from a library row).
    DropAt { lib_idx: usize, screen_pos: Pos2 },
}

/// One grouped section of library blocks (either "Commonly Used" or a sublibrary).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryGroup {
    pub title: &'static str,
    pub blocks: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    lib_idx: usize,
    press_pos: Pos2,
    current_pos: Pos2,
    dragged: bool,
}

/// State of the Block Diagram library browser side panel.
pub struct BdLibrary {
    /// Whether the side panel is visible (default open).
    pub open: bool,
    /// User-resized panel width in logical points (`None` = [`DEFAULT_WIDTH`]).
    pub width: Option<f32>,
    /// Current search text.
    pub query: String,
    /// Index of the highlighted row within the currently visible block rows.
    pub selected: usize,
    /// Expanded groups when the search query is empty.
    expanded: BTreeSet<&'static str>,
    /// Focus and select the search input on the next frame (set by Ctrl+F).
    focus_search: bool,
    /// Active drag from a library row onto the canvas.
    dragging: Option<DragState>,
    /// Scroll the highlighted row into view on the next frame.
    scroll_to_selected: bool,
    /// Last painted panel rect (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub panel_rect: Option<Rect>,
    /// Last painted screen rectangles of visible block rows `(lib_idx, rect)` (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub row_rects: Vec<(usize, Rect)>,
    /// The panel was closed because the tool got narrow (N12).
    auto_collapsed: bool,
    /// The user reopened the panel while the tool is narrow; keep it open.
    keep_open_narrow: bool,
    /// `open` as of the last width check, to tell a user reopen apart.
    was_open: bool,
}

impl Default for BdLibrary {
    fn default() -> Self {
        let mut expanded = BTreeSet::new();
        expanded.insert(COMMONLY_USED_TITLE);
        Self {
            open: true,
            width: None,
            query: String::new(),
            selected: 0,
            expanded,
            focus_search: false,
            dragging: None,
            scroll_to_selected: false,
            panel_rect: None,
            row_rects: Vec::new(),
            auto_collapsed: false,
            keep_open_narrow: false,
            was_open: true,
        }
    }
}

impl BdLibrary {
    /// Collapses the panel in a narrow tool and restores it when the tool is
    /// wide again, unless the user reopened it while narrow (N12).
    pub fn follow_tool_width(&mut self, tool_width: f32) {
        let reopened = self.open && !self.was_open;
        if tool_width < NARROW_TOOL_WIDTH {
            if reopened {
                self.auto_collapsed = false;
                self.keep_open_narrow = true;
            } else if self.open && !self.keep_open_narrow {
                self.open = false;
                self.auto_collapsed = true;
            }
        } else {
            self.keep_open_narrow = false;
            if self.auto_collapsed {
                self.open = true;
                self.auto_collapsed = false;
            }
        }
        self.was_open = self.open;
    }
}

/// Returns all library groups: "Commonly Used" first, then every sublibrary
/// from [`LIBRARY`] in alphabetical order.
pub fn all_groups() -> Vec<LibraryGroup> {
    let mut groups = Vec::new();
    let commonly_used: Vec<usize> = LIBRARY
        .iter()
        .enumerate()
        .filter(|(_, b)| b.commonly_used)
        .map(|(i, _)| i)
        .collect();
    if !commonly_used.is_empty() {
        groups.push(LibraryGroup {
            title: COMMONLY_USED_TITLE,
            blocks: commonly_used,
        });
    }
    let mut by_sub: BTreeMap<&'static str, Vec<usize>> = BTreeMap::new();
    for (i, b) in LIBRARY.iter().enumerate() {
        for &sub in b.sublibraries {
            by_sub.entry(sub).or_default().push(i);
        }
    }
    for (title, blocks) in by_sub {
        groups.push(LibraryGroup { title, blocks });
    }
    groups
}

/// Whether `block` matches a lowercase search query across `name`,
/// `sublibraries`, `block_type` and `mask_type`.
#[cfg(test)]
pub fn block_matches_query(block: &LibBlock, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    block.name.to_ascii_lowercase().contains(query_lower)
        || block.block_type.to_ascii_lowercase().contains(query_lower)
        || block.mask_type.to_ascii_lowercase().contains(query_lower)
        || block
            .sublibraries
            .iter()
            .any(|s| s.to_ascii_lowercase().contains(query_lower))
}

/// Groups matching `query` (case-insensitive over name, sublibrary, block_type
/// and mask_type). When `query` is blank, returns [`all_groups`]; otherwise
/// returns non-empty sublibrary groups containing matching blocks.
pub fn filtered_groups(query: &str) -> Vec<LibraryGroup> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return all_groups();
    }
    let mut by_sub: BTreeMap<&'static str, Vec<usize>> = BTreeMap::new();
    for (i, b) in LIBRARY.iter().enumerate() {
        let block_hit = b.name.to_ascii_lowercase().contains(&q)
            || b.block_type.to_ascii_lowercase().contains(&q)
            || b.mask_type.to_ascii_lowercase().contains(&q);
        for &sub in b.sublibraries {
            if block_hit || sub.to_ascii_lowercase().contains(&q) {
                by_sub.entry(sub).or_default().push(i);
            }
        }
    }
    // The block somebody types the name of comes first: whole names, then
    // beginnings, then names with the text somewhere, then all other matches.
    let rank = |i: usize| {
        let name = LIBRARY[i].name.to_ascii_lowercase();
        match name.find(&q) {
            Some(0) if name.len() == q.len() => 0,
            Some(0) => 1,
            Some(_) => 2,
            None => 3,
        }
    };
    let mut groups: Vec<LibraryGroup> = by_sub
        .into_iter()
        .map(|(title, mut blocks)| {
            blocks.sort_by_key(|&i| rank(i));
            LibraryGroup { title, blocks }
        })
        .collect();
    groups.sort_by_key(|g| g.blocks.iter().map(|&i| rank(i)).min());
    groups
}

impl BdLibrary {
    /// Opens the panel (if hidden) and focuses its search box on the next frame.
    pub fn focus_search(&mut self) {
        self.open = true;
        self.focus_search = true;
    }

    /// Cancels any in-progress library drag.
    pub fn clear_drag(&mut self) {
        self.dragging = None;
    }

    /// Flattened `LIBRARY` indices of the rows currently visible under the
    /// active search filter and group expansion state.
    #[cfg(test)]
    pub fn visible_blocks(&self) -> Vec<usize> {
        let searching = !self.query.trim().is_empty();
        let groups = filtered_groups(&self.query);
        let mut visible = Vec::new();
        for g in &groups {
            if searching || self.expanded.contains(g.title) {
                visible.extend_from_slice(&g.blocks);
            }
        }
        visible
    }

    /// Currently highlighted `LIBRARY` index, if any row is visible.
    #[cfg(test)]
    pub fn highlighted_block(&self) -> Option<usize> {
        let visible = self.visible_blocks();
        visible.get(self.selected).copied()
    }

    /// Renders the library browser as a resizable left panel inside `ui`.
    /// Returns an action when the user double-clicks a row, presses Enter on
    /// the highlighted row, or drops a dragged row.
    pub fn ui(&mut self, ui: &mut egui::Ui, allow_keys: bool) -> Option<LibraryAction> {
        self.follow_tool_width(ui.available_width());
        if !self.open {
            self.panel_rect = None;
            self.row_rects.clear();
            self.dragging = None;
            return None;
        }
        let ctx = ui.ctx().clone();
        let p = tokens::palette(&ctx);
        let avail_w = ui.available_width();
        let max_w = (avail_w * 0.5).clamp(MIN_WIDTH, MAX_WIDTH);
        let default_w = self.width.unwrap_or(DEFAULT_WIDTH).clamp(MIN_WIDTH, max_w);

        let mut action: Option<LibraryAction> = None;
        let panel_resp = egui::Panel::left(PANEL_ID)
            .default_size(default_w)
            .size_range(MIN_WIDTH..=max_w)
            .resizable(true)
            .frame(tokens::side_pane(&ctx).inner_margin(egui::Margin::same(tokens::S as i8)))
            .show_pane(ui, |ui| {
                self.panel_contents(ui, p, allow_keys, &mut action);
            });
        self.panel_rect = egui::containers::panel::PanelState::load(&ctx, egui::Id::new(PANEL_ID))
            .map(|s| s.outer_rect)
            .or(Some(panel_resp.response.rect));

        if let Some(size) = layout::resized_panel(&ctx, PANEL_ID) {
            self.width = Some(size.x.clamp(MIN_WIDTH, MAX_WIDTH));
        }

        // Advance and complete an active drag across panel and canvas bounds.
        if let Some(mut drag) = self.dragging {
            let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
            let down = ui.input(|i| i.pointer.primary_down());
            let released = ui.input(|i| i.pointer.primary_released());
            let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if let Some(cur) = pointer {
                drag.current_pos = cur;
                if (cur - drag.press_pos).length() >= 4.0 {
                    drag.dragged = true;
                }
            }
            if escaped {
                self.dragging = None;
            } else if released {
                self.dragging = None;
                if drag.dragged && action.is_none() {
                    action = Some(LibraryAction::DropAt {
                        lib_idx: drag.lib_idx,
                        screen_pos: drag.current_pos,
                    });
                }
            } else if down {
                if drag.dragged {
                    paint_drag_ghost(&ctx, p, LIBRARY[drag.lib_idx].name, drag.current_pos);
                }
                self.dragging = Some(drag);
            } else {
                self.dragging = None;
            }
        }

        action
    }

    fn panel_contents(
        &mut self,
        ui: &mut egui::Ui,
        p: &tokens::Palette,
        allow_keys: bool,
        action: &mut Option<LibraryAction>,
    ) {
        self.row_rects.clear();
        let search_id = egui::Id::new(SEARCH_ID);
        let search_focused = ui.memory(|m| m.has_focus(search_id));
        // Library keys act only while its search box has focus: with no focus,
        // Enter belongs to the canvas (opens Block Parameters for the selection).
        let nav_active = allow_keys && search_focused;

        // Capture Up/Down before TextEdit so arrow keys move the library
        // highlight instead of being eaten by the single-line input.
        let mut arrow_delta: isize = 0;
        let mut enter_pressed = false;
        if nav_active {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                arrow_delta += 1;
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                arrow_delta -= 1;
            }
            enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
        }

        // Header row (shows filtered unique match count while searching).
        let header_count = {
            let searching_now = !self.query.trim().is_empty();
            if searching_now {
                let matched: BTreeSet<usize> = filtered_groups(&self.query)
                    .into_iter()
                    .flat_map(|g| g.blocks)
                    .collect();
                format!("{} / {}", matched.len(), LIBRARY.len())
            } else {
                format!("{}", LIBRARY.len())
            }
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("LIBRARY")
                    .font(super::panels::caption_semibold(ui))
                    .color(p.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(&header_count)
                        .size(tokens::CAPTION)
                        .color(p.text_muted),
                );
            });
        });
        ui.add_space(tokens::XS);

        // Search box row.
        let mut clear_query = false;
        let search_resp = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = tokens::XS;
                let has_query = !self.query.is_empty();
                let clear_w = if has_query { 20.0 } else { 0.0 };
                let input_w = (ui.available_width() - clear_w).max(40.0);
                let resp = ui.add(tokens::input(
                    egui::TextEdit::singleline(&mut self.query)
                        .id(search_id)
                        .hint_text("Search blocks (Ctrl+F)")
                        .desired_width(input_w),
                ));
                if has_query
                    && ui
                        .add(
                            egui::Button::new(RichText::new("\u{d7}").color(p.text_muted))
                                .frame(false),
                        )
                        .on_hover_text("Clear search")
                        .clicked()
                {
                    clear_query = true;
                }
                resp
            })
            .inner;

        if clear_query {
            self.query.clear();
            self.selected = 0;
            self.scroll_to_selected = true;
        }
        if self.focus_search {
            search_resp.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), search_id) {
                let len = self.query.chars().count();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(len),
                    )));
                state.store(ui.ctx(), search_id);
            }
            self.focus_search = false;
        }
        if search_resp.changed() {
            self.selected = 0;
            self.scroll_to_selected = true;
        }

        ui.add_space(tokens::S);

        // Recompute groups and flattened visible list after any query change.
        let searching = !self.query.trim().is_empty();
        let groups = filtered_groups(&self.query);
        let mut visible = Vec::new();
        for g in &groups {
            if searching || self.expanded.contains(g.title) {
                visible.extend_from_slice(&g.blocks);
            }
        }
        if visible.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(visible.len() - 1);
            if arrow_delta != 0 {
                self.selected = (self.selected as isize + arrow_delta)
                    .clamp(0, visible.len() as isize - 1) as usize;
                self.scroll_to_selected = true;
            }
        }
        if nav_active && enter_pressed {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if let Some(&lib_idx) = visible.get(self.selected) {
                *action = Some(LibraryAction::AddAtCenter(lib_idx));
            }
        }

        // Scrollable block list; disable drag-scrolling so dragging a block
        // row onto the canvas is never stolen by the scroll container.
        let scroll_to_selected = std::mem::take(&mut self.scroll_to_selected);
        egui::ScrollArea::vertical()
            .id_salt("bd_library_scroll")
            .auto_shrink([false, false])
            .scroll_source(
                egui::scroll_area::ScrollSource::MOUSE_WHEEL
                    | egui::scroll_area::ScrollSource::SCROLL_BAR,
            )
            .show_themed(ui, |ui| {
                if groups.is_empty() {
                    ui.label(RichText::new("No blocks match").color(p.text_muted));
                    return;
                }
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut flat_idx = 0usize;
                for group in &groups {
                    let is_open = searching || self.expanded.contains(group.title);
                    if searching {
                        group_header_static(ui, p, group.title, group.blocks.len());
                    } else if group_header_toggle(ui, p, group.title, group.blocks.len(), is_open) {
                        if is_open {
                            self.expanded.remove(group.title);
                        } else {
                            self.expanded.insert(group.title);
                        }
                    }
                    if !is_open {
                        continue;
                    }
                    for &lib_idx in &group.blocks {
                        let b = &LIBRARY[lib_idx];
                        let highlighted = flat_idx == self.selected;
                        let resp = block_row(ui, p, b, highlighted);
                        self.row_rects.push((lib_idx, resp.rect));
                        if highlighted && scroll_to_selected {
                            resp.scroll_to_me(Some(egui::Align::Center));
                        }
                        if resp.double_clicked() {
                            self.selected = flat_idx;
                            *action = Some(LibraryAction::AddAtCenter(lib_idx));
                        } else if resp.clicked() {
                            self.selected = flat_idx;
                        }
                        if resp.is_pointer_button_down_on()
                            && ui.input(|i| i.pointer.primary_pressed())
                        {
                            let pos = ui
                                .input(|i| {
                                    i.pointer
                                        .press_origin()
                                        .or_else(|| i.pointer.interact_pos())
                                        .or_else(|| i.pointer.latest_pos())
                                })
                                .unwrap_or(resp.rect.center());
                            self.selected = flat_idx;
                            self.dragging = Some(DragState {
                                lib_idx,
                                press_pos: pos,
                                current_pos: pos,
                                dragged: false,
                            });
                        }
                        flat_idx += 1;
                    }
                    ui.add_space(tokens::XS);
                }
            });
    }
}

fn group_header_static(ui: &mut egui::Ui, p: &tokens::Palette, title: &str, count: usize) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .size(tokens::CAPTION)
                .color(p.text_muted)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{count}"))
                    .size(tokens::CAPTION)
                    .color(p.text_muted),
            );
        });
    });
}

fn group_header_toggle(
    ui: &mut egui::Ui,
    p: &tokens::Palette,
    title: &str,
    count: usize,
    is_open: bool,
) -> bool {
    let width = ui.available_width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, tokens::ROW), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, tokens::CONTROL_RADIUS as f32, p.surface);
    }
    // Paint a geometric chevron triangle directly so it never depends on
    // font coverage for Unicode triangle glyphs (U+25B8 / U+25BE).
    let cx = rect.left() + tokens::XS + 4.0;
    let cy = rect.center().y;
    let r = 3.5;
    let tri = if is_open {
        vec![
            Pos2::new(cx - r, cy - r * 0.55),
            Pos2::new(cx + r, cy - r * 0.55),
            Pos2::new(cx, cy + r * 0.75),
        ]
    } else {
        vec![
            Pos2::new(cx - r * 0.55, cy - r),
            Pos2::new(cx + r * 0.75, cy),
            Pos2::new(cx - r * 0.55, cy + r),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(tri, p.text_muted, Stroke::NONE));

    let font = egui::FontId::proportional(tokens::CAPTION);
    ui.painter().text(
        Pos2::new(rect.left() + tokens::XS + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font.clone(),
        p.text,
    );
    ui.painter().text(
        Pos2::new(rect.right() - tokens::XS, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{count}"),
        font,
        p.text_muted,
    );
    resp.clicked()
}

fn block_row(
    ui: &mut egui::Ui,
    p: &tokens::Palette,
    block: &LibBlock,
    highlighted: bool,
) -> egui::Response {
    let width = ui.available_width().max(1.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(width, tokens::ROW), Sense::click_and_drag());
    if highlighted {
        ui.painter()
            .rect_filled(rect, tokens::CONTROL_RADIUS as f32, p.accent_soft);
        let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
        ui.painter().rect_filled(bar, 1.0, p.accent);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, tokens::CONTROL_RADIUS as f32, p.surface);
    }
    let text_x = rect.left() + tokens::S + tokens::XS;
    let avail_text = (rect.right() - text_x - tokens::XS).max(1.0);
    let mut job = egui::text::LayoutJob::single_section(
        block.name.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(tokens::BODY), p.text),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(avail_text);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        p.text,
    );
    resp.on_hover_text(block.path())
}

fn paint_drag_ghost(ctx: &egui::Context, p: &tokens::Palette, name: &str, pos: Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("bd_library_drag_ghost"),
    ));
    let galley = painter.layout_no_wrap(
        name.to_string(),
        egui::FontId::proportional(tokens::BODY),
        p.text,
    );
    let size = galley.size() + Vec2::new(tokens::L, tokens::S);
    let rect = Rect::from_center_size(pos, size);
    painter.rect(
        rect,
        tokens::CONTROL_RADIUS as f32,
        p.surface,
        Stroke::new(1.5, p.accent),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() * 0.5, galley, p.text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd_edit;
    use crate::bd_view::BdView;
    use matrust::BlocksimExt;
    use matrust::Engine;

    fn engine(script: &str) -> Engine {
        let mut e = Engine::default();
        e.execute(script)
            .unwrap_or_else(|err| panic!("{script}: {err}"));
        e
    }

    fn view_of(e: &mut Engine, m: &str) -> BdView {
        let mut v = BdView::default();
        v.open = true;
        v.show_model(m);
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        v
    }

    fn frame_at(
        ctx: &egui::Context,
        v: &mut BdView,
        events: Vec<egui::Event>,
        size: Vec2,
        time: Option<f64>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                time,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        )
    }

    fn frame(
        ctx: &egui::Context,
        v: &mut BdView,
        events: Vec<egui::Event>,
        size: Vec2,
    ) -> egui::FullOutput {
        frame_at(ctx, v, events, size, None)
    }

    fn drain_edits(e: &mut Engine, v: &mut BdView) -> usize {
        let mut ran = 0;
        while let Some((model, stmts)) = v.take_pending_edit() {
            let before = e.blocksim_snapshot(None, 0).models;
            let mut err = None;
            for s in &stmts {
                if let Err(msg) = e.execute(s) {
                    err = Some(msg);
                    break;
                }
            }
            let rev = e.blocksim_snapshot(None, 0).revision;
            let res = match err {
                Some(msg) => Err(msg),
                None => {
                    let mut snap = e.blocksim_snapshot(Some(&model), 0);
                    if snap.diagram.is_none()
                        && let Some(renamed) =
                            snap.models.iter().find(|n| !before.contains(n)).cloned()
                    {
                        snap = e.blocksim_snapshot(Some(&renamed), 0);
                    }
                    Ok(snap)
                }
            };
            v.receive_edit(res, rev);
            ran += 1;
        }
        ran
    }

    fn pointer_btn(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn double_click_at(ctx: &egui::Context, v: &mut BdView, size: Vec2, pos: Pos2, t0: f64) {
        frame_at(ctx, v, vec![egui::Event::PointerMoved(pos)], size, Some(t0));
        frame_at(
            ctx,
            v,
            vec![pointer_btn(pos, true), pointer_btn(pos, false)],
            size,
            Some(t0 + 0.02),
        );
        frame_at(
            ctx,
            v,
            vec![pointer_btn(pos, true), pointer_btn(pos, false)],
            size,
            Some(t0 + 0.05),
        );
    }

    fn double_click(ctx: &egui::Context, v: &mut BdView, size: Vec2, pos: Pos2) {
        frame(ctx, v, vec![egui::Event::PointerMoved(pos)], size);
        frame(
            ctx,
            v,
            vec![pointer_btn(pos, true), pointer_btn(pos, false)],
            size,
        );
        frame(
            ctx,
            v,
            vec![pointer_btn(pos, true), pointer_btn(pos, false)],
            size,
        );
    }

    fn row_center_for(v: &BdView, block_name: &str) -> Pos2 {
        v.library
            .row_rects
            .iter()
            .find(|&&(idx, _)| LIBRARY[idx].name == block_name)
            .map(|&(_, r)| r.center())
            .unwrap_or_else(|| panic!("row for '{block_name}' not painted"))
    }

    fn get_position(e: &mut Engine, path: &str) -> [f64; 4] {
        e.execute(&format!(
            "pos = get_param({}, 'Position');",
            bd_edit::matlab_char(path)
        ))
        .unwrap_or_else(|err| panic!("get_param('{path}','Position'): {err}"));
        match e.workspace().get("pos").unwrap() {
            matrust::Array::Numeric(m) => {
                let d = m.data();
                assert_eq!(d.len(), 4);
                [d[0], d[1], d[2], d[3]]
            }
            other => panic!("expected numeric Position, got {other:?}"),
        }
    }

    #[test]
    fn bd_c_commonly_used_group_non_empty() {
        let groups = all_groups();
        assert!(!groups.is_empty());
        assert_eq!(groups[0].title, COMMONLY_USED_TITLE);
        assert!(
            !groups[0].blocks.is_empty(),
            "Commonly Used group must be non-empty"
        );
        let expected_common: Vec<usize> = LIBRARY
            .iter()
            .enumerate()
            .filter(|(_, b)| b.commonly_used)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(groups[0].blocks, expected_common);
        let names: Vec<&str> = groups[0].blocks.iter().map(|&i| LIBRARY[i].name).collect();
        for want in ["Constant", "Gain", "Sum", "Integrator", "Scope"] {
            assert!(names.contains(&want), "{want} missing from Commonly Used");
        }
        // Every block in LIBRARY must appear in at least one sublibrary group.
        for (i, b) in LIBRARY.iter().enumerate() {
            assert!(
                groups[1..].iter().any(|g| g.blocks.contains(&i)),
                "LIBRARY[{i}] ({}) missing from sublibrary groups",
                b.name
            );
        }
    }

    #[test]
    fn bd_c_search_filters_name_sublibrary_type_mask_and_no_match() {
        // Case-insensitive name filter.
        let by_name = filtered_groups("gAiN");
        let name_hits: Vec<&str> = by_name
            .iter()
            .flat_map(|g| g.blocks.iter().map(|&i| LIBRARY[i].name))
            .collect();
        assert!(name_hits.contains(&"Gain"), "{name_hits:?}");
        assert!(
            by_name.iter().all(|g| {
                g.blocks
                    .iter()
                    .all(|&i| block_matches_query(&LIBRARY[i], "gain"))
            }),
            "every match must satisfy block_matches_query"
        );

        // Case-insensitive sublibrary filter.
        let by_sub = filtered_groups("SOURCES");
        assert_eq!(by_sub.len(), 1, "only Sources sublibrary should match");
        assert_eq!(by_sub[0].title, "Sources");
        let sub_names: Vec<&str> = by_sub[0].blocks.iter().map(|&i| LIBRARY[i].name).collect();
        assert!(sub_names.contains(&"Constant") && sub_names.contains(&"Step"));

        // Case-insensitive block_type filter (Transfer Fcn has block_type "TransferFcn").
        let by_type = filtered_groups("transferfcn");
        let type_hits: Vec<&str> = by_type
            .iter()
            .flat_map(|g| g.blocks.iter().map(|&i| LIBRARY[i].name))
            .collect();
        assert!(type_hits.contains(&"Transfer Fcn"), "{type_hits:?}");

        // Case-insensitive mask_type filter ("PID 1dof").
        let by_mask = filtered_groups("pid 1dof");
        let mask_hits: Vec<&str> = by_mask
            .iter()
            .flat_map(|g| g.blocks.iter().map(|&i| LIBRARY[i].name))
            .collect();
        assert!(mask_hits.contains(&"PID Controller"), "{mask_hits:?}");
        assert!(
            mask_hits.contains(&"Discrete PID Controller"),
            "{mask_hits:?}"
        );

        // Empty result shows one plain "No blocks match" line in UI.
        assert!(filtered_groups("zzz_no_such_block_999").is_empty());
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        v.library.query = "zzz_no_such_block_999".into();
        let ctx = egui::Context::default();
        let out = frame(&ctx, &mut v, vec![], Vec2::new(900., 600.));
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts
                .iter()
                .filter(|t| t.as_str() == "No blocks match")
                .count(),
            1,
            "expected one 'No blocks match' line in {texts:?}"
        );
    }

    #[test]
    fn bd_c_click_adds_at_centre_and_selects() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 640.);
        frame(&ctx, &mut v, vec![], size);
        // Set a non-default zoom and pan so we verify the visible canvas centre is used.
        v.camera.zoom = 1.5;
        v.camera.offset = Vec2::new(-60., 40.);
        frame(&ctx, &mut v, vec![], size);

        let rect = v.canvas_rect.unwrap();
        let expected_center = v.camera.to_model(rect.min, rect.center());
        let expected_pos = bd_edit::snapped_position_at(expected_center);

        let row_pos = row_center_for(&v, "Gain");
        double_click(&ctx, &mut v, size, row_pos);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let pos = get_position(&mut e, "m/Gain");
        assert_eq!(pos, expected_pos);
        assert!(pos.iter().all(|c| c % bd_edit::GRID == 0.));
        assert_eq!(
            v.selected_block_names(),
            ["Gain"],
            "newly added block must be selected"
        );
    }

    #[test]
    fn bd_c_drag_adds_block_at_drop() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 640.);
        frame(&ctx, &mut v, vec![], size);
        // Non-trivial zoom and pan to verify drop transforms through current camera.
        v.camera.zoom = 1.25;
        v.camera.offset = Vec2::new(36., -28.);
        frame(&ctx, &mut v, vec![], size);

        let rect = v.canvas_rect.unwrap();
        let from = row_center_for(&v, "Gain");
        let drop_screen = Pos2::new(
            rect.left() + rect.width() * 0.72,
            rect.top() + rect.height() * 0.35,
        );
        assert!(rect.contains(drop_screen));
        let drop_model = v.camera.to_model(rect.min, drop_screen);
        let expected_pos = bd_edit::snapped_position_at(drop_model);

        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(from)], size);
        frame(&ctx, &mut v, vec![pointer_btn(from, true)], size);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(drop_screen)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(drop_screen, false)], size);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let pos = get_position(&mut e, "m/Gain");
        assert_eq!(
            pos, expected_pos,
            "get_param Position must match the grid-snapped drop point"
        );
        let center_x = (pos[0] + pos[2]) * 0.5;
        let center_y = (pos[1] + pos[3]) * 0.5;
        assert!((center_x - drop_model[0]).abs() <= bd_edit::GRID * 0.5);
        assert!((center_y - drop_model[1]).abs() <= bd_edit::GRID * 0.5);
        assert_eq!(v.selected_block_names(), ["Gain"]);

        // Dropping outside the canvas (back inside the library panel) adds nothing.
        let panel_rect = v.library.panel_rect.unwrap();
        let outside_drop = Pos2::new(panel_rect.center().x, panel_rect.bottom() - 20.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(from)], size);
        frame(&ctx, &mut v, vec![pointer_btn(from, true)], size);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(outside_drop)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(outside_drop, false)], size);
        assert_eq!(drain_edits(&mut e, &mut v), 0);
        assert_eq!(v.diagram.as_ref().unwrap().blocks.len(), 1);
    }

    #[test]
    fn bd_c_unique_names_on_repeated_adds() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let gain_row = row_center_for(&v, "Gain");
        let mut t = 1.0;
        for expected in ["Gain", "Gain1", "Gain2"] {
            double_click_at(&ctx, &mut v, size, gain_row, t);
            t += 1.0;
            assert_eq!(drain_edits(&mut e, &mut v), 1);
            assert_eq!(v.selected_block_names(), [expected]);
            assert!(
                v.diagram.as_ref().unwrap().block_index(expected).is_some(),
                "{expected} must exist in diagram"
            );
        }

        // Blocks ending in a digit (like In1) increment the suffix (In1, In2).
        let in_row = row_center_for(&v, "In1");
        for expected in ["In1", "In2"] {
            double_click_at(&ctx, &mut v, size, in_row, t);
            t += 1.0;
            assert_eq!(drain_edits(&mut e, &mut v), 1);
            assert_eq!(v.selected_block_names(), [expected]);
        }
    }

    #[test]
    fn bd_c_add_inside_opened_subsystem() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub','Position',[100 100 180 150]);",
        );
        let mut v = view_of(&mut e, "m");
        let sub = v.diagram.as_ref().unwrap().block_index("Sub").unwrap();
        assert!(v.enter(sub));
        assert_eq!(v.parent(), "Sub");

        let ctx = egui::Context::default();
        let size = Vec2::new(960., 640.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // 1. Add by double-click inside Sub.
        let gain_row = row_center_for(&v, "Gain");
        double_click(&ctx, &mut v, size, gain_row);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert!(d.block_in("Sub", "Gain").is_some(), "Gain added in Sub");
        assert!(d.block_in("", "Gain").is_none(), "not added at root");
        assert_eq!(v.selected_block_names(), ["Gain"]);

        // 2. Add by drag inside Sub.
        let const_row = row_center_for(&v, "Constant");
        let rect = v.canvas_rect.unwrap();
        let drop_screen = rect.center() + Vec2::new(80., 50.);
        let expected_pos = bd_edit::snapped_position_at(v.camera.to_model(rect.min, drop_screen));
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(const_row)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(const_row, true)], size);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(drop_screen)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(drop_screen, false)], size);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let pos = get_position(&mut e, "m/Sub/Constant");
        assert_eq!(pos, expected_pos);
        assert!(
            v.diagram
                .as_ref()
                .unwrap()
                .block_in("", "Constant")
                .is_none()
        );
        assert_eq!(v.selected_block_names(), ["Constant"]);
    }

    #[test]
    fn bd_c_undo_removes_added_block() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Add by double-click, then undo with Ctrl+Z.
        let gain_row = row_center_for(&v, "Gain");
        double_click(&ctx, &mut v, size, gain_row);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("Gain").is_some());

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(
            v.diagram.as_ref().unwrap().block_index("Gain").is_none(),
            "Ctrl+Z removed clicked block"
        );
        assert!(
            e.execute("get_param('m/Gain','BlockType');").is_err(),
            "block must be gone from engine too"
        );

        // Add by drag, then undo with Ctrl+Z.
        let const_row = row_center_for(&v, "Constant");
        let drop_screen = v.canvas_rect.unwrap().center() + Vec2::new(40., -20.);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(const_row)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(const_row, true)], size);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(drop_screen)],
            size,
        );
        frame(&ctx, &mut v, vec![pointer_btn(drop_screen, false)], size);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(
            v.diagram
                .as_ref()
                .unwrap()
                .block_index("Constant")
                .is_some()
        );

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(
            v.diagram
                .as_ref()
                .unwrap()
                .block_index("Constant")
                .is_none(),
            "Ctrl+Z removed dragged block"
        );
    }

    #[test]
    fn bd_c_enter_and_keyboard_navigation_adds_highlighted() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        // Start with library panel closed; Ctrl+F should open it and focus search.
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 640.);
        frame(&ctx, &mut v, vec![], size);
        assert!(!v.library.open);

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::F, egui::Modifiers::CTRL)],
            size,
        );
        frame(&ctx, &mut v, vec![], size);
        assert!(v.library.open, "Ctrl+F opens the library panel");
        assert!(
            ctx.memory(|m| m.has_focus(egui::Id::new(SEARCH_ID))),
            "Ctrl+F focuses the library search box"
        );

        // Type "Sources" into search, then navigate with Down / Down / Up.
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::Text("Sources".into())],
            size,
        );
        assert_eq!(v.library.query, "Sources");
        let visible = v.library.visible_blocks();
        assert!(visible.len() >= 3);
        assert_eq!(v.library.selected, 0);

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(v.library.selected, 1);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(v.library.selected, 2);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::ArrowUp, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(v.library.selected, 1);

        let expected_name = LIBRARY[v.library.highlighted_block().unwrap()].name;
        let rect = v.canvas_rect.unwrap();
        let expected_pos = bd_edit::snapped_position_at(v.camera.to_model(rect.min, rect.center()));

        // Press Enter -> adds the highlighted row at canvas centre and selects it.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.as_ref().unwrap();
        assert!(
            d.block_index(expected_name).is_some(),
            "Enter must add highlighted block '{expected_name}'"
        );
        assert_eq!(
            get_position(&mut e, &format!("m/{expected_name}")),
            expected_pos
        );
        assert_eq!(v.selected_block_names(), [expected_name]);
    }

    #[test]
    fn bd_c_toolbar_toggles_library_panel() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        let out = frame(&ctx, &mut v, vec![], size);
        assert!(v.library.open, "library panel defaults to open");
        assert!(v.library.panel_rect.is_some());
        let open_canvas_w = v.canvas_rect.unwrap().width();

        // Click the "Library" toolbar toggle button (topmost occurrence of "Library").
        let btn_pos = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Library" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .expect("Library toolbar toggle drawn");

        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(btn_pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(btn_pos, true), pointer_btn(btn_pos, false)],
            size,
        );
        frame(&ctx, &mut v, vec![], size);
        assert!(!v.library.open, "clicking toggle closes library panel");
        assert!(v.library.panel_rect.is_none());
        let closed_canvas_w = v.canvas_rect.unwrap().width();
        assert!(
            closed_canvas_w > open_canvas_w + 120.,
            "closing library expands canvas: {open_canvas_w} -> {closed_canvas_w}"
        );

        // Clicking again reopens the panel.
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(btn_pos)], size);
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(btn_pos, true), pointer_btn(btn_pos, false)],
            size,
        );
        frame(&ctx, &mut v, vec![], size);
        assert!(v.library.open);
        assert!(v.library.panel_rect.is_some());
    }

    #[test]
    fn bd_u1_m5_n7_library_painted_chevrons_and_filtered_count() {
        let mut e = engine("new_system('m');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 1000.);
        let out = frame(&ctx, &mut v, vec![], size);
        let panel = v.library.panel_rect.expect("library panel rect");

        // M5: no U+25B8 / U+25BE triangle glyphs in text; chevrons are painted polygons.
        let mut has_missing_glyph = false;
        let mut triangle_meshes = 0usize;
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Text(t) => {
                    let txt = t.galley.text();
                    if txt.contains('\u{25b8}') || txt.contains('\u{25be}') {
                        has_missing_glyph = true;
                    }
                }
                egui::Shape::Path(path)
                    if path.points.len() == 3 && path.closed && panel.contains(path.points[0]) =>
                {
                    triangle_meshes += 1;
                }
                _ => {}
            }
        }
        assert!(
            !has_missing_glyph,
            "library group headers must not use missing U+25B8/U+25BE text glyphs"
        );
        assert!(
            triangle_meshes >= 2,
            "expected painted chevron triangles inside library panel, found {triangle_meshes}"
        );

        // N7: header count shows total when unfiltered, and filtered count when searching.
        let total_str = format!("{}", LIBRARY.len());
        let texts_unfiltered: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if panel.contains(t.visual_bounding_rect().center()) => {
                    Some(t.galley.text().to_string())
                }
                _ => None,
            })
            .collect();
        assert!(
            texts_unfiltered.iter().any(|t| t == &total_str),
            "unfiltered library header should show total {total_str}: {texts_unfiltered:?}"
        );

        v.library.query = "integ".into();
        let out_filtered = frame(&ctx, &mut v, vec![], size);
        let expected_unique: BTreeSet<usize> = filtered_groups("integ")
            .into_iter()
            .flat_map(|g| g.blocks)
            .collect();
        let expected_label = format!("{} / {}", expected_unique.len(), LIBRARY.len());
        let texts_filtered: Vec<String> = out_filtered
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if panel.contains(t.visual_bounding_rect().center()) => {
                    Some(t.galley.text().to_string())
                }
                _ => None,
            })
            .collect();
        assert!(
            texts_filtered.iter().any(|t| t == &expected_label),
            "filtered library header must show '{expected_label}', got: {texts_filtered:?}"
        );
    }
}

#[cfg(test)]
mod narrow_tests {
    use super::*;

    #[test]
    fn n12_library_collapses_in_a_narrow_tool_and_returns_when_wide() {
        let mut lib = BdLibrary::default();
        lib.follow_tool_width(500.0);
        assert!(!lib.open, "500 px tool collapses the library");
        lib.follow_tool_width(1200.0);
        assert!(lib.open, "wide tool brings it back");
        lib.follow_tool_width(500.0);
        lib.open = true; // user reopens it while narrow
        lib.follow_tool_width(500.0);
        lib.follow_tool_width(480.0);
        assert!(lib.open, "a reopened library stays open while narrow");
        lib.open = false; // user closes it while wide
        lib.follow_tool_width(1200.0);
        assert!(!lib.open, "a library the user closed stays closed");
        lib.follow_tool_width(500.0);
        lib.open = true; // and opens it again in a narrow tool
        lib.follow_tool_width(500.0);
        assert!(lib.open, "an explicit open in a narrow tool is kept");
    }
}
