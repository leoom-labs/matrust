//! Block Diagram live sink windows (stage 3 e): Scope, Floating Scope, Display
//! and XY Graph. Double-clicking one of these sink blocks opens its window;
//! every frame reads the shared `Arc<Live>` snapshot (decimated to <= 2000
//! points per trace on screen). Windows retain the final data after a run,
//! clear on a new run, and close when the model closes or switches.
use super::tokens;
use crate::response_plot::BoxZoom;
use eframe::egui::{self, Color32, RichText};
use egui_plot::{PlotGeometry, PlotItem, PlotTransform};
use matrust::blocksim::diagram::{BlockRec, Diagram, PortKind, PortRef};
use matrust::blocksim::live::{DecimatedTrace, Live, TraceId, decimate_deque_element};
use matrust::display_format::{DisplayFormat, Notation, disp};
use matrust::{Array, Matrix};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

/// Maximum plotted samples per trace on screen.
pub const MAX_PLOT_POINTS: usize = 2000;
/// Maximum plotted vector elements (channels) per input port / trace on screen.
pub const MAX_PLOT_CHANNELS: usize = 16;
/// Maximum total plotted series across all inputs/signals in one Scope window.
pub const MAX_WINDOW_SERIES: usize = 32;

/// Kind of live sink window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkWindowKind {
    Scope,
    FloatingScope,
    Display,
    XyGraph,
}

impl SinkWindowKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scope => "Scope",
            Self::FloatingScope => "Floating Scope",
            Self::Display => "Display",
            Self::XyGraph => "XY Graph",
        }
    }
}

/// Classifies `b` if it opens a live sink window on double-click.
pub fn sink_kind(b: &BlockRec) -> Option<SinkWindowKind> {
    match b.block_type.as_str() {
        "Scope" => {
            let floating = b
                .param("Floating")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
            Some(if floating {
                SinkWindowKind::FloatingScope
            } else {
                SinkWindowKind::Scope
            })
        }
        "Display" => Some(SinkWindowKind::Display),
        "XYGraph" => Some(SinkWindowKind::XyGraph),
        _ => None,
    }
}

/// One decimated line series rendered on a sink plot (exposed for tests).
#[derive(Clone, Debug, PartialEq)]
pub struct PlottedSeries {
    pub port_index: usize,
    pub label: String,
    /// The samples.
    pub points: Vec<[f64; 2]>,
    /// Drawn in steps, see [`TraceSpec::held`](matrust::blocksim::live::TraceSpec::held).
    pub held: bool,
}

/// State of one open live sink window, keyed by its block's handle bits.
#[derive(Clone, Debug)]
pub struct SinkWindow {
    pub block_handle: u64,
    pub kind: SinkWindowKind,
    /// Selected trace display names for Floating Scope.
    pub selected_traces: Vec<String>,
    /// Typed selected trace identities for Floating Scope (disambiguates `:` in block names).
    pub selected_trace_ids: Vec<TraceId>,
    /// Autoscale Y axis on Scope / Floating Scope / XY Graph.
    pub autoscale_y: bool,
    /// One-shot plot bounds reset (after clear / new run / Reset button).
    pub reset_view: bool,
    /// Rendered series from the latest frame (for inspection and tests).
    pub last_series: Vec<PlottedSeries>,
    /// Number of channels omitted by the viewer channel cap on the latest frame.
    pub omitted_channels: usize,
    /// Latest formatted text for Display windows.
    pub last_display_text: String,
    /// Latest numeric values for Display windows.
    pub last_display_values: Vec<f64>,
    /// Latest Display update timestamp shown in the window (`None` if no hit yet).
    pub last_display_time: Option<f64>,
    /// Available picker trace names seen on the latest frame (Floating Scope).
    pub available_traces: Vec<String>,
    /// Last rendered window rectangle (used for hover suppression and tests).
    pub last_rect: Option<egui::Rect>,
}

impl SinkWindow {
    fn new(block_handle: u64, kind: SinkWindowKind) -> Self {
        Self {
            block_handle,
            kind,
            selected_traces: Vec::new(),
            selected_trace_ids: Vec::new(),
            autoscale_y: true,
            reset_view: true,
            last_series: Vec::new(),
            omitted_channels: 0,
            last_display_text: String::new(),
            last_display_values: Vec::new(),
            last_display_time: None,
            available_traces: Vec::new(),
            last_rect: None,
        }
    }

    fn clear_data(&mut self) {
        self.last_series.clear();
        self.omitted_channels = 0;
        self.last_display_text.clear();
        self.last_display_values.clear();
        self.last_display_time = None;
        self.reset_view = true;
    }
}

/// Collection of open live sink windows belonging to the currently open model.
#[derive(Default)]
pub struct BdScopes {
    pub windows: Vec<SinkWindow>,
}

impl BdScopes {
    /// Opens (or focuses) the live sink window for block `block_idx` in `d`.
    /// Returns `true` if `block_idx` is a live sink block.
    pub fn open(&mut self, d: &Diagram, block_idx: usize) -> bool {
        let Some(b) = d.blocks.get(block_idx) else {
            return false;
        };
        let Some(kind) = sink_kind(b) else {
            return false;
        };
        let handle = b.handle.to_bits();
        if let Some(existing) = self.windows.iter_mut().find(|w| w.block_handle == handle) {
            existing.kind = kind;
            return true;
        }
        self.windows.push(SinkWindow::new(handle, kind));
        true
    }

    /// Closes every open sink window (called when the model closes or switches).
    pub fn close_all(&mut self) {
        self.windows.clear();
    }

    /// Clears rendered data and resets plot bounds for a new simulation run.
    pub fn clear_data(&mut self) {
        for w in &mut self.windows {
            w.clear_data();
        }
    }

    /// Prunes windows whose blocks were removed and updates kinds if a Scope's
    /// `Floating` parameter changed.
    pub fn sync_with_diagram(&mut self, d: &Diagram) {
        self.windows.retain_mut(|w| {
            let Some(b) = d
                .blocks
                .iter()
                .find(|b| b.handle.to_bits() == w.block_handle)
            else {
                return false;
            };
            let Some(kind) = sink_kind(b) else {
                return false;
            };
            w.kind = kind;
            true
        });
    }

    /// Looks up an open window by block handle bits.
    #[cfg(test)]
    pub fn window_for(&self, handle: u64) -> Option<&SinkWindow> {
        self.windows.iter().find(|w| w.block_handle == handle)
    }

    /// Renders all open sink windows constrained below the toolbar (using
    /// `canvas_rect.top()` as the upper work-area boundary).
    pub fn ui_in_rect(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: egui::Rect,
        d: &Diagram,
        live: Option<&Arc<Live>>,
        running: bool,
        avoid: &[egui::Rect],
    ) {
        self.sync_with_diagram(d);
        if self.windows.is_empty() {
            return;
        }
        let live_ref = live.map(Arc::as_ref);
        let sim_time = live_ref.map_or(0.0, Live::time);
        let mut closed = Vec::new();
        let screen = ctx.content_rect();
        let work_top = canvas_rect.top().clamp(screen.top(), screen.bottom());
        let work_area = egui::Rect::from_min_max(
            egui::pos2(screen.left(), work_top),
            egui::pos2(screen.right(), screen.bottom().max(work_top + 1.0)),
        );

        for (slot, win) in self.windows.iter_mut().enumerate() {
            let Some(block_idx) = d
                .blocks
                .iter()
                .position(|b| b.handle.to_bits() == win.block_handle)
            else {
                closed.push(slot);
                continue;
            };
            let block_path = d.block_path(block_idx);
            let title = sink_window_title(win.kind, &d.blocks[block_idx].name);
            let base_size = match win.kind {
                SinkWindowKind::Display => egui::vec2(240.0, 140.0),
                SinkWindowKind::XyGraph => egui::vec2(360.0, 280.0),
                SinkWindowKind::Scope | SinkWindowKind::FloatingScope => egui::vec2(420.0, 250.0),
            };
            let max_default_w = if work_area.width() < 840.0 {
                (work_area.width() * 0.55).max(200.0)
            } else {
                (work_area.width() - 24.0).max(200.0)
            };
            let max_default_h = if work_area.height() < 680.0 {
                (work_area.height() * 0.42).max(160.0)
            } else {
                (work_area.height() - 24.0).max(160.0)
            };
            let default_size = egui::vec2(
                base_size.x.min(max_default_w),
                base_size.y.min(max_default_h),
            );
            let cascade = ((slot % 6) as f32) * 28.0;
            // S10: a new window opens in the corner that covers the fewest
            // blocks (top-right on ties), then cascades.
            let default_pos = quiet_corner(work_area, default_size, avoid, cascade);
            let mut keep_open = true;
            let resp = egui::Window::new(title)
                .id(egui::Id::new(("bd_sink_win", win.block_handle)))
                .open(&mut keep_open)
                .resizable(true)
                .collapsible(false)
                .constrain_to(work_area)
                .default_pos(default_pos)
                .default_size(default_size)
                .min_size(egui::vec2(180.0, 110.0))
                .show(ctx, |ui| match win.kind {
                    SinkWindowKind::Scope => render_scope(
                        ui,
                        d,
                        block_idx,
                        &block_path,
                        win,
                        live_ref,
                        sim_time,
                        running,
                    ),
                    SinkWindowKind::FloatingScope => {
                        render_floating_scope(ui, d, win, live_ref, sim_time, running)
                    }
                    SinkWindowKind::Display => {
                        render_display(ui, d, block_idx, &block_path, win, live_ref, sim_time)
                    }
                    SinkWindowKind::XyGraph => {
                        render_xy_graph(ui, d, block_idx, &block_path, win, live_ref, running)
                    }
                });
            win.last_rect = resp.map(|r| r.response.rect);
            if !keep_open {
                closed.push(slot);
            }
        }
        for slot in closed.into_iter().rev() {
            self.windows.remove(slot);
        }
    }

    /// True when `pos` lies inside any open floating sink window.
    pub fn contains_point(&self, pos: egui::Pos2) -> bool {
        self.windows
            .iter()
            .any(|w| w.last_rect.is_some_and(|r| r.contains(pos)))
    }
}

/// Title for a live sink window: omits the redundant kind prefix when the block
/// already has the same name (e.g. `"Scope"` instead of `"Scope · Scope"`).
pub fn sink_window_title(kind: SinkWindowKind, block_name: &str) -> String {
    let kind_label = kind.label();
    if block_name.eq_ignore_ascii_case(kind_label) {
        block_name.to_string()
    } else {
        format!("{kind_label} \u{b7} {block_name}")
    }
}

/// Formats a linear plot axis tick compactly, switching to scientific notation
/// (`7.04e6`, `1.5e-4`) for large or tiny values.
pub fn format_axis_tick(mark: egui_plot::GridMark) -> String {
    let value = mark.value;
    let step = mark.step_size.abs();
    if !value.is_finite() || !step.is_finite() || step == 0.0 {
        return String::new();
    }
    if value == 0.0 {
        return "0".into();
    }
    let order = step.log10().floor();
    if value.abs() >= 1e5 || value.abs() < 1e-3 {
        let digits = (value.abs().log10().floor() - order + 1.0).clamp(0.0, 16.0) as usize;
        let text = format!("{value:.digits$e}");
        let (mantissa, exponent) = text.split_once('e').unwrap();
        let mantissa = if mantissa.contains('.') {
            mantissa.trim_end_matches('0').trim_end_matches('.')
        } else {
            mantissa
        };
        format!("{mantissa}e{exponent}")
    } else {
        let digits = (1.0 - order).clamp(0.0, 17.0) as usize;
        let text = format!("{value:.digits$}");
        if text.contains('.') {
            let trimmed = text.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" {
                "0".into()
            } else {
                trimmed.to_string()
            }
        } else {
            text
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_scope(
    ui: &mut egui::Ui,
    d: &Diagram,
    block_idx: usize,
    block_path: &str,
    win: &mut SinkWindow,
    live: Option<&Live>,
    sim_time: f64,
    running: bool,
) {
    let p = tokens::palette(ui.ctx());
    let block = &d.blocks[block_idx];
    let num_inputs = block.counts().map(|c| c.inputs).unwrap_or(1).max(1);
    let time_range = block
        .param("TimeRange")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|&v| v.is_finite() && v > 0.0);

    win.last_series.clear();
    win.omitted_channels = 0;

    struct PortPlot {
        port: usize,
        base_name: String,
        trace: Option<DecimatedTrace>,
        series: Vec<SignalLine>,
    }

    let mut remaining_series = MAX_WINDOW_SERIES;
    let mut per_port: Vec<PortPlot> = Vec::with_capacity(num_inputs);
    let mut color_idx = 0usize;

    for port in 0..num_inputs {
        let trace_id = TraceId::Sink {
            block_path: block_path.to_string(),
            input_port: port,
        };
        let cap = remaining_series.min(MAX_PLOT_CHANNELS);
        let trace = live.and_then(|l| l.decimate_trace_by_id(&trace_id, cap, MAX_PLOT_POINTS));
        let base_name = input_signal_name(d, block_idx, port + 1);
        let mut series: Vec<SignalLine> = Vec::new();
        if let Some(tr) = &trace {
            let total_width = tr.total_width;
            let shown = tr.channels.len();
            win.omitted_channels += total_width.saturating_sub(shown);
            remaining_series = remaining_series.saturating_sub(shown);
            for (elem, pts) in tr.channels.iter().enumerate() {
                let label = if total_width == 1 {
                    base_name.clone()
                } else {
                    format!("{base_name}({})", elem + 1)
                };
                win.last_series.push(PlottedSeries {
                    port_index: port,
                    label: label.clone(),
                    points: pts.clone(),
                    held: tr.held,
                });
                let color = palette_color(color_idx);
                color_idx += 1;
                series.push(SignalLine::new(label, pts, tr.held, color));
            }
        }
        per_port.push(PortPlot {
            port,
            base_name,
            trace,
            series,
        });
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::S;
        ui.checkbox(&mut win.autoscale_y, "Autoscale Y");
        if ui.small_button("Reset").clicked() {
            win.reset_view = true;
        }
        if win.omitted_channels > 0 {
            let shown = win.last_series.len();
            let total = shown + win.omitted_channels;
            ui.label(
                RichText::new(format!("Showing {shown} of {total} channels")).color(p.text_muted),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("t = {}", super::bd_run::format_sim_time(sim_time)))
                    .color(p.text_muted),
            );
        });
    });

    let avail_h = ui.available_height();
    let per_plot_h = ((avail_h - (num_inputs.saturating_sub(1) as f32) * tokens::XS)
        / num_inputs as f32)
        .max(120.0);
    let force_bounds = win.reset_view || (running && win.autoscale_y);

    for PortPlot {
        port,
        base_name,
        trace,
        series,
    } in per_port
    {
        let is_empty = series.is_empty();
        let x_bounds = scope_time_bounds(trace.as_ref(), sim_time, time_range);
        let legend = crate::apps::ChartLegend::new(ui, (win.block_handle, port));
        let mut chart = crate::response_plot::new_plot(("bd_scope_plot", win.block_handle, port))
            .height(per_plot_h)
            .legend(legend.place())
            .label_formatter(hover_values)
            .x_axis_label("Time (s)")
            .y_axis_label(&base_name)
            .x_axis_formatter(|mark, _| format_axis_tick(mark))
            .y_axis_formatter(|mark, _| format_axis_tick(mark))
            .auto_bounds(egui::Vec2b::new(true, win.autoscale_y))
            .show_background(false);
        if let Some((xmin, xmax)) = x_bounds {
            chart = legend.beside(chart.include_x(xmin).include_x(xmax), [xmin, xmax]);
        }
        let plot_resp = chart.show_box_zoom(ui, |plot_ui| {
            if force_bounds {
                plot_ui.set_auto_bounds(egui::Vec2b::new(true, win.autoscale_y));
            }
            legend.list(
                plot_ui,
                series.iter().map(|s| (s.name().to_string(), s.color())),
            );
            series.into_iter().for_each(|s| s.show(plot_ui));
            legend
        });
        plot_resp.inner.settle(ui, &plot_resp.transform);
        if is_empty {
            paint_empty_plot_hint(ui, plot_resp.response.rect, "Run the model to see data", p);
        }
    }
    win.reset_view = false;
}

fn render_floating_scope(
    ui: &mut egui::Ui,
    d: &Diagram,
    win: &mut SinkWindow,
    live: Option<&Live>,
    sim_time: f64,
    running: bool,
) {
    let p = tokens::palette(ui.ctx());
    // Collect available signals from Live metadata (`specs`, no sample cloning)
    // plus diagram-logged outputs (so users can pick logged signals before a run).
    let mut seen = BTreeSet::new();
    let mut choices: Vec<(TraceId, String, String)> = Vec::new();
    if let Some(l) = live {
        for spec in l.specs() {
            if seen.insert(spec.id.clone()) {
                let label = trace_picker_label(d, &spec.id, &spec.name, &spec.kind);
                choices.push((spec.id, spec.name, label));
            }
        }
    }
    for (bi, b) in d.blocks.iter().enumerate() {
        for &(port_handle, ref props) in &b.ports.signals {
            if !props.logged {
                continue;
            }
            let Some(port_0based) = b
                .ports
                .outport
                .iter()
                .position(|h| h.to_bits() == port_handle.to_bits())
            else {
                continue;
            };
            let block_path = d.block_path(bi);
            let id = TraceId::Logged {
                block_path: block_path.clone(),
                output_port: port_0based,
            };
            let name = format!("{block_path}:{}", port_0based + 1);
            if seen.insert(id.clone()) {
                let label = if props.name.is_empty() {
                    name.clone()
                } else {
                    format!("{} ({name})", props.name)
                };
                choices.push((id, name, label));
            }
        }
    }
    win.available_traces = choices.iter().map(|(_, n, _)| n.clone()).collect();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::S;
        ui.checkbox(&mut win.autoscale_y, "Autoscale Y");
        if ui.small_button("Reset").clicked() {
            win.reset_view = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("t = {}", super::bd_run::format_sim_time(sim_time)))
                    .color(p.text_muted),
            );
        });
    });

    ui.separator();
    if choices.is_empty() {
        ui.label(
            RichText::new("No signals available yet. Log a signal or run the model.")
                .color(p.text_muted),
        );
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Signals:").color(p.text_muted));
            for (trace_id, trace_name, label) in &choices {
                let mut picked = win.selected_trace_ids.contains(trace_id)
                    || (win.selected_trace_ids.is_empty()
                        && win.selected_traces.contains(trace_name));
                if ui.checkbox(&mut picked, label).changed() {
                    if picked {
                        if !win.selected_trace_ids.contains(trace_id) {
                            win.selected_trace_ids.push(trace_id.clone());
                        }
                        if !win.selected_traces.contains(trace_name) {
                            win.selected_traces.push(trace_name.clone());
                        }
                    } else {
                        win.selected_trace_ids.retain(|id| id != trace_id);
                        win.selected_traces.retain(|n| n != trace_name);
                    }
                    win.reset_view = true;
                }
            }
        });
    }

    win.last_series.clear();
    win.omitted_channels = 0;
    let force_bounds = win.reset_view || (running && win.autoscale_y);
    let mut lines_to_draw: Vec<SignalLine> = Vec::new();
    let mut color_idx = 0usize;
    let mut x_bounds: Option<(f64, f64)> = None;
    let mut remaining_series = MAX_WINDOW_SERIES;

    let mut traces: Vec<DecimatedTrace> = Vec::new();
    if let Some(l) = live {
        let mut add = |of_cap: &dyn Fn(usize) -> Option<DecimatedTrace>| {
            if let Some(tr) = of_cap(remaining_series.min(MAX_PLOT_CHANNELS)) {
                remaining_series = remaining_series.saturating_sub(tr.channels.len());
                traces.push(tr);
            }
        };
        if !win.selected_trace_ids.is_empty() {
            for id in &win.selected_trace_ids {
                add(&|cap| l.decimate_trace_by_id(id, cap, MAX_PLOT_POINTS));
            }
        } else {
            for name in &win.selected_traces {
                add(&|cap| l.decimate_trace_by_name(name, cap, MAX_PLOT_POINTS));
            }
        }
    }
    let signals: Vec<(String, &str, usize)> = traces
        .iter()
        .map(|tr| {
            let name = trace_legend_name(d, &tr.id, &tr.name);
            match &tr.id {
                TraceId::Logged {
                    block_path,
                    output_port,
                } => (name, block_path.as_str(), output_port + 1),
                TraceId::Sink { .. } => (name, "", 0),
            }
        })
        .collect();
    let names = super::bd_logs::distinct_names(
        &signals
            .iter()
            .map(|(name, path, port)| (name.as_str(), *path, *port))
            .collect::<Vec<_>>(),
    );
    for (tr, (base, addition)) in traces.iter().zip(names) {
        if let Some((a, b)) = scope_time_bounds(Some(tr), sim_time, None) {
            x_bounds = Some(match x_bounds {
                Some((xa, xb)) => (xa.min(a), xb.max(b)),
                None => (a, b),
            });
        }
        let total_width = tr.total_width;
        win.omitted_channels += total_width.saturating_sub(tr.channels.len());
        for (elem, pts) in tr.channels.iter().enumerate() {
            let label = if total_width == 1 {
                format!("{base}{addition}")
            } else {
                format!("{base}({}){addition}", elem + 1)
            };
            win.last_series.push(PlottedSeries {
                port_index: 0,
                label: label.clone(),
                points: pts.clone(),
                held: tr.held,
            });
            let color = palette_color(color_idx);
            lines_to_draw.push(SignalLine::new(label, pts, tr.held, color));
            color_idx += 1;
        }
    }

    if win.omitted_channels > 0 {
        let shown = win.last_series.len();
        let total = shown + win.omitted_channels;
        ui.label(RichText::new(format!("Showing {shown} of {total} channels")).color(p.text_muted));
    }

    let plot_h = ui.available_height().max(130.0);
    let legend = crate::apps::ChartLegend::new(ui, win.block_handle);
    let mut chart = crate::response_plot::new_plot(("bd_floating_scope_plot", win.block_handle))
        .height(plot_h)
        .legend(legend.place())
        .label_formatter(hover_values)
        .x_axis_label("Time (s)")
        .x_axis_formatter(|mark, _| format_axis_tick(mark))
        .y_axis_formatter(|mark, _| format_axis_tick(mark))
        .auto_bounds(egui::Vec2b::new(true, win.autoscale_y))
        .show_background(false);
    if let Some((xmin, xmax)) = x_bounds {
        chart = legend.beside(chart.include_x(xmin).include_x(xmax), [xmin, xmax]);
    }
    let is_empty = lines_to_draw.is_empty();
    let plot_resp = chart.show_box_zoom(ui, |plot_ui| {
        if force_bounds {
            plot_ui.set_auto_bounds(egui::Vec2b::new(true, win.autoscale_y));
        }
        legend.list(
            plot_ui,
            lines_to_draw
                .iter()
                .map(|s| (s.name().to_string(), s.color())),
        );
        lines_to_draw.into_iter().for_each(|s| s.show(plot_ui));
        legend
    });
    plot_resp.inner.settle(ui, &plot_resp.transform);
    if is_empty {
        paint_empty_plot_hint(ui, plot_resp.response.rect, "Run the model to see data", p);
    }
    win.reset_view = false;
}

fn render_display(
    ui: &mut egui::Ui,
    d: &Diagram,
    block_idx: usize,
    block_path: &str,
    win: &mut SinkWindow,
    live: Option<&Live>,
    sim_time: f64,
) {
    let p = tokens::palette(ui.ctx());
    let block = &d.blocks[block_idx];
    let format_param = block.param("Format").unwrap_or("short");

    win.last_series.clear();
    win.omitted_channels = 0;
    let display_id = TraceId::Sink {
        block_path: block_path.to_string(),
        input_port: 0,
    };
    let sample = live.and_then(|l| l.latest_by_id(&display_id));

    let (vals, sample_t) = match sample {
        Some((t, v)) => (v, Some(t)),
        None => (Vec::new(), None),
    };
    win.last_display_values = vals.clone();
    win.last_display_time = sample_t;
    win.last_display_text = format_display_values(&vals, format_param);

    egui::Frame::new()
        .fill(p.surface_sunken)
        .stroke(egui::Stroke::new(1.0, p.border))
        .inner_margin(egui::Margin::same(tokens::S as i8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if win.last_display_text.is_empty() {
                ui.label(RichText::new("\u{2014}").color(p.text_muted));
            } else {
                ui.label(RichText::new(&win.last_display_text).color(p.text));
            }
        });
    ui.add_space(tokens::XS);
    let t_shown = sample_t.unwrap_or(sim_time);
    ui.label(
        RichText::new(format!("t = {}", super::bd_run::format_sim_time(t_shown)))
            .color(p.text_muted),
    );
}

fn render_xy_graph(
    ui: &mut egui::Ui,
    d: &Diagram,
    block_idx: usize,
    block_path: &str,
    win: &mut SinkWindow,
    live: Option<&Live>,
    running: bool,
) {
    let block = &d.blocks[block_idx];
    let xmin = block
        .param("xmin")
        .and_then(|s| s.trim().parse::<f64>().ok());
    let xmax = block
        .param("xmax")
        .and_then(|s| s.trim().parse::<f64>().ok());
    let ymin = block
        .param("ymin")
        .and_then(|s| s.trim().parse::<f64>().ok());
    let ymax = block
        .param("ymax")
        .and_then(|s| s.trim().parse::<f64>().ok());

    let x_name = input_signal_name(d, block_idx, 1);
    let y_name = input_signal_name(d, block_idx, 2);
    let x_id = TraceId::Sink {
        block_path: block_path.to_string(),
        input_port: 0,
    };
    let y_id = TraceId::Sink {
        block_path: block_path.to_string(),
        input_port: 1,
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::S;
        ui.checkbox(&mut win.autoscale_y, "Autoscale");
        if ui.small_button("Reset").clicked() {
            win.reset_view = true;
        }
    });

    win.last_series.clear();
    win.omitted_channels = 0;
    let pts = live
        .map(|l| l.decimate_xy_by_ids(&x_id, &y_id, MAX_PLOT_POINTS))
        .unwrap_or_default();
    let legend_label = format!("{y_name} vs {x_name}");
    if !pts.is_empty() {
        win.last_series.push(PlottedSeries {
            port_index: 0,
            label: legend_label.clone(),
            points: pts.clone(),
            held: false,
        });
    }

    let force_bounds = win.reset_view || (running && win.autoscale_y);
    let auto_xy = egui::Vec2b::new(win.autoscale_y, win.autoscale_y);
    let plot_h = ui.available_height().max(150.0);
    let legend = crate::apps::ChartLegend::new(ui, win.block_handle);
    let mut chart = crate::response_plot::new_plot(("bd_xy_plot", win.block_handle))
        .height(plot_h)
        .legend(legend.place())
        .label_formatter(hover_values)
        .x_axis_label(&x_name)
        .y_axis_label(&y_name)
        .x_axis_formatter(|mark, _| format_axis_tick(mark))
        .y_axis_formatter(|mark, _| format_axis_tick(mark))
        .auto_bounds(auto_xy)
        .show_background(false);
    if let (Some(a), Some(b)) = (xmin, xmax)
        && a.is_finite()
        && b.is_finite()
        && a < b
    {
        chart = chart.include_x(a).include_x(b);
    } else if !pts.is_empty() {
        let first = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let last = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        chart = legend.beside(chart, [first, last]);
    }
    if let (Some(a), Some(b)) = (ymin, ymax)
        && a.is_finite()
        && b.is_finite()
        && a < b
    {
        chart = chart.include_y(a).include_y(b);
    }
    let is_empty = pts.is_empty();
    let p = tokens::palette(ui.ctx());
    let plot_resp = chart.show_box_zoom(ui, |plot_ui| {
        if force_bounds {
            plot_ui.set_auto_bounds(auto_xy);
        }
        if !pts.is_empty() {
            plot_ui.line(
                egui_plot::Line::new(legend_label, pts)
                    .color(palette_color(0))
                    .width(1.5),
            );
        }
        legend
    });
    plot_resp.inner.settle(ui, &plot_resp.transform);
    if is_empty {
        paint_empty_plot_hint(ui, plot_resp.response.rect, "Run the model to see data", p);
    }
    win.reset_view = false;
}

/// The curve of one signal over time: straight lines from sample to sample,
/// or steps for a signal that keeps its value until the next sample.
pub(super) struct SignalLine {
    line: egui_plot::Line<'static>,
    /// The points are sample, corner, sample, corner, ..., sample.
    steps: bool,
}
impl SignalLine {
    pub(super) fn new(
        name: impl Into<String>,
        samples: &[[f64; 2]],
        held: bool,
        color: Color32,
    ) -> Self {
        let points = if held {
            step_points(samples)
        } else {
            samples.to_vec()
        };
        Self {
            line: egui_plot::Line::new(name, points).color(color).width(1.5),
            steps: held,
        }
    }
    pub(super) fn dashed(mut self) -> Self {
        self.line = self.line.style(egui_plot::LineStyle::dashed_dense());
        self
    }
    /// Draws it, and lists it in the legend, unless it has no samples.
    pub(super) fn show(self, plot_ui: &mut egui_plot::PlotUi<'_>) {
        if !matches!(
            self.geometry(),
            PlotGeometry::Points([]) | PlotGeometry::None
        ) {
            plot_ui.add(self);
        }
    }
}
impl PlotItem for SignalLine {
    fn shapes(&self, ui: &egui::Ui, transform: &PlotTransform, shapes: &mut Vec<egui::Shape>) {
        self.line.shapes(ui, transform, shapes);
    }
    fn initialize(&mut self, range: std::ops::RangeInclusive<f64>) {
        self.line.initialize(range);
    }
    fn color(&self) -> Color32 {
        PlotItem::color(&self.line)
    }
    fn geometry(&self) -> PlotGeometry<'_> {
        self.line.geometry()
    }
    fn bounds(&self) -> egui_plot::PlotBounds {
        self.line.bounds()
    }
    fn base(&self) -> &egui_plot::PlotItemBase {
        self.line.base()
    }
    fn base_mut(&mut self) -> &mut egui_plot::PlotItemBase {
        self.line.base_mut()
    }
    /// On a step the pointer shows the sample that gave the value, never a
    /// corner: there the signal already has its next value.
    fn find_closest(
        &self,
        pointer: egui::Pos2,
        transform: &PlotTransform,
    ) -> Option<egui_plot::ClosestElem> {
        let PlotGeometry::Points(points) = self.line.geometry() else {
            return None;
        };
        if !self.steps || points.len() < 2 {
            return self.line.find_closest(pointer, transform);
        }
        let at: Vec<egui::Pos2> = points
            .iter()
            .map(|point| transform.position_from_point(point))
            .collect();
        at.windows(2)
            .enumerate()
            .filter(|(_, ends)| ends.iter().all(|end| end.is_finite()))
            // Every part of the line is level or upright.
            .map(|(i, ends)| egui_plot::ClosestElem {
                index: i.next_multiple_of(2),
                dist_sq: egui::Rect::from_two_pos(ends[0], ends[1]).distance_sq_to_pos(pointer),
            })
            .min_by(|a, b| a.dist_sq.total_cmp(&b.dist_sq))
    }
}

/// The line of a signal that keeps its value until the next sample: before
/// each sample but the first a corner with the time of the sample and the
/// value from before.
fn step_points(samples: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut points: Vec<[f64; 2]> = samples.iter().take(1).copied().collect();
    for pair in samples.windows(2) {
        points.extend([[pair[1][0], pair[0][1]], pair[1]]);
    }
    points
}

/// The values at the mouse pointer: of the curve when it is on one, else of
/// the place.
pub(super) fn hover_values(at: &egui_plot::HoverPosition<'_>) -> Option<String> {
    let (name, point) = match at {
        egui_plot::HoverPosition::NearDataPoint {
            plot_name,
            position,
            ..
        } => (*plot_name, *position),
        egui_plot::HoverPosition::Elsewhere { position } => ("", *position),
    };
    let line = if name.is_empty() { "" } else { "\n" };
    Some(format!(
        "{name}{line}x = {}\ny = {}",
        crate::figure_view::hover_number(point.x),
        crate::figure_view::hover_number(point.y)
    ))
}

pub(super) fn paint_empty_plot_hint(
    ui: &egui::Ui,
    rect: egui::Rect,
    text: &str,
    p: &tokens::Palette,
) {
    let font = egui::FontId::proportional(tokens::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, p.text_muted);
    let pos = egui::pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    let backing =
        egui::Rect::from_min_size(pos, galley.size()).expand2(egui::vec2(tokens::S, tokens::XS));
    ui.painter()
        .rect_filled(backing, tokens::CHIP_RADIUS as f32, p.surface);
    ui.painter().galley(pos, galley, p.text_muted);
}

/// Decimates element `elem` of a `(t, values)` trace (with `width` elements
/// per sample) to at most `max_points` points using peak-preserving min-max
/// buckets so spikes and endpoints stay exact.
pub fn decimate_trace_element(
    t: &VecDeque<f64>,
    values: &VecDeque<f64>,
    width: usize,
    elem: usize,
    max_points: usize,
) -> Vec<[f64; 2]> {
    decimate_deque_element(t, values, width, elem, max_points)
}

/// Pairs scalar (or first-element) X and Y trace buffers into at most
/// `max_points` `[x, y]` points, always preserving first and last samples.
#[cfg(test)]
pub fn decimate_xy(
    xs: &VecDeque<f64>,
    xw: usize,
    ys: &VecDeque<f64>,
    yw: usize,
    max_points: usize,
) -> Vec<[f64; 2]> {
    matrust::blocksim::live::decimate_xy_deques(xs, xw, ys, yw, max_points)
}

/// Formats `values` as a column vector using the Command Window's numeric
/// display formatter (`format short` by default).
pub fn format_display_values(values: &[f64], format_param: &str) -> String {
    if values.is_empty() {
        return String::new();
    }
    let fmt = match format_param.trim().to_ascii_lowercase().as_str() {
        "long" => DisplayFormat {
            long: true,
            notation: Notation::Fixed,
            compact: true,
            ..DisplayFormat::default()
        },
        "short_e" => DisplayFormat {
            long: false,
            notation: Notation::Scientific,
            compact: true,
            ..DisplayFormat::default()
        },
        "long_e" => DisplayFormat {
            long: true,
            notation: Notation::Scientific,
            compact: true,
            ..DisplayFormat::default()
        },
        _ => DisplayFormat {
            long: false,
            notation: Notation::Fixed,
            compact: true,
            ..DisplayFormat::default()
        },
    };
    let Ok(m) = Matrix::from_column_slice(values.len(), 1, values) else {
        return String::new();
    };
    disp(&Array::Numeric(m), &fmt)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn scope_time_bounds(
    trace: Option<&DecimatedTrace>,
    sim_time: f64,
    time_range: Option<f64>,
) -> Option<(f64, f64)> {
    let first_t = trace.and_then(|tr| tr.first_t);
    let last_t = trace.and_then(|tr| tr.last_t);
    let hi = last_t.unwrap_or(sim_time).max(sim_time);
    if let Some(range) = time_range {
        let start = first_t.unwrap_or(0.0);
        let lo = (hi - range).max(start);
        return Some((lo, lo.max(hi).max(start + range)));
    }
    let lo = first_t.unwrap_or(0.0).min(hi);
    if lo.is_finite() && hi.is_finite() {
        Some((lo, if hi > lo { hi } else { lo + 1.0 }))
    } else {
        None
    }
}

fn input_signal_name(d: &Diagram, block_idx: usize, port_1based: usize) -> String {
    let dst = PortRef {
        block: block_idx,
        port: port_1based,
        kind: PortKind::Inport,
    };
    if let Some(line) = d.lines.iter().find(|l| l.dsts.contains(&dst)) {
        let sig = d.signal(line.src);
        if !sig.name.is_empty() {
            return sig.name.clone();
        }
        if let Some(src_b) = d.blocks.get(line.src.block) {
            let n_out = super::bd_canvas::port_counts(src_b).1;
            return if n_out > 1 {
                format!("{}:{}", src_b.name, line.src.port)
            } else {
                src_b.name.clone()
            };
        }
    }
    format!("Port {port_1based}")
}

fn trace_picker_label(d: &Diagram, id: &TraceId, tr_name: &str, tr_kind: &str) -> String {
    let friendly = trace_legend_name(d, id, tr_name);
    if friendly != tr_name {
        format!("{friendly} ({tr_name})")
    } else if tr_kind == "Logged" {
        tr_name.to_string()
    } else {
        match id {
            TraceId::Sink {
                block_path,
                input_port,
            } => format!("{block_path} [port {} · {tr_kind}]", input_port + 1),
            TraceId::Logged { .. } => tr_name.to_string(),
        }
    }
}

fn trace_legend_name(d: &Diagram, id: &TraceId, tr_name: &str) -> String {
    if let TraceId::Logged {
        block_path,
        output_port,
    } = id
        && let Some(bi) = (0..d.blocks.len()).find(|&i| d.block_path(i) == *block_path)
    {
        let sig = d.signal(PortRef {
            block: bi,
            port: output_port + 1,
            kind: PortKind::Outport,
        });
        if !sig.name.is_empty() {
            return sig.name.clone();
        }
    }
    tr_name.to_string()
}

fn palette_color(idx: usize) -> Color32 {
    let [r, g, b] = matrust::plot::COLORS[idx % matrust::plot::COLORS.len()];
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd_canvas;
    use crate::bd_edit;
    use crate::bd_view::BdView;
    use eframe::egui::{Pos2, Vec2};
    use matrust::BlocksimExt;
    use matrust::Engine;

    const SIZE: Vec2 = Vec2::new(1280., 800.);

    fn setup(code: &str) -> (Engine, BdView) {
        let mut e = Engine::default();
        e.execute(code)
            .unwrap_or_else(|err| panic!("{code}: {err}"));
        let mut v = BdView::default();
        v.open = true;
        v.show_model("m");
        sync(&mut e, &mut v);
        (e, v)
    }

    fn sync(e: &mut Engine, v: &mut BdView) {
        if let Some((name, since)) = v.take_wanted() {
            v.receive(e.blocksim_snapshot(name.as_deref(), since));
        }
    }

    fn frame(ctx: &egui::Context, v: &mut BdView, events: Vec<egui::Event>) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, SIZE)),
                events,
                ..Default::default()
            },
            |ui| v.ui(ui),
        )
    }

    fn frame_at(
        ctx: &egui::Context,
        v: &mut BdView,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, SIZE)),
                events,
                ..Default::default()
            },
            |ui| v.ui(ui),
        )
    }

    fn click_btn(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn block_center(v: &BdView, name: &str) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let rect = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, &v.parent());
        let i = d.block_in(&v.parent(), name).unwrap();
        let c = bd_canvas::shown_rect(d, &blocks, i).center();
        v.camera.to_screen(rect.min, [c.x as f64, c.y as f64])
    }

    fn double_click_block(ctx: &egui::Context, v: &mut BdView, name: &str) {
        let pos = block_center(v, name);
        frame_at(ctx, v, vec![egui::Event::PointerMoved(pos)], 0.0);
        frame_at(
            ctx,
            v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            0.05,
        );
        frame_at(
            ctx,
            v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
            0.12,
        );
        frame_at(ctx, v, vec![], 0.2);
    }

    fn run_live_direct(e: &mut Engine, v: &mut BdView, model: &str) {
        let live = e.blocksim_live(model).unwrap();
        v.attach_live(model, live.clone());
        let res = e.execute(&format!(
            "set_param({}, 'SimulationCommand', 'start');",
            bd_edit::matlab_char(model)
        ));
        let rev = e.blocksim_snapshot(None, 0).revision;
        v.receive_run(
            model,
            Some(live),
            res.as_ref().err().map(String::as_str),
            rev,
        );
    }

    fn numeric_vec(e: &mut Engine, expr: &str) -> Vec<f64> {
        e.execute(&format!("v__ = double({expr});")).unwrap();
        match e.array("v__") {
            Some(Array::Numeric(m)) => m.data().to_vec(),
            other => panic!("{expr} not numeric: {other:?}"),
        }
    }

    fn text_center(out: &egui::FullOutput, needle: &str) -> Option<Pos2> {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == needle => {
                Some(s.shape.visual_bounding_rect().center())
            }
            _ => None,
        })
    }

    fn rendered_texts(out: &egui::FullOutput) -> Vec<String> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bd_e_scope_window_shows_live_trace() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','2','Frequency','1.5','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_block('simulink/Sinks/Out1','m/Out','Position',[220 180 280 220]);
             l = add_line('m','Sine/1','Scope/1');
             set_param(l,'Name','wave_sig');
             add_line('m','Sine/1','Out/1');
             set_param('m','Solver','ode4','FixedStep','0.05','StopTime','1','SaveFormat','Array');",
        );
        // Reference values from headless `sim`.
        e.execute("ref = sim('m');").unwrap();
        let ref_t = numeric_vec(&mut e, "ref.tout");
        let ref_y = numeric_vec(&mut e, "ref.yout");
        let ref_last_t = *ref_t.last().unwrap();
        let ref_last_y = *ref_y.last().unwrap();

        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "Scope");
        assert!(
            !v.params.is_open(),
            "double-clicking Scope opens Scope window, not Block Parameters"
        );
        let scope_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("Scope").unwrap()]
        .handle
        .to_bits();
        assert!(v.scopes.window_for(scope_h).is_some());

        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let win = v.scopes.window_for(scope_h).unwrap();
        assert_eq!(win.kind, SinkWindowKind::Scope);
        assert_eq!(win.last_series.len(), 1);
        assert_eq!(win.last_series[0].label, "wave_sig");
        let pts = &win.last_series[0].points;
        assert_eq!(pts.len(), ref_t.len());
        let [got_t, got_y] = *pts.last().unwrap();
        assert!(
            (got_t - ref_last_t).abs() < 1e-12,
            "t={got_t} vs {ref_last_t}"
        );
        assert!(
            (got_y - ref_last_y).abs() < 1e-12,
            "y={got_y} vs {ref_last_y}"
        );
    }

    /// The curves drawn in `colour`, each with its points on the screen.
    fn drawn(out: &egui::FullOutput, colour: Color32) -> Vec<Vec<Pos2>> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Path(p)
                    if p.stroke.color == egui::epaint::ColorMode::Solid(colour) =>
                {
                    Some(p.points.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Fault 344: the line went slanted from sample to sample, although a
    /// signal with a sample time keeps its value between them.
    #[test]
    fn a_signal_with_a_sample_time_is_drawn_in_stairs() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 80 120]);
             add_block('simulink/Discrete/Zero-Order Hold','m/Hold','SampleTime','1','Position',[120 80 160 120]);
             add_block('simulink/Math Operations/Gain','m/Double','Gain','2','Position',[200 80 240 120]);
             add_block('simulink/Sinks/Scope','m/Steps','Position',[280 80 320 120]);
             add_block('simulink/Sinks/Scope','m/Ramp','Position',[280 180 320 220]);
             add_line('m','Clock/1','Hold/1'); add_line('m','Hold/1','Double/1');
             add_line('m','Double/1','Steps/1'); add_line('m','Clock/1','Ramp/1');
             set_param('m','Solver','ode1','FixedStep','1','StopTime','3');",
        );
        v.library.open = false;
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        let show = |v: &mut BdView, name: &str| {
            let d = v.diagram.clone().unwrap();
            v.scopes.windows.clear();
            assert!(v.scopes.open(&d, d.block_index(name).unwrap()));
            // The window fades in.
            (0..20).for_each(|_| drop(frame(&ctx, v, vec![])));
            frame(&ctx, v, vec![])
        };
        // 2*floor(t), and t itself: the samples are the ones of the run.
        let out = show(&mut v, "Ramp");
        let series = &v.scopes.windows[0].last_series[0];
        assert_eq!(series.points, [[0., 0.], [1., 1.], [2., 2.], [3., 3.]]);
        assert!(!series.held);
        let ramp = drawn(&out, palette_color(0));
        assert_eq!(ramp.len(), 1, "{ramp:?}");
        assert_eq!(ramp[0].len(), 4);

        let out = show(&mut v, "Steps");
        let series = &v.scopes.windows[0].last_series[0];
        assert_eq!(series.points, [[0., 0.], [1., 2.], [2., 4.], [3., 6.]]);
        assert!(series.held);
        let steps = drawn(&out, palette_color(0));
        assert_eq!(steps.len(), 1, "{steps:?}");
        let steps = &steps[0];
        assert_eq!(steps.len(), 7);
        for (i, part) in steps.windows(2).enumerate() {
            if i % 2 == 0 {
                assert_eq!(part[0].y, part[1].y, "{steps:?}");
                assert!(part[0].x < part[1].x, "{steps:?}");
            } else {
                assert_eq!(part[0].x, part[1].x, "{steps:?}");
                assert!(part[0].y > part[1].y, "{steps:?}");
            }
        }

        // The pointer shows the value the step stands for, also at its end.
        let at_end = steps[2].lerp(steps[3], 0.9);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(at_end)]);
        let texts = rendered_texts(&frame(&ctx, &mut v, vec![]));
        assert!(
            texts.iter().any(|t| t.ends_with("\nx = 1\ny = 2")),
            "{texts:?}"
        );
    }

    /// Discrete rates that do not fit into one another give a signal that
    /// changes at the hits of both, and only there.
    #[test]
    fn signals_know_whether_they_keep_their_value() {
        let (mut e, _) = setup(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Wave');
             add_block('simulink/Discrete/Zero-Order Hold','m/Two','SampleTime','2');
             add_block('simulink/Discrete/Zero-Order Hold','m/Three','SampleTime','3');
             add_block('simulink/Math Operations/Sum','m/Both');
             add_block('simulink/Math Operations/Sum','m/Mixed');
             add_block('simulink/Sources/Constant','m/Fixed');
             add_block('simulink/Sinks/Scope','m/Out','NumInputPorts','5');
             add_line('m','Wave/1','Two/1'); add_line('m','Wave/1','Three/1');
             add_line('m','Two/1','Both/1'); add_line('m','Three/1','Both/2');
             add_line('m','Two/1','Mixed/1'); add_line('m','Wave/1','Mixed/2');
             add_line('m','Two/1','Out/1'); add_line('m','Both/1','Out/2');
             add_line('m','Mixed/1','Out/3'); add_line('m','Wave/1','Out/4');
             add_line('m','Fixed/1','Out/5');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','6');
             sim('m');",
        );
        let live = e.blocksim_live("m").unwrap();
        e.execute("set_param('m','SimulationCommand','start');")
            .unwrap();
        let held: Vec<bool> = live.specs().iter().map(|s| s.held).collect();
        assert_eq!(held, [true, true, false, false, false]);
    }

    #[test]
    fn bd_e_display_shows_final_value_matching_displayed_value() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','[1.5; -2.25; 3]','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Display','m/D','Position',[220 80 280 120]);
             add_line('m','C/1','D/1');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "D");
        assert!(!v.params.is_open());

        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let disp_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("D").unwrap()]
        .handle
        .to_bits();
        let win = v.scopes.window_for(disp_h).unwrap();
        let expected = numeric_vec(&mut e, "get_param('m/D','DisplayedValue')");
        assert_eq!(win.last_display_values, expected);
        let expected_text = format_display_values(&expected, "short");
        assert_eq!(win.last_display_text, expected_text);
        assert_eq!(
            win.last_display_text.lines().count(),
            3,
            "vector renders as a column: {:?}",
            win.last_display_text
        );
        assert!(win.last_display_text.contains("1.5000"));
        assert!(win.last_display_text.contains("-2.2500"));
        assert!(win.last_display_text.contains("3.0000"));
    }

    #[test]
    fn bd_e_floating_scope_picks_signal() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','3','Frequency','1','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Terminator','m/Term','Position',[220 80 280 120]);
             add_block('simulink/Sinks/Floating Scope','m/FS','Position',[220 180 280 220]);
             add_line('m','Sine/1','Term/1');
             ph = get_param('m/Sine','PortHandles');
             set_param(ph.Outport(1),'DataLogging','on','Name','sine_logged');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "FS");
        run_live_direct(&mut e, &mut v, "m");
        let out = frame(&ctx, &mut v, vec![]);

        let fs_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("FS").unwrap()]
        .handle
        .to_bits();
        {
            let win = v.scopes.window_for(fs_h).unwrap();
            assert_eq!(win.kind, SinkWindowKind::FloatingScope);
            assert!(
                win.available_traces.iter().any(|n| n == "m/Sine:1"),
                "picker lists logged trace: {:?}",
                win.available_traces
            );
            assert!(win.last_series.is_empty(), "nothing plotted before picking");
        }

        // Click the picker checkbox for sine_logged.
        let label = "sine_logged (m/Sine:1)";
        let pos = text_center(&out, label).unwrap_or_else(|| {
            let out2 = frame(&ctx, &mut v, vec![]);
            text_center(&out2, label).unwrap_or_else(|| {
                panic!(
                    "picker label {label:?} not found in {:?}",
                    rendered_texts(&out2)
                )
            })
        });
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
        );
        frame(&ctx, &mut v, vec![]);

        let win = v.scopes.window_for(fs_h).unwrap();
        assert_eq!(win.selected_traces, vec!["m/Sine:1"]);
        assert_eq!(win.last_series.len(), 1);
        assert_eq!(win.last_series[0].label, "sine_logged");
        let [t_end, y_end] = *win.last_series[0].points.last().unwrap();
        assert!((t_end - 1.0).abs() < 1e-12);
        assert!((y_end - 3.0 * 1.0_f64.sin()).abs() < 1e-12);
    }

    #[test]
    fn bd_e_xy_graph_plots_x_vs_y() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Cos','Amplitude','1','Frequency','1','Phase','pi/2','Position',[40 40 100 80]);
             add_block('simulink/Sources/Sine Wave','m/Sin','Amplitude','1','Frequency','1','Phase','0','Position',[40 140 100 180]);
             add_block('simulink/Sinks/XY Graph','m/XY','Position',[240 80 300 140]);
             add_line('m','Cos/1','XY/1');
             add_line('m','Sin/1','XY/2');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "XY");
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let xy_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("XY").unwrap()]
        .handle
        .to_bits();
        let win = v.scopes.window_for(xy_h).unwrap();
        assert_eq!(win.kind, SinkWindowKind::XyGraph);
        assert_eq!(win.last_series.len(), 1);
        let pts = &win.last_series[0].points;
        assert_eq!(pts.len(), 11);
        assert!((pts[0][0] - 1.0).abs() < 1e-12 && pts[0][1].abs() < 1e-12);
        let [x_end, y_end] = *pts.last().unwrap();
        assert!((x_end - 1.0_f64.cos()).abs() < 1e-12);
        assert!((y_end - 1.0_f64.sin()).abs() < 1e-12);
    }

    #[test]
    fn bd_e_decimation_caps_at_2000_points() {
        // Direct unit check on a 10,000-sample signal with a sharp spike.
        let n = 10_000usize;
        let mut t = VecDeque::with_capacity(n);
        let mut vals = VecDeque::with_capacity(n);
        for i in 0..n {
            t.push_back(i as f64 * 1e-3);
            vals.push_back(if i == 4321 {
                99.0
            } else {
                (i as f64 * 0.01).sin()
            });
        }
        let dec = decimate_trace_element(&t, &vals, 1, 0, MAX_PLOT_POINTS);
        assert!(dec.len() <= MAX_PLOT_POINTS, "len={}", dec.len());
        assert_eq!(dec.first().unwrap()[0], 0.0);
        assert_eq!(dec.last().unwrap()[0], (n - 1) as f64 * 1e-3);
        assert!(
            dec.iter().any(|p| (p[1] - 99.0).abs() < 1e-12),
            "peak-preserving decimation keeps the spike"
        );
        let dec_xy = decimate_xy(&t, 1, &vals, 1, MAX_PLOT_POINTS);
        assert!(dec_xy.len() <= MAX_PLOT_POINTS);

        // End-to-end Scope window check with 5,001 samples in Live.
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[220 80 280 120]);
             add_line('m','C/1','S/1');
             set_param('m','Solver','ode1','FixedStep','0.0002','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "S");
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let s_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("S").unwrap()]
        .handle
        .to_bits();
        let win = v.scopes.window_for(s_h).unwrap();
        let live_n = v.run.live().unwrap().snapshot()[0].t.len();
        assert!(live_n > MAX_PLOT_POINTS, "live trace has {live_n} samples");
        let plotted_n = win.last_series[0].points.len();
        assert!(
            plotted_n > 0 && plotted_n <= MAX_PLOT_POINTS,
            "plotted {plotted_n} points exceeds {MAX_PLOT_POINTS}"
        );
        assert!((win.last_series[0].points.last().unwrap()[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn bd_e_second_run_clears_window() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','5','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[220 80 280 120]);
             add_block('simulink/Sinks/Display','m/D','Position',[220 180 280 220]);
             add_line('m','C/1','S/1');
             add_line('m','C/1','D/1');
             set_param('m','Solver','ode4','FixedStep','0.2','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "S");
        // Open Display as well so both Scope and Display are verified to clear.
        let d_idx = v.diagram.as_ref().unwrap().block_index("D").unwrap();
        let d_snap = v.diagram.clone().unwrap();
        assert!(v.scopes.open(&d_snap, d_idx));
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let s_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("S").unwrap()]
        .handle
        .to_bits();
        let d_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("D").unwrap()]
        .handle
        .to_bits();
        // Final data retained after run 1 stops.
        assert_eq!(
            v.scopes.window_for(s_h).unwrap().last_series[0]
                .points
                .last()
                .unwrap()[1],
            5.0
        );
        assert_eq!(
            v.scopes.window_for(d_h).unwrap().last_display_values,
            vec![5.0]
        );

        // Requesting a second run immediately clears both windows.
        assert!(v.request_run());
        assert!(v.scopes.window_for(s_h).unwrap().last_series.is_empty());
        assert!(
            v.scopes
                .window_for(d_h)
                .unwrap()
                .last_display_values
                .is_empty()
        );
        frame(&ctx, &mut v, vec![]);
        assert!(
            v.scopes.window_for(s_h).unwrap().last_series.is_empty(),
            "cleared window stays empty while new run has not started stepping"
        );

        // Execute the second run with a new constant value -> new data populates.
        e.execute("set_param('m/C','Value','9');").unwrap();
        let model = v.take_pending_run().unwrap();
        run_live_direct(&mut e, &mut v, &model);
        frame(&ctx, &mut v, vec![]);
        assert_eq!(
            v.scopes.window_for(s_h).unwrap().last_series[0]
                .points
                .last()
                .unwrap()[1],
            9.0
        );
        assert_eq!(
            v.scopes.window_for(d_h).unwrap().last_display_values,
            vec![9.0]
        );
    }

    #[test]
    fn bd_e_windows_close_with_model_and_context_menu_opens_params() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sinks/Scope','m/S','Position',[200 80 260 120]);
             add_block('simulink/Sinks/Display','m/D','Position',[200 180 260 220]);",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);

        // Double-click opens Scope window, not params.
        double_click_block(&ctx, &mut v, "S");
        assert_eq!(v.scopes.windows.len(), 1);
        assert!(!v.params.is_open());

        // Right-click on Scope -> Block Parameters still opens params dialog.
        let pos = block_center(&v, "S");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pos)]);
        let out = frame(
            &ctx,
            &mut v,
            vec![
                click_btn(pos, egui::PointerButton::Secondary, true),
                click_btn(pos, egui::PointerButton::Secondary, false),
            ],
        );
        let item_pos = text_center(&out, "Block Parameters").unwrap_or_else(|| {
            let out2 = frame(&ctx, &mut v, vec![]);
            text_center(&out2, "Block Parameters").expect("Block Parameters context menu item")
        });
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(item_pos)]);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(item_pos, egui::PointerButton::Primary, true),
                click_btn(item_pos, egui::PointerButton::Primary, false),
            ],
        );
        frame(&ctx, &mut v, vec![]);
        assert!(
            v.params.is_open(),
            "context menu opens Block Parameters for Scope"
        );
        v.params.close();

        // Enter on selected Display opens Block Parameters (preserves d keyboard rule).
        let d_pos = block_center(&v, "D");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(d_pos)]);
        frame(
            &ctx,
            &mut v,
            vec![
                click_btn(d_pos, egui::PointerButton::Primary, true),
                click_btn(d_pos, egui::PointerButton::Primary, false),
            ],
        );
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            v.params.is_open(),
            "Enter on selected block still opens Block Parameters"
        );

        // Closing the model closes all open sink windows.
        e.execute("close_system('m',0);").unwrap();
        v.refresh();
        sync(&mut e, &mut v);
        assert!(
            v.scopes.windows.is_empty(),
            "sink windows close with the model"
        );
    }

    #[test]
    fn bd_fxr_c_20_display_window_matches_engine_displayed_value() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Display','m/D','SampleTime','1','Position',[220 80 280 120]);
             add_line('m','Clock/1','D/1');
             set_param('m','Solver','ode1','FixedStep','0.1','StopTime','1.5');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "D");
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let expected = numeric_vec(&mut e, "get_param('m/D','DisplayedValue')");
        assert_eq!(expected, vec![1.0]);
        let d_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("D").unwrap()]
        .handle
        .to_bits();
        let win = v.scopes.window_for(d_h).expect("Display window open");
        assert_eq!(win.last_display_values, expected);
        assert_eq!(win.last_display_time, Some(1.0));
    }

    #[test]
    fn bd_fxr_c_21_scope_names_with_colon_do_not_alias() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C1','Value','11','Position',[40 40 100 70]);
             add_block('simulink/Sources/Constant','m/C2','Value','22','Position',[40 100 100 130]);
             add_block('simulink/Sources/Constant','m/C3','Value','33','Position',[40 180 100 210]);
             add_block('simulink/Sinks/Scope','m/S','NumInputPorts','2','Position',[220 50 280 120]);
             add_block('simulink/Sinks/Scope','m/S:2','NumInputPorts','1','Position',[220 180 280 210]);
             add_line('m','C1/1','S/1');
             add_line('m','C2/1','S/2');
             add_line('m','C3/1','S:2/1');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        let d_snap = v.diagram.clone().unwrap();
        let s_idx = d_snap.block_index("S").unwrap();
        let s2_idx = d_snap.block_index("S:2").unwrap();
        assert!(v.scopes.open(&d_snap, s_idx));
        assert!(v.scopes.open(&d_snap, s2_idx));

        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let s_win = v
            .scopes
            .window_for(d_snap.blocks[s_idx].handle.to_bits())
            .expect("Scope S open");
        let s2_win = v
            .scopes
            .window_for(d_snap.blocks[s2_idx].handle.to_bits())
            .expect("Scope S:2 open");
        assert_eq!(s_win.last_series.len(), 2);
        assert_eq!(s_win.last_series[0].points.last().unwrap()[1], 11.0);
        assert_eq!(s_win.last_series[1].points.last().unwrap()[1], 22.0);
        assert_eq!(s2_win.last_series.len(), 1);
        assert_eq!(s2_win.last_series[0].points.last().unwrap()[1], 33.0);
    }

    #[test]
    fn bd_fxr_c_22_wide_scope_bounds_plotted_channels() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1:48','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[220 80 280 120]);
             add_line('m','C/1','S/1');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        double_click_block(&ctx, &mut v, "S");
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let s_h = v.diagram.as_ref().unwrap().blocks
            [v.diagram.as_ref().unwrap().block_index("S").unwrap()]
        .handle
        .to_bits();
        let win = v.scopes.window_for(s_h).expect("Scope open");
        assert_eq!(win.last_series.len(), MAX_PLOT_CHANNELS);
        assert_eq!(win.omitted_channels, 48 - MAX_PLOT_CHANNELS);
    }

    #[test]
    fn bd_u1_m2_scope_opens_below_toolbar_and_stays_constrained() {
        for (w, h) in [(1280.0_f32, 800.0_f32), (800.0, 600.0), (640.0, 520.0)] {
            let (mut _e, mut v) = setup(
                "new_system('m');
                 add_block('simulink/Sources/Constant','m/C','Position',[40 80 100 120]);
                 add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
                 add_line('m','C/1','Scope/1');",
            );
            let ctx = egui::Context::default();
            let run_size = |v: &mut BdView| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                };
                crate::headless::run(&ctx, input, |ui| v.ui(ui))
            };
            run_size(&mut v);
            let d = v.diagram.clone().unwrap();
            let s_idx = d.block_index("Scope").unwrap();
            let s_h = d.blocks[s_idx].handle.to_bits();
            assert!(v.scopes.open(&d, s_idx));
            run_size(&mut v);
            run_size(&mut v);

            let canvas = v.canvas_rect.expect("canvas_rect");
            let scope_rect = v
                .scopes
                .window_for(s_h)
                .and_then(|win| win.last_rect)
                .expect("Scope window rect");
            assert!(
                scope_rect.top() >= canvas.top() - 0.5,
                "at {w}x{h} Scope top ({}) must sit below toolbar (canvas top {})",
                scope_rect.top(),
                canvas.top()
            );
            assert!(
                scope_rect.right() <= w + 1.0 && scope_rect.left() >= -1.0,
                "at {w}x{h} Scope rect {scope_rect:?} must stay inside window"
            );
        }
    }

    #[test]
    fn bd_u1_n2_scope_title_drops_duplicate_kind_prefix() {
        assert_eq!(sink_window_title(SinkWindowKind::Scope, "Scope"), "Scope");
        assert_eq!(
            sink_window_title(SinkWindowKind::Display, "Display"),
            "Display"
        );
        assert_eq!(
            sink_window_title(SinkWindowKind::Scope, "LiveScope"),
            "Scope \u{b7} LiveScope"
        );
        assert_eq!(
            sink_window_title(SinkWindowKind::Scope, "Scope1"),
            "Scope \u{b7} Scope1"
        );

        let (mut _e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        let d = v.diagram.clone().unwrap();
        assert!(v.scopes.open(&d, d.block_index("Scope").unwrap()));
        let out = frame(&ctx, &mut v, vec![]);
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            !texts.iter().any(|t| t == "Scope \u{b7} Scope"),
            "duplicate 'Scope · Scope' title must not appear: {texts:?}"
        );
    }

    #[test]
    fn bd_u1_n11_scope_axis_ticks_use_short_scientific_form() {
        let mk = |value, step_size| egui_plot::GridMark { value, step_size };
        assert_eq!(format_axis_tick(mk(7_040_000.0, 10_000.0)), "7.04e6");
        assert_eq!(format_axis_tick(mk(7_130_000.0, 10_000.0)), "7.13e6");
        assert_eq!(format_axis_tick(mk(0.0, 1.0)), "0");
        assert_eq!(format_axis_tick(mk(282.0, 1.0)), "282");
        assert_eq!(format_axis_tick(mk(1.5e-5, 1e-6)), "1.5e-5");

        // Render a Scope with large time values around 7.04e6 and check no raw 7040000 tick appears.
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_line('m','C/1','Scope/1');
             set_param('m','Solver','ode1','StartTime','7040000','StopTime','7060000','FixedStep','1000');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        let d = v.diagram.clone().unwrap();
        assert!(v.scopes.open(&d, d.block_index("Scope").unwrap()));
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        let out = frame(&ctx, &mut v, vec![]);
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("e6")),
            "Scope axis must use compact scientific ticks like 7.04e6: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("7040000") || t.contains("7050000")),
            "Scope axis must not print raw 7-digit ticks: {texts:?}"
        );
    }

    #[test]
    fn bd_u2_n9_empty_scope_shows_run_hint() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_line('m','C/1','Scope/1');
             set_param('m','Solver','ode1','StopTime','1','FixedStep','0.5');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        let d = v.diagram.clone().unwrap();
        assert!(v.scopes.open(&d, d.block_index("Scope").unwrap()));

        // Before running, empty Scope shows "Run the model to see data".
        frame(&ctx, &mut v, vec![]);
        let out_empty = frame(&ctx, &mut v, vec![]);
        let texts_empty: Vec<String> = out_empty
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            texts_empty.iter().any(|t| t == "Run the model to see data"),
            "empty Scope must display empty-plot hint: {texts_empty:?}"
        );

        // After running, Scope plots trace data and hides the empty hint.
        run_live_direct(&mut e, &mut v, "m");
        let out_run = frame(&ctx, &mut v, vec![]);
        let texts_run: Vec<String> = out_run
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            !texts_run.iter().any(|t| t == "Run the model to see data"),
            "populated Scope must hide empty-plot hint: {texts_run:?}"
        );
    }
}

/// Top-left position of a `size` window in the corner of `work` that covers
/// the least area of the `avoid` rectangles (the shown blocks); corners are
/// tried top-right, bottom-right, top-left, bottom-left, so ties keep the
/// top-right default. `cascade` shifts each further window inwards.
pub(crate) fn quiet_corner(
    work: egui::Rect,
    size: egui::Vec2,
    avoid: &[egui::Rect],
    cascade: f32,
) -> egui::Pos2 {
    let left = work.left() + 8.0;
    let right = (work.right() - size.x - 12.0).max(left);
    let top = work.top() + 8.0;
    let bottom = (work.bottom() - size.y - 8.0).max(top);
    let corners = [
        (egui::pos2(right, top), egui::vec2(-cascade, cascade)),
        (egui::pos2(right, bottom), egui::vec2(-cascade, -cascade)),
        (egui::pos2(left, top), egui::vec2(cascade, cascade)),
        (egui::pos2(left, bottom), egui::vec2(cascade, -cascade)),
    ];
    let covered = |at: egui::Pos2| -> f32 {
        let r = egui::Rect::from_min_size(at, size);
        avoid
            .iter()
            .map(|b| {
                let i = r.intersect(*b);
                if i.is_positive() { i.area() } else { 0.0 }
            })
            .sum()
    };
    let mut best = corners[0];
    let mut best_area = covered(best.0);
    for c in &corners[1..] {
        let area = covered(c.0);
        if area < best_area {
            best = *c;
            best_area = area;
        }
    }
    let at = best.0 + best.1;
    egui::pos2(
        at.x.clamp(left, right.max(left)),
        at.y.clamp(top, bottom.max(top)),
    )
}

#[cfg(test)]
mod quiet_corner_tests {
    use super::quiet_corner;
    use eframe::egui::{Rect, pos2, vec2};

    /// S10 (UI review 2): the Scope opens away from the blocks.
    #[test]
    fn s10_scope_opens_in_the_corner_without_blocks() {
        let work = Rect::from_min_max(pos2(0., 40.), pos2(1024., 700.));
        let size = vec2(420., 250.);
        // No blocks: top-right as before.
        assert_eq!(
            quiet_corner(work, size, &[], 0.),
            pos2(1024. - 420. - 12., 48.)
        );
        // Blocks in the top-right: the bottom-right corner is free.
        let top_right = [Rect::from_min_size(pos2(700., 60.), vec2(80., 40.))];
        assert_eq!(
            quiet_corner(work, size, &top_right, 0.),
            pos2(592., 700. - 250. - 8.)
        );
        // Blocks along the whole right side: a left corner.
        let right_side = [
            Rect::from_min_size(pos2(700., 60.), vec2(80., 40.)),
            Rect::from_min_size(pos2(700., 600.), vec2(80., 40.)),
        ];
        assert_eq!(quiet_corner(work, size, &right_side, 0.).x, 8.);
        // A cascade moves inwards and stays inside the work area.
        let p = quiet_corner(work, size, &[], 28.);
        assert_eq!(p, pos2(592. - 28., 48. + 28.));
    }
}
