//! Interactive blocks in the Block Diagram desktop tool (stage 3 g):
//! - Slider Gain: double-click opens a compact slider window (Low..High slider,
//!   numeric Gain field, Low/High range editors).
//! - Manual Switch: double-click toggles `sw` (`'1'` top / `'0'` bottom) and
//!   the canvas glyph shows which input passes.
//!
//! When a simulation is live, parameter changes go directly through `Live`'s
//! pending tune queue (and are written back to the Diagram when the run ends);
//! when stopped, changes go through undoable b2 `set_param` edit jobs.
use super::bd_edit::{EditPlan, matlab_char};
use super::tokens;
use eframe::egui::{self, Pos2, Rect, RichText, Stroke};
use matrust::blocksim::diagram::{BlockRec, Diagram};
use matrust::blocksim::live::{Live, Tune, format_tune_scalar};
use std::sync::Arc;

/// True when `b` is a `Slider Gain` block.
pub fn is_slider_gain(b: &BlockRec) -> bool {
    b.block_type == "SubSystem" && b.mask_type == "Slider Gain"
}

/// True when `b` is a `Manual Switch` block.
pub fn is_manual_switch(b: &BlockRec) -> bool {
    b.block_type == "ManualSwitch"
}

/// True when Manual Switch `b` currently routes its top input (`sw == '1'`).
/// Honors live in-flight switch toggles in `live_switches` while a run is active.
pub fn manual_switch_is_top(b: &BlockRec, live_switches: &[(u64, bool)]) -> bool {
    let h = b.handle.to_bits();
    if let Some(&(_, top)) = live_switches.iter().find(|&&(bh, _)| bh == h) {
        return top;
    }
    b.param("sw").is_none_or(|v| v.trim() != "0")
}

/// Geometry of the Manual Switch contacts and lever inside `rect`:
/// `(top_contact, bottom_contact, out_contact, lever_segment)`.
pub fn manual_switch_geometry(rect: Rect, top: bool) -> (Pos2, Pos2, Pos2, [Pos2; 2]) {
    let x_in = rect.left() + rect.width() * 0.28;
    let x_out = rect.right() - rect.width() * 0.28;
    let top_pt = Pos2::new(x_in, rect.top() + rect.height() * 0.25);
    let bot_pt = Pos2::new(x_in, rect.top() + rect.height() * 0.75);
    let out_pt = Pos2::new(x_out, rect.center().y);
    let active = if top { top_pt } else { bot_pt };
    (top_pt, bot_pt, out_pt, [out_pt, active])
}

/// Paints custom canvas glyphs for interactive blocks. Returns `true` if a
/// glyph was drawn (suppressing the default centered type text).
pub fn paint_block_glyph(
    painter: &egui::Painter,
    rect: Rect,
    b: &BlockRec,
    live_switches: &[(u64, bool)],
    zoom: f32,
    p: &tokens::Palette,
) -> bool {
    if !is_manual_switch(b) {
        return false;
    }
    let top = manual_switch_is_top(b, live_switches);
    let (top_pt, bot_pt, out_pt, lever) = manual_switch_geometry(rect, top);
    let lead = Stroke::new((1.25 * zoom).clamp(1.0, 2.0), p.text_muted);
    let active_stroke = Stroke::new((2.0 * zoom).clamp(1.5, 3.0), p.accent);
    let dot_r = (2.5 * zoom).clamp(1.5, 4.0);

    // Lead-in stubs from block edges to contact terminals.
    painter.line_segment([Pos2::new(rect.left() + 1.0, top_pt.y), top_pt], lead);
    painter.line_segment([Pos2::new(rect.left() + 1.0, bot_pt.y), bot_pt], lead);
    painter.line_segment([out_pt, Pos2::new(rect.right() - 1.0, out_pt.y)], lead);

    // Lever arm connecting output terminal to active input terminal.
    painter.line_segment(lever, active_stroke);

    // Contact terminal dots (accent on active input and output, muted on inactive).
    painter.circle_filled(top_pt, dot_r, if top { p.accent } else { p.text_muted });
    painter.circle_filled(bot_pt, dot_r, if top { p.text_muted } else { p.accent });
    painter.circle_filled(out_pt, dot_r, p.accent);
    true
}

/// State of one open Slider Gain control window, keyed by block handle bits.
#[derive(Clone, Debug)]
pub struct SliderWindow {
    pub block_handle: u64,
    pub low_text: String,
    pub high_text: String,
    pub gain_text: String,
    pub low: f64,
    pub high: f64,
    pub gain: f64,
    synced_low: String,
    synced_high: String,
    synced_gain: String,
    pub error: Option<String>,
    low_focused: bool,
    high_focused: bool,
    gain_focused: bool,
    pending_slider_commit: bool,
    #[cfg(test)]
    pub slider_rect: Option<Rect>,
    #[cfg(test)]
    pub gain_edit_rect: Option<Rect>,
    #[cfg(test)]
    pub low_edit_rect: Option<Rect>,
    #[cfg(test)]
    pub high_edit_rect: Option<Rect>,
    /// Last rendered window rectangle (used for hover suppression).
    pub last_rect: Option<Rect>,
}

fn parse_finite(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

impl SliderWindow {
    fn from_block(b: &BlockRec) -> Self {
        let low_text = b.param("Low").unwrap_or("0").to_string();
        let high_text = b.param("High").unwrap_or("2").to_string();
        let gain_text = b.param("Gain").unwrap_or("1").to_string();
        let mut low = parse_finite(&low_text).unwrap_or(0.0);
        let mut high = parse_finite(&high_text).unwrap_or(2.0);
        let gain = parse_finite(&gain_text).unwrap_or(1.0);
        if low > high {
            std::mem::swap(&mut low, &mut high);
        }
        Self {
            block_handle: b.handle.to_bits(),
            synced_low: low_text.clone(),
            synced_high: high_text.clone(),
            synced_gain: gain_text.clone(),
            low_text,
            high_text,
            gain_text,
            low,
            high,
            gain,
            error: None,
            low_focused: false,
            high_focused: false,
            gain_focused: false,
            pending_slider_commit: false,
            #[cfg(test)]
            slider_rect: None,
            #[cfg(test)]
            gain_edit_rect: None,
            #[cfg(test)]
            low_edit_rect: None,
            #[cfg(test)]
            high_edit_rect: None,
            last_rect: None,
        }
    }

    fn sync_from_block(&mut self, b: &BlockRec) {
        let diag_low = b.param("Low").unwrap_or("0");
        let diag_high = b.param("High").unwrap_or("2");
        let diag_gain = b.param("Gain").unwrap_or("1");
        if !self.low_focused && self.synced_low != diag_low {
            self.low_text = diag_low.to_string();
            self.synced_low = diag_low.to_string();
            if let Some(v) = parse_finite(diag_low) {
                self.low = v;
            }
        }
        if !self.high_focused && self.synced_high != diag_high {
            self.high_text = diag_high.to_string();
            self.synced_high = diag_high.to_string();
            if let Some(v) = parse_finite(diag_high) {
                self.high = v;
            }
        }
        if !self.gain_focused && !self.pending_slider_commit && self.synced_gain != diag_gain {
            self.gain_text = diag_gain.to_string();
            self.synced_gain = diag_gain.to_string();
            if let Some(v) = parse_finite(diag_gain) {
                self.gain = v;
            }
        }
    }
}

/// Interactive block windows and live toggle overrides belonging to the open model.
#[derive(Default)]
pub struct BdInteractive {
    pub sliders: Vec<SliderWindow>,
    /// Live-run overrides `(block_handle_bits, is_top)` for Manual Switch glyphs
    /// before the post-run Diagram snapshot catches up.
    live_switches: Vec<(u64, bool)>,
}

impl BdInteractive {
    /// Live Manual Switch overrides passed into [`super::bd_canvas::PaintOverlay`].
    pub fn live_switches(&self) -> &[(u64, bool)] {
        &self.live_switches
    }

    /// Closes all slider windows and clears live switch overrides (model switch/close).
    pub fn close_all(&mut self) {
        self.sliders.clear();
        self.live_switches.clear();
    }

    /// Opens (or focuses) the Slider Gain window for block `idx` in `d`.
    pub fn open_slider(&mut self, d: &Diagram, idx: usize) -> bool {
        let Some(b) = d.blocks.get(idx) else {
            return false;
        };
        if !is_slider_gain(b) {
            return false;
        }
        let handle = b.handle.to_bits();
        if self.sliders.iter().any(|w| w.block_handle == handle) {
            return true;
        }
        self.sliders.push(SliderWindow::from_block(b));
        true
    }

    /// Toggles Manual Switch block `idx`. When `live` is `Some` (run active),
    /// sends a live tune and records the glyph override; when stopped, returns
    /// an undoable `set_param` edit plan.
    pub fn toggle_manual_switch(
        &mut self,
        d: &Diagram,
        idx: usize,
        live: Option<&Arc<Live>>,
    ) -> Option<EditPlan> {
        let b = d.blocks.get(idx)?;
        if !is_manual_switch(b) {
            return None;
        }
        let top = manual_switch_is_top(b, &self.live_switches);
        let next_top = !top;
        let old_sw = if top { "1" } else { "0" };
        let next_sw = if next_top { "1" } else { "0" };
        if let Some(live) = live {
            live.queue_tune(Tune::text(d.block_path(idx), "sw", next_sw));
            let h = b.handle.to_bits();
            if let Some(slot) = self.live_switches.iter_mut().find(|(bh, _)| *bh == h) {
                slot.1 = next_top;
            } else {
                self.live_switches.push((h, next_top));
            }
            return None;
        }
        Some(plan_single_param(
            d,
            idx,
            "sw",
            old_sw,
            next_sw,
            "Toggle Manual Switch",
        ))
    }

    /// Syncs open slider windows with a fresh `Diagram` snapshot and clears
    /// live switch overrides once the run has stopped.
    pub fn sync_with_diagram(&mut self, d: &Diagram, running: bool) {
        if !running {
            self.live_switches.clear();
        }
        self.sliders.retain_mut(|w| {
            let Some(b) = d
                .blocks
                .iter()
                .find(|b| b.handle.to_bits() == w.block_handle && is_slider_gain(b))
            else {
                return false;
            };
            if !running {
                w.sync_from_block(b);
            }
            true
        });
    }

    /// Looks up an open Slider Gain window by block handle bits.
    #[cfg(test)]
    pub fn slider_for(&self, handle: u64) -> Option<&SliderWindow> {
        self.sliders.iter().find(|w| w.block_handle == handle)
    }

    /// Mutable lookup of an open Slider Gain window by block handle bits.
    #[cfg(test)]
    pub fn slider_for_mut(&mut self, handle: u64) -> Option<&mut SliderWindow> {
        self.sliders.iter_mut().find(|w| w.block_handle == handle)
    }

    /// Renders all open Slider Gain windows constrained below the toolbar.
    pub fn ui_in_rect(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: Rect,
        d: &Diagram,
        live: Option<&Arc<Live>>,
        running: bool,
        busy: bool,
    ) -> Vec<EditPlan> {
        if self.sliders.is_empty() {
            return Vec::new();
        }
        let p = tokens::palette(ctx);
        let mut plans = Vec::new();
        let mut closed = Vec::new();
        let screen = ctx.content_rect();
        let work_top = canvas_rect.top().clamp(screen.top(), screen.bottom());
        let work_area = Rect::from_min_max(
            Pos2::new(screen.left(), work_top),
            Pos2::new(screen.right(), screen.bottom().max(work_top + 1.0)),
        );

        for (slot, win) in self.sliders.iter_mut().enumerate() {
            let Some(block_idx) = d
                .blocks
                .iter()
                .position(|b| b.handle.to_bits() == win.block_handle && is_slider_gain(b))
            else {
                closed.push(slot);
                continue;
            };
            let block_name = d.blocks[block_idx].name.clone();
            let block_path = d.block_path(block_idx);
            let title = format!("Slider Gain \u{b7} {block_name}");
            let default_size = egui::vec2(336.0, 128.0);
            let cascade = ((slot % 6) as f32) * 24.0;
            let default_pos = egui::pos2(
                (canvas_rect.left() + 12.0 + cascade)
                    .min((work_area.right() - 260.0).max(work_area.left() + 8.0))
                    .max(work_area.left() + 8.0),
                (work_area.top() + 8.0 + cascade)
                    .min((work_area.bottom() - 140.0).max(work_area.top() + 8.0)),
            );
            let mut keep_open = true;
            let resp = egui::Window::new(title)
                .id(egui::Id::new(("bd_slider_gain_win", win.block_handle)))
                .open(&mut keep_open)
                .resizable(true)
                .collapsible(false)
                .constrain_to(work_area)
                .default_pos(default_pos)
                .default_size(default_size)
                .min_size(egui::vec2(260.0, 112.0))
                .show(ctx, |ui| {
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let can_edit_bounds = !running && !busy;
                    let can_edit_gain = running || !busy;

                    // Row 1: Low -- [ Slider ] -- High
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = tokens::XS;
                        let low_resp = ui.add_enabled(
                            can_edit_bounds,
                            egui::TextEdit::singleline(&mut win.low_text)
                                .id(egui::Id::new(("bd_sg_low", win.block_handle)))
                                .desired_width(52.0),
                        );
                        #[cfg(test)]
                        {
                            win.low_edit_rect = Some(low_resp.rect);
                        }
                        let was_low = win.low_focused;
                        win.low_focused = low_resp.has_focus();
                        let commit_low =
                            (was_low && low_resp.lost_focus()) || (low_resp.has_focus() && enter);

                        let range_lo = win.low.min(win.high);
                        let range_hi = win.high.max(range_lo);
                        let mut slider_val = win.gain.clamp(range_lo, range_hi);
                        let slider_w = (ui.available_width() - 64.0).max(80.0);
                        ui.spacing_mut().slider_width = slider_w;
                        let slider_resp = ui.add_enabled(
                            can_edit_gain,
                            egui::Slider::new(&mut slider_val, range_lo..=range_hi)
                                .show_value(false),
                        );
                        #[cfg(test)]
                        {
                            win.slider_rect = Some(slider_resp.rect);
                        }
                        if slider_resp.changed() {
                            win.gain = slider_val;
                            win.gain_text = format_tune_scalar(slider_val);
                            win.error = None;
                            if running {
                                if let Some(l) = live {
                                    l.tune_scalar(&block_path, "Gain", slider_val);
                                }
                            } else {
                                win.pending_slider_commit = true;
                            }
                        }
                        if win.pending_slider_commit && !slider_resp.dragged() && !busy {
                            win.pending_slider_commit = false;
                            if win.gain_text != win.synced_gain {
                                plans.push(plan_single_param(
                                    d,
                                    block_idx,
                                    "Gain",
                                    &win.synced_gain,
                                    &win.gain_text,
                                    "Slider Gain",
                                ));
                            }
                        }

                        let high_resp = ui.add_enabled(
                            can_edit_bounds,
                            egui::TextEdit::singleline(&mut win.high_text)
                                .id(egui::Id::new(("bd_sg_high", win.block_handle)))
                                .desired_width(52.0),
                        );
                        #[cfg(test)]
                        {
                            win.high_edit_rect = Some(high_resp.rect);
                        }
                        let was_high = win.high_focused;
                        win.high_focused = high_resp.has_focus();
                        let commit_high = (was_high && high_resp.lost_focus())
                            || (high_resp.has_focus() && enter);

                        if (commit_low || commit_high) && can_edit_bounds {
                            commit_bounds(d, block_idx, win, &mut plans);
                        }
                    });

                    ui.add_space(tokens::XS);

                    // Row 2: Gain numeric field + live status indicator
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = tokens::XS;
                        ui.label(RichText::new("Gain").color(p.text_muted));
                        let gain_resp = ui.add_enabled(
                            can_edit_gain,
                            egui::TextEdit::singleline(&mut win.gain_text)
                                .id(egui::Id::new(("bd_sg_gain", win.block_handle)))
                                .desired_width(96.0),
                        );
                        #[cfg(test)]
                        {
                            win.gain_edit_rect = Some(gain_resp.rect);
                        }
                        let was_gain = win.gain_focused;
                        win.gain_focused = gain_resp.has_focus();
                        let commit_gain = (was_gain && gain_resp.lost_focus())
                            || (gain_resp.has_focus() && enter);
                        if commit_gain && can_edit_gain {
                            commit_gain_text(
                                d,
                                block_idx,
                                &block_path,
                                win,
                                live,
                                running,
                                &mut plans,
                            );
                        }
                        if running {
                            ui.label(RichText::new("live").color(p.accent));
                        }
                    });

                    if let Some(err) = &win.error {
                        ui.add_space(tokens::XS);
                        ui.label(RichText::new(err).color(p.error));
                    }
                });
            win.last_rect = resp.map(|r| r.response.rect);
            if !keep_open {
                closed.push(slot);
            }
        }
        for slot in closed.into_iter().rev() {
            self.sliders.remove(slot);
        }
        plans
    }

    /// True when `pos` lies inside any open floating slider window.
    pub fn contains_point(&self, pos: Pos2) -> bool {
        self.sliders
            .iter()
            .any(|w| w.last_rect.is_some_and(|r| r.contains(pos)))
    }
}

fn commit_bounds(d: &Diagram, block_idx: usize, win: &mut SliderWindow, plans: &mut Vec<EditPlan>) {
    let Some(new_low) = parse_finite(&win.low_text) else {
        win.error = Some("Low must be a finite number.".into());
        return;
    };
    let Some(new_high) = parse_finite(&win.high_text) else {
        win.error = Some("High must be a finite number.".into());
        return;
    };
    if new_low > new_high {
        win.error = Some(format!(
            "Low ({new_low}) must be less than or equal to High ({new_high})."
        ));
        return;
    }
    win.low = new_low;
    win.high = new_high;
    win.error = None;
    let low_str = win.low_text.trim().to_string();
    let high_str = win.high_text.trim().to_string();
    let mut changed = Vec::new();
    if low_str != win.synced_low {
        changed.push(("Low".to_string(), win.synced_low.clone(), low_str));
    }
    if high_str != win.synced_high {
        changed.push(("High".to_string(), win.synced_high.clone(), high_str));
    }
    if let Some(plan) = plan_multi_params(d, block_idx, &changed, "Slider Gain Range") {
        plans.push(plan);
    }
}

fn commit_gain_text(
    d: &Diagram,
    block_idx: usize,
    block_path: &str,
    win: &mut SliderWindow,
    live: Option<&Arc<Live>>,
    running: bool,
    plans: &mut Vec<EditPlan>,
) {
    let trimmed = win.gain_text.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    if running {
        if let Some(g) = parse_finite(&trimmed) {
            win.gain = g;
            win.gain_text = trimmed;
            if g < win.low {
                win.low = g;
                win.low_text = format_tune_scalar(g);
            }
            if g > win.high {
                win.high = g;
                win.high_text = format_tune_scalar(g);
            }
            win.error = None;
            if let Some(l) = live {
                l.tune_scalar(block_path, "Gain", g);
            }
        } else if let Some(l) = live {
            // Non-scalar or invalid text goes through Live so size changes or
            // non-numeric inputs are visibly refused in the status line.
            l.tune(block_path, "Gain", trimmed);
        }
        return;
    }
    if let Some(g) = parse_finite(&trimmed) {
        win.gain = g;
        if g < win.low {
            win.low = g;
            win.low_text = format_tune_scalar(g);
        }
        if g > win.high {
            win.high = g;
            win.high_text = format_tune_scalar(g);
        }
        win.error = None;
    }
    if trimmed != win.synced_gain {
        plans.push(plan_single_param(
            d,
            block_idx,
            "Gain",
            &win.synced_gain,
            &trimmed,
            "Slider Gain",
        ));
    }
}

fn plan_single_param(
    d: &Diagram,
    idx: usize,
    param: &str,
    old_val: &str,
    new_val: &str,
    label: &str,
) -> EditPlan {
    let path = matlab_char(&d.block_path(idx));
    let key = matlab_char(param);
    EditPlan {
        model: d.name.clone(),
        forward: vec![format!(
            "set_param({path}, {key}, {});",
            matlab_char(new_val)
        )],
        undo: vec![format!(
            "set_param({path}, {key}, {});",
            matlab_char(old_val)
        )],
        label: label.into(),
        is_save: false,
        select_added: None,
    }
}

fn plan_multi_params(
    d: &Diagram,
    idx: usize,
    changed: &[(String, String, String)],
    label: &str,
) -> Option<EditPlan> {
    if changed.is_empty() || idx >= d.blocks.len() {
        return None;
    }
    let path = matlab_char(&d.block_path(idx));
    let mut fwd = vec![path.clone()];
    let mut undo = vec![path];
    for (name, old_val, new_val) in changed {
        let key = matlab_char(name);
        fwd.push(key.clone());
        fwd.push(matlab_char(new_val));
        undo.push(key);
        undo.push(matlab_char(old_val));
    }
    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!("set_param({});", fwd.join(", "))],
        undo: vec![format!("set_param({});", undo.join(", "))],
        label: label.into(),
        is_save: false,
        select_added: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Workspace;
    use crate::bd_canvas;
    use std::time::{Duration, Instant};

    fn finish(app: &mut Workspace) {
        let until = Instant::now() + Duration::from_secs(15);
        while app.busy && Instant::now() < until {
            app.receive();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.busy, "{}", app.status);
    }

    fn frame(app: &mut Workspace, ctx: &egui::Context) -> egui::FullOutput {
        frame_events(app, ctx, Vec::new())
    }

    fn frame_events(
        app: &mut Workspace,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        frame_at(app, ctx, None, events)
    }

    fn frame_at(
        app: &mut Workspace,
        ctx: &egui::Context,
        time: Option<f64>,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 800.),
                )),
                time,
                events,
                ..Default::default()
            },
            |ui| app.ui(ui),
        )
    }

    fn command(app: &mut Workspace, ctx: &egui::Context, source: &str) {
        app.run(source.into());
        finish(app);
        for _ in 0..3 {
            frame(app, ctx);
            finish(app);
        }
    }

    fn pump_edits(app: &mut Workspace, ctx: &egui::Context) {
        for _ in 0..4 {
            frame(app, ctx);
            finish(app);
        }
    }

    fn double_click_at(app: &mut Workspace, ctx: &egui::Context, pos: Pos2) {
        double_click_at_time(app, ctx, pos, None);
    }

    fn double_click_at_time(app: &mut Workspace, ctx: &egui::Context, pos: Pos2, t0: Option<f64>) {
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let step = |dt: f64| t0.map(|t| t + dt);
        frame_at(app, ctx, step(0.00), vec![egui::Event::PointerMoved(pos)]);
        frame_at(app, ctx, step(0.01), vec![btn(true)]);
        frame_at(app, ctx, step(0.02), vec![btn(false)]);
        frame_at(app, ctx, step(0.05), vec![btn(true)]);
        frame_at(app, ctx, step(0.06), vec![btn(false)]);
    }

    fn block_screen_center(app: &Workspace, name: &str) -> Pos2 {
        let view = app.toolkits.bd.canvas_rect.expect("canvas rect");
        let d = app.toolkits.bd.diagram.as_ref().expect("diagram");
        let blocks = bd_canvas::system_blocks(d, &app.toolkits.bd.parent());
        let idx = d.block_index(name).expect("block");
        let r = bd_canvas::shown_rect(d, &blocks, idx);
        let c = r.center();
        app.toolkits
            .bd
            .camera
            .to_screen(view.min, [c.x as f64, c.y as f64])
    }

    fn char_var(app: &Workspace, name: &str) -> String {
        match app.variables.get(name) {
            Some(matrust::Array::Character(c)) => c
                .to_utf8(&std::sync::atomic::AtomicBool::new(false))
                .unwrap(),
            other => panic!("variable '{name}' is not char: {other:?}"),
        }
    }

    fn wait_frames(
        app: &mut Workspace,
        ctx: &egui::Context,
        what: &str,
        mut ready: impl FnMut(&Workspace) -> bool,
    ) {
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(app, ctx);
            if ready(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!(
            "timed out waiting for {what} (status={}, bd_status={})",
            app.toolkits.bd.run.status_text(),
            app.toolkits.bd.status()
        );
    }

    #[test]
    fn bd_g_slider_gain_window_changes_gain_and_bounds_when_stopped() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','2','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Slider Gain','m/SG','Position',[180 80 260 120]);
             add_line('m','C/1','SG/1');
             open_system('m');",
        );
        let sg_h = app
            .toolkits
            .bd
            .diagram
            .as_ref()
            .unwrap()
            .blocks
            .iter()
            .find(|b| b.name == "SG")
            .unwrap()
            .handle
            .to_bits();

        // Double-click Slider Gain on the canvas -> opens Slider Gain window (not Block Parameters).
        let center = block_screen_center(&app, "SG");
        double_click_at(&mut app, &ctx, center);
        frame(&mut app, &ctx);
        assert!(
            app.toolkits.bd.interactive.slider_for(sg_h).is_some(),
            "double-clicking Slider Gain must open its slider window"
        );
        assert!(
            !app.toolkits.bd.params.is_open(),
            "double-clicking Slider Gain must not open generic Block Parameters"
        );

        // Edit Gain numeric field to "3.5" (above High=2) and press Enter.
        let gain_rect = app
            .toolkits
            .bd
            .interactive
            .slider_for(sg_h)
            .unwrap()
            .gain_edit_rect
            .expect("gain edit rect");
        let click = |p, pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(
            &mut app,
            &ctx,
            vec![
                click(gain_rect.center(), true),
                click(gain_rect.center(), false),
            ],
        );
        app.toolkits
            .bd
            .interactive
            .slider_for_mut(sg_h)
            .unwrap()
            .gain_text = "3.5".into();
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        pump_edits(&mut app, &ctx);

        // Verify via engine get_param: Gain updated AND High widened to 3.5.
        command(
            &mut app,
            &ctx,
            "g_val = get_param('m/SG','Gain'); h_val = get_param('m/SG','High');",
        );
        assert_eq!(char_var(&app, "g_val"), "3.5");
        assert_eq!(char_var(&app, "h_val"), "3.5");

        // Edit Low to "-1" and High to "10".
        let low_rect = app
            .toolkits
            .bd
            .interactive
            .slider_for(sg_h)
            .unwrap()
            .low_edit_rect
            .expect("low edit rect");
        frame_events(
            &mut app,
            &ctx,
            vec![
                click(low_rect.center(), true),
                click(low_rect.center(), false),
            ],
        );
        {
            let w = app.toolkits.bd.interactive.slider_for_mut(sg_h).unwrap();
            w.low_text = "-1".into();
            w.high_text = "10".into();
        }
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        pump_edits(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "lo_v = get_param('m/SG','Low'); hi_v = get_param('m/SG','High');",
        );
        assert_eq!(char_var(&app, "lo_v"), "-1");
        assert_eq!(char_var(&app, "hi_v"), "10");

        // Click near the right side of the slider track -> commits Gain via b2 edit job.
        let slider_rect = app
            .toolkits
            .bd
            .interactive
            .slider_for(sg_h)
            .unwrap()
            .slider_rect
            .expect("slider rect");
        let target = Pos2::new(
            slider_rect.left() + slider_rect.width() * 0.75,
            slider_rect.center().y,
        );
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(target)]);
        frame_events(&mut app, &ctx, vec![click(target, true)]);
        frame_events(&mut app, &ctx, vec![click(target, false)]);
        pump_edits(&mut app, &ctx);

        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        let sg = &d.blocks[d.block_index("SG").unwrap()];
        let moved_gain: f64 = sg.param("Gain").unwrap().parse().unwrap();
        assert!(
            moved_gain > 5.0 && moved_gain < 9.5,
            "clicking slider at 75% of [-1, 10] should move Gain near 7.25, got {moved_gain}"
        );

        // Close slider window and confirm Enter on selected Slider Gain still opens Block Parameters.
        app.toolkits.bd.interactive.close_all();
        frame(&mut app, &ctx);
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame(&mut app, &ctx);
        assert!(
            app.toolkits.bd.params.is_open(),
            "Enter on a selected block must still open Block Parameters"
        );
    }

    #[test]
    fn bd_g_slider_gain_during_live_run_changes_scope_trace() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Slider Gain','m/SG','Gain','1','Position',[160 80 230 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[300 80 360 120]);
             add_line('m','C/1','SG/1');
             add_line('m','SG/1','Scope/1');
             set_param('m','Solver','ode1','FixedStep','1e-3','StopTime','2000');
             open_system('m');",
        );
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let scope_idx = d.block_index("Scope").unwrap();
        let scope_h = d.blocks[scope_idx].handle.to_bits();
        let sg_idx = d.block_index("SG").unwrap();
        let sg_h = d.blocks[sg_idx].handle.to_bits();
        assert!(app.toolkits.bd.scopes.open(&d, scope_idx));
        assert!(app.toolkits.bd.interactive.open_slider(&d, sg_idx));
        frame(&mut app, &ctx);

        // Start simulation via Ctrl+T.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        assert!(app.busy);

        // Wait until running and Scope shows 1.0.
        wait_frames(&mut app, &ctx, "scope trace at 1.0", |app| {
            app.toolkits.bd.run.status_text() == "running"
                && app
                    .toolkits
                    .bd
                    .scopes
                    .window_for(scope_h)
                    .and_then(|w| w.last_series.first())
                    .and_then(|s| s.points.last())
                    .is_some_and(|&[t, y]| t > 0.0 && (y - 1.0).abs() < 1e-9)
        });

        // Change Gain to 1.75 in the Slider Gain window while running (goes through Live tune).
        let gain_rect = app
            .toolkits
            .bd
            .interactive
            .slider_for(sg_h)
            .unwrap()
            .gain_edit_rect
            .expect("gain rect");
        let click = |p, pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(
            &mut app,
            &ctx,
            vec![
                click(gain_rect.center(), true),
                click(gain_rect.center(), false),
            ],
        );
        app.toolkits
            .bd
            .interactive
            .slider_for_mut(sg_h)
            .unwrap()
            .gain_text = "1.75".into();
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        // Wait until Scope trace reflects tuned value 1.75.
        wait_frames(&mut app, &ctx, "scope trace at 1.75", |app| {
            app.toolkits
                .bd
                .scopes
                .window_for(scope_h)
                .and_then(|w| w.last_series.first())
                .and_then(|s| s.points.last())
                .is_some_and(|&[_, y]| (y - 1.75).abs() < 1e-9)
        });

        // Stop run and verify write-back to Diagram snapshot.
        app.toolkits.bd.request_stop();
        finish(&mut app);
        pump_edits(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        let sg = &d.blocks[d.block_index("SG").unwrap()];
        assert_eq!(sg.param("Gain"), Some("1.75"));
    }

    #[test]
    fn bd_g_manual_switch_toggles_when_stopped_and_undo_restores() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Constant','m/Top','Value','10','Position',[40 60 100 100]);
             add_block('simulink/Sources/Constant','m/Bot','Value','-5','Position',[40 140 100 180]);
             add_block('simulink/Signal Routing/Manual Switch','m/MS','Position',[200 90 260 150]);
             add_line('m','Top/1','MS/1');
             add_line('m','Bot/1','MS/2');
             open_system('m');",
        );
        let center = block_screen_center(&app, "MS");
        assert_eq!(
            app.toolkits.bd.diagram.as_ref().unwrap().blocks[app
                .toolkits
                .bd
                .diagram
                .as_ref()
                .unwrap()
                .block_index("MS")
                .unwrap()]
            .param("sw"),
            Some("1")
        );

        // Double-click Manual Switch -> toggles '1' -> '0' via b2 edit job.
        double_click_at_time(&mut app, &ctx, center, Some(1.0));
        pump_edits(&mut app, &ctx);
        assert!(!app.toolkits.bd.params.is_open());
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("MS").unwrap()].param("sw"),
            Some("0")
        );

        // Double-click again (after double-click window elapses) -> toggles '0' -> '1'.
        double_click_at_time(&mut app, &ctx, center, Some(3.0));
        pump_edits(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("MS").unwrap()].param("sw"),
            Some("1")
        );

        // Undo restores '0'.
        assert!(app.toolkits.bd.request_undo());
        pump_edits(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("MS").unwrap()].param("sw"),
            Some("0")
        );
    }

    #[test]
    fn bd_g_manual_switch_toggles_live_and_updates_scope_and_glyph() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Constant','m/Top','Value','10','Position',[40 60 100 100]);
             add_block('simulink/Sources/Constant','m/Bot','Value','-5','Position',[40 140 100 180]);
             add_block('simulink/Signal Routing/Manual Switch','m/MS','Position',[200 90 260 150]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[340 100 400 140]);
             add_line('m','Top/1','MS/1');
             add_line('m','Bot/1','MS/2');
             add_line('m','MS/1','Scope/1');
             set_param('m','Solver','ode1','FixedStep','1e-3','StopTime','2000');
             open_system('m');",
        );
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let scope_idx = d.block_index("Scope").unwrap();
        let scope_h = d.blocks[scope_idx].handle.to_bits();
        assert!(app.toolkits.bd.scopes.open(&d, scope_idx));
        frame(&mut app, &ctx);

        // Start live simulation.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        wait_frames(&mut app, &ctx, "scope trace at top input 10", |app| {
            app.toolkits.bd.run.status_text() == "running"
                && app
                    .toolkits
                    .bd
                    .scopes
                    .window_for(scope_h)
                    .and_then(|w| w.last_series.first())
                    .and_then(|s| s.points.last())
                    .is_some_and(|&[t, y]| t > 0.0 && (y - 10.0).abs() < 1e-9)
        });

        // Double-click Manual Switch while live!
        let center = block_screen_center(&app, "MS");
        double_click_at(&mut app, &ctx, center);
        frame(&mut app, &ctx);

        // Glyph override immediately shows bottom input (sw='0') while still running.
        let d_now = app.toolkits.bd.diagram.as_ref().unwrap();
        let ms = &d_now.blocks[d_now.block_index("MS").unwrap()];
        assert!(
            !manual_switch_is_top(ms, app.toolkits.bd.interactive.live_switches()),
            "live toggle must flip glyph state immediately"
        );

        // Scope trace flips to bottom input (-5).
        wait_frames(&mut app, &ctx, "scope trace at bottom input -5", |app| {
            app.toolkits
                .bd
                .scopes
                .window_for(scope_h)
                .and_then(|w| w.last_series.first())
                .and_then(|s| s.points.last())
                .is_some_and(|&[_, y]| (y - (-5.0)).abs() < 1e-9)
        });

        // Stop run and verify write-back to Diagram.
        app.toolkits.bd.request_stop();
        finish(&mut app);
        pump_edits(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("MS").unwrap()].param("sw"),
            Some("0")
        );
    }

    #[test]
    fn bd_g_manual_switch_glyph_follows_sw_on_canvas() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Signal Routing/Manual Switch','m/MS','Position',[200 100 280 180]);
             open_system('m');",
        );
        let palette = tokens::palette(&ctx);
        let lever_lines = |out: &egui::FullOutput| -> Vec<[Pos2; 2]> {
            out.shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.color == palette.accent =>
                    {
                        Some(*points)
                    }
                    _ => None,
                })
                .collect()
        };

        // sw = '1' (top): accent lever connects right output to top-left contact (y_in < y_out).
        let out_top = frame(&mut app, &ctx);
        let top_levers = lever_lines(&out_top);
        assert_eq!(
            top_levers.len(),
            1,
            "expected 1 accent lever segment for sw='1'"
        );
        let [p_out, p_in] = top_levers[0];
        assert!(
            p_in.y < p_out.y - 4.0,
            "sw='1' lever must angle up to top input: out={p_out:?} in={p_in:?}"
        );

        // sw = '0' (bottom): accent lever connects right output to bottom-left contact (y_in > y_out).
        command(&mut app, &ctx, "set_param('m/MS','sw','0');");
        let out_bot = frame(&mut app, &ctx);
        let bot_levers = lever_lines(&out_bot);
        assert_eq!(
            bot_levers.len(),
            1,
            "expected 1 accent lever segment for sw='0'"
        );
        let [p_out, p_in] = bot_levers[0];
        assert!(
            p_in.y > p_out.y + 4.0,
            "sw='0' lever must angle down to bottom input: out={p_out:?} in={p_in:?}"
        );
    }

    #[test]
    fn bd_g_live_non_tunable_or_size_change_refused_in_status_line() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/G','Gain','2','Position',[160 80 220 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[280 80 340 120]);
             add_line('m','C/1','G/1');
             add_line('m','G/1','Scope/1');
             set_param('m','Solver','ode1','FixedStep','1e-3','StopTime','2000');
             open_system('m');",
        );
        // Start live simulation.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        wait_frames(&mut app, &ctx, "running", |app| {
            app.toolkits.bd.run.status_text() == "running" && app.toolkits.bd.run.sim_time() > 0.0
        });

        // Queue a size-changing live tune on Gain while running -> refused visibly in error strip, run stays alive.
        let live = app.toolkits.bd.run.live().expect("attached live").clone();
        live.tune("m/G", "Gain", "[2 3]");
        wait_frames(
            &mut app,
            &ctx,
            "error strip shows live tune refusal",
            |app| {
                app.toolkits
                    .bd
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("Live tune refused") && e.contains("size"))
            },
        );
        assert_eq!(
            app.toolkits.bd.run.status_text(),
            "running",
            "refused live tune must never abort the running simulation"
        );

        app.toolkits.bd.request_stop();
        finish(&mut app);
        pump_edits(&mut app, &ctx);
    }
}
