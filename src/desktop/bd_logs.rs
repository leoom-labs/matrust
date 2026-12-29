//! Block Diagram signal logging viewer and port hover values (stage 3 f).
//!
//! Displays a "Logged Signals" panel listing the last completed run's logged
//! signals (from the run's `logsout` Dataset, falling back to `Live` when
//! unavailable), checkboxes to overlay checked signals in one
//! `egui_plot::Plot` (reusing `bd_scope` decimation), "Compare with previous
//! run" (dashed overlay in the same colour with a `max |diff|` readout per
//! signal), click-on-row line highlighting, a clickable plot cursor, and
//! port/line hover tooltips showing the final value (matrix signals in
//! `format short`, plus value at the plot cursor time when set).
use super::bd_edit::{EditPlan, matlab_char};
use super::bd_run::format_sim_time;
use super::bd_scope::{MAX_PLOT_POINTS, decimate_trace_element};
use super::tokens;
use crate::response_plot::BoxZoom;
use eframe::egui::{self, Color32, Pos2, RichText};
use matrust::LoggedSignal;
use matrust::blocksim::diagram::{Diagram, PortKind, PortRef};
use matrust::blocksim::live::Live;
use matrust::blocksim::signal::Dims;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Default height of the resizable Logged Signals bottom panel.
const DEFAULT_PANEL_HEIGHT: f32 = 240.0;

/// One logged signal captured from a completed simulation run.
#[derive(Clone, Debug)]
pub struct LoggedSignalData {
    /// Stable lookup key `"{block_path}:{port}"` (1-based output/state port).
    pub key: String,
    /// Signal name from `SignalProps::name` (empty if unnamed).
    pub name: String,
    /// Full Simulink block path (e.g. `"m/Gain"`).
    pub block_path: String,
    /// 1-based port index on the block.
    pub port: usize,
    /// Number of scalar elements per sample.
    pub width: usize,
    /// Human-readable dimensions string (e.g. `"[1]"`, `"[3]"`, `"[2 3]"`).
    pub dims: String,
    /// Real Simulink signal shape (`Dims::Vector(w)` or `Dims::Matrix(r, c)`).
    pub shape: Dims,
    /// The signal keeps its value from one sample to the next, see
    /// [`TraceSpec::held`](matrust::blocksim::live::TraceSpec::held).
    pub held: bool,
    /// Sample timestamps.
    pub t: VecDeque<f64>,
    /// Flattened sample values (`width` values per timestamp, column-major per sample).
    pub values: VecDeque<f64>,
}

/// One non-logged Live sink trace (Scope / Display / XY Graph) captured from a
/// completed simulation run, indexed back to the source port(s) that drive it
/// for port value on hover.
#[derive(Clone, Debug)]
pub struct SinkTraceData {
    /// Source port keys (`"{block_path}:{port}"`) feeding this sink input.
    pub source_keys: Vec<String>,
    /// Number of scalar elements per sample.
    pub width: usize,
    /// See [`LoggedSignalData::held`].
    pub held: bool,
    /// Sample timestamps.
    pub t: VecDeque<f64>,
    /// Flattened sample values (`width` values per timestamp).
    pub values: VecDeque<f64>,
}

/// Captured signal data of one finished simulation run.
#[derive(Clone, Debug, Default)]
pub struct RunData {
    pub logged: Vec<LoggedSignalData>,
    pub sink_traces: Vec<SinkTraceData>,
}

/// One decimated series rendered on the Logged Signals plot (exposed for tests).
#[derive(Clone, Debug, PartialEq)]
pub struct PlottedLogSeries {
    pub key: String,
    pub label: String,
    pub is_previous: bool,
    pub color: Color32,
    /// The samples.
    pub points: Vec<[f64; 2]>,
    /// Drawn in steps, see [`LoggedSignalData::held`].
    pub held: bool,
}

/// Action emitted by the Logged Signals panel to `BdView`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogsAction {
    /// User clicked a signal row; highlight the corresponding line on the canvas
    /// (and navigate to its parent system if it lives in another subsystem).
    HighlightSignal { block_path: String, port: usize },
}

/// What the panel keeps of an open model while another one is shown: its last
/// two runs and what the user chose for them.
#[derive(Default)]
struct ModelRuns {
    current: Option<RunData>,
    previous: Option<RunData>,
    checked: Vec<String>,
    seen_keys: BTreeSet<String>,
    highlighted_key: Option<String>,
    cursor_time: Option<f64>,
}

/// State of the Logged Signals panel and run-to-run comparison.
pub struct BdLogs {
    /// Whether the Logged Signals panel is visible.
    pub open: bool,
    /// Resizable panel height in points.
    pub height: f32,
    /// Model name the stored runs belong to.
    model: Option<String>,
    /// The runs of the open models that are not shown, by name.
    others: BTreeMap<String, ModelRuns>,
    /// Signal data from the most recent completed run.
    pub current: Option<RunData>,
    /// Signal data from the run before `current` (replaced on each new run).
    pub previous: Option<RunData>,
    /// Keys (`"{block_path}:{port}"`) checked for plotting.
    pub checked: Vec<String>,
    /// Keys already seen in a completed run for the current model, so newly
    /// logged signals are ticked by default while preserving manual unticks.
    seen_keys: BTreeSet<String>,
    /// Whether to overlay the previous run (dashed, same colour) with `max |diff|`.
    pub compare_previous: bool,
    /// Key of the currently highlighted signal row (highlights the canvas line).
    pub highlighted_key: Option<String>,
    /// Plot cursor time in seconds, set by clicking on the logs plot.
    pub cursor_time: Option<f64>,
    /// Autoscale Y axis on the logs plot.
    pub autoscale_y: bool,
    /// One-shot plot bounds reset.
    pub reset_view: bool,
    /// Plotted series from the most recent frame (for tests/inspection).
    pub last_series: Vec<PlottedLogSeries>,
    /// Computed `max |diff|` per signal key from the most recent compare frame.
    pub last_diffs: Vec<(String, f64)>,
    #[cfg(test)]
    pub last_list_rect: Option<egui::Rect>,
    #[cfg(test)]
    pub last_plot_rect: Option<egui::Rect>,
}

impl Default for BdLogs {
    fn default() -> Self {
        Self {
            open: false,
            height: DEFAULT_PANEL_HEIGHT,
            model: None,
            others: BTreeMap::new(),
            current: None,
            previous: None,
            checked: Vec::new(),
            seen_keys: BTreeSet::new(),
            compare_previous: false,
            highlighted_key: None,
            cursor_time: None,
            autoscale_y: true,
            reset_view: true,
            last_series: Vec::new(),
            last_diffs: Vec::new(),
            #[cfg(test)]
            last_list_rect: None,
            #[cfg(test)]
            last_plot_rect: None,
        }
    }
}

impl BdLogs {
    /// Clears captured run data and viewer selection when the shown model closes.
    pub fn reset(&mut self) {
        self.model = None;
        self.exchange_runs(ModelRuns::default());
    }

    /// Puts `runs` in the place of the runs shown until now, which it returns.
    fn exchange_runs(&mut self, runs: ModelRuns) -> ModelRuns {
        let shown = ModelRuns {
            current: std::mem::replace(&mut self.current, runs.current),
            previous: std::mem::replace(&mut self.previous, runs.previous),
            checked: std::mem::replace(&mut self.checked, runs.checked),
            seen_keys: std::mem::replace(&mut self.seen_keys, runs.seen_keys),
            highlighted_key: std::mem::replace(&mut self.highlighted_key, runs.highlighted_key),
            cursor_time: std::mem::replace(&mut self.cursor_time, runs.cursor_time),
        };
        self.reset_view = true;
        self.last_series.clear();
        self.last_diffs.clear();
        #[cfg(test)]
        {
            self.last_list_rect = None;
            self.last_plot_rect = None;
        }
        shown
    }

    /// Shows the runs of `model`; those of the model shown until now stay for
    /// when it is shown again.
    pub fn show_model(&mut self, model: &str) {
        if self.model.as_deref() == Some(model) {
            return;
        }
        let runs = self.others.remove(model).unwrap_or_default();
        let former = self.exchange_runs(runs);
        if let Some(name) = self.model.replace(model.to_string())
            && former.current.is_some()
        {
            self.others.insert(name, former);
        }
    }

    /// Forgets the runs of every model that is not in `open` any more.
    pub fn keep_models(&mut self, open: &[String]) {
        self.others.retain(|model, _| open.contains(model));
        if self.model.as_ref().is_some_and(|m| !open.contains(m)) {
            self.reset();
        }
    }

    /// The shown model got a new name: its captured runs stay.
    pub fn rename_model(&mut self, old: &str, new: &str) {
        if self.model.as_deref() != Some(old) {
            return;
        }
        self.model = Some(new.to_string());
        let rename = |path: &mut String| matrust::blocksim::live::rename_path(path, old, new);
        for run in self.current.iter_mut().chain(&mut self.previous) {
            for signal in &mut run.logged {
                rename(&mut signal.key);
                rename(&mut signal.block_path);
            }
            for trace in &mut run.sink_traces {
                trace.source_keys.iter_mut().for_each(rename);
            }
        }
        self.checked.iter_mut().for_each(rename);
        self.highlighted_key.iter_mut().for_each(rename);
        self.seen_keys = std::mem::take(&mut self.seen_keys)
            .into_iter()
            .map(|mut key| {
                rename(&mut key);
                key
            })
            .collect();
    }

    /// Whether at least one completed run's data is available for the open model.
    pub fn has_run(&self) -> bool {
        self.current.is_some()
    }

    /// Clears the canvas line highlight selected from the signal list.
    pub fn clear_highlight(&mut self) {
        self.highlighted_key = None;
    }

    /// Captures the finished run's logged signals and sink traces.
    ///
    /// When `logsout` is `Some`, logged signals come directly from the run's
    /// real `logsout` Dataset (preserving matrix dimensions and every sample
    /// beyond the `Live` ring capacity); otherwise falls back to `"Logged"`
    /// traces in `live`. Non-logged sink traces (Scope / Display / XY Graph)
    /// are still read from `live` for port-hover values on unlogged lines.
    /// Replaces `previous` with the former `current` run for the same model.
    /// The run of a model that is not shown is kept with that model.
    pub fn on_run_finished(
        &mut self,
        model: &str,
        diagram: Option<&Diagram>,
        live: &Live,
        logsout: Option<Vec<LoggedSignal>>,
    ) {
        let diagram = diagram.filter(|d| d.name == model);
        if let Some(shown) = self.model.clone().filter(|shown| shown != model) {
            let view = self.reset_view;
            self.show_model(model);
            self.on_run_finished(model, diagram, live, logsout);
            self.show_model(&shown);
            self.reset_view = view;
            return;
        }
        self.model = Some(model.to_string());
        let traces = live.snapshot();
        let mut logged = Vec::new();
        let mut sink_traces = Vec::new();

        let use_logsout = logsout.is_some();
        if let Some(signals) = logsout {
            for sig in signals {
                let key = format!("{}:{}", sig.block_path, sig.port);
                let name = if sig.name.is_empty() {
                    diagram
                        .and_then(|d| lookup_signal_name(d, &sig.block_path, sig.port))
                        .unwrap_or_default()
                } else {
                    sig.name
                };
                let width = sig.dims.len();
                let held = traces
                    .iter()
                    .any(|tr| tr.held && tr.kind == "Logged" && tr.name == key);
                logged.push(LoggedSignalData {
                    key,
                    name,
                    block_path: sig.block_path,
                    port: sig.port,
                    width,
                    dims: format_signal_dims(sig.dims),
                    shape: sig.dims,
                    held,
                    t: VecDeque::from(sig.times),
                    values: VecDeque::from(sig.values),
                });
            }
        }

        for tr in traces {
            if tr.kind == "Logged" {
                if use_logsout {
                    continue;
                }
                let (block_path, port) = split_trace_port(&tr.name);
                let name = diagram
                    .and_then(|d| lookup_signal_name(d, &block_path, port))
                    .unwrap_or_default();
                let width = if tr.width > 0 {
                    tr.width
                } else if !tr.t.is_empty() {
                    tr.values.len() / tr.t.len()
                } else {
                    0
                };
                let shape = Dims::Vector(width);
                logged.push(LoggedSignalData {
                    key: tr.name,
                    name,
                    block_path,
                    port,
                    width,
                    dims: format_signal_dims(shape),
                    shape,
                    held: tr.held,
                    t: tr.t,
                    values: tr.values,
                });
            } else {
                let source_keys = diagram
                    .map(|d| resolve_sink_source_keys(d, &tr.name))
                    .unwrap_or_default();
                let width = if tr.width > 0 {
                    tr.width
                } else if !tr.t.is_empty() {
                    tr.values.len() / tr.t.len()
                } else {
                    0
                };
                sink_traces.push(SinkTraceData {
                    source_keys,
                    width,
                    held: tr.held,
                    t: tr.t,
                    values: tr.values,
                });
            }
        }

        // Preserve any checked signal keys that still exist in the new run.
        self.checked
            .retain(|k| logged.iter().any(|entry| &entry.key == k));
        self.seen_keys
            .retain(|k| logged.iter().any(|entry| &entry.key == k));
        // Newly logged signals are ticked by default so the plot populates
        // immediately after the first run while preserving manual unticks.
        for entry in &logged {
            if self.seen_keys.insert(entry.key.clone()) && !self.checked.contains(&entry.key) {
                self.checked.push(entry.key.clone());
            }
        }
        if let Some(hl) = &self.highlighted_key
            && !logged.iter().any(|entry| &entry.key == hl)
        {
            self.highlighted_key = None;
        }

        self.previous = self.current.take();
        self.current = Some(RunData {
            logged,
            sink_traces,
        });
        self.reset_view = true;
    }

    /// Resolves the currently highlighted signal row to a source `PortRef` in
    /// the currently visible system (`parent`), if present.
    pub fn highlighted_port(&self, d: &Diagram, parent: &str) -> Option<PortRef> {
        let key = self.highlighted_key.as_deref()?;
        let port = resolve_port_key(d, key)?;
        (d.blocks.get(port.block)?.parent == parent).then_some(port)
    }

    /// Builds the hover tooltip text for output/state port `src` after a run.
    /// Uses logged signal data first, else a Live sink trace for that port,
    /// else `"no data - log this signal"`.
    pub fn hover_tooltip(&self, d: &Diagram, src: PortRef) -> String {
        let label = port_display_label(d, src);
        let Some(run) = &self.current else {
            return format!("{label}\nno data - log this signal");
        };
        let keys = candidate_port_keys(d, src);
        let found = keys
            .iter()
            .find_map(|k| {
                run.logged
                    .iter()
                    .find(|e| &e.key == k && e.width > 0 && !e.t.is_empty())
                    .map(|e| (&e.t, &e.values, e.width, e.shape, e.held))
            })
            .or_else(|| {
                keys.iter().find_map(|k| {
                    run.sink_traces
                        .iter()
                        .find(|s| s.source_keys.contains(k) && s.width > 0 && !s.t.is_empty())
                        .map(|s| (&s.t, &s.values, s.width, Dims::Vector(s.width), s.held))
                })
            });

        let Some((t, values, width, shape, held)) = found else {
            return format!("{label}\nno data - log this signal");
        };
        let Some((t_final, v_final)) = final_sample(t, values, width) else {
            return format!("{label}\nno data - log this signal");
        };

        let final_str = format_signal_value_dims(&v_final, shape);
        let is_matrix = matches!(shape, Dims::Matrix(..));
        let final_sep = if is_matrix || final_str.contains('\n') {
            "\n"
        } else {
            " "
        };
        let mut text = format!(
            "{label}\nFinal (t = {}):{final_sep}{final_str}",
            format_sim_time(t_final)
        );
        if let Some(tc) = self.cursor_time {
            match sample_at_time(t, values, width, held, tc) {
                Some(vc) => {
                    let cur_str = format_signal_value_dims(&vc, shape);
                    let cur_sep = if is_matrix || cur_str.contains('\n') {
                        "\n"
                    } else {
                        " "
                    };
                    text.push_str(&format!(
                        "\nAt t = {}:{cur_sep}{cur_str}",
                        format_sim_time(tc)
                    ));
                }
                None => {
                    text.push_str(&format!("\nAt t = {}: (outside run)", format_sim_time(tc)));
                }
            }
        }
        text
    }

    /// Renders the Logged Signals bottom panel when `self.open` is true.
    pub fn ui(&mut self, ui: &mut egui::Ui, diagram: Option<&Diagram>) -> Option<LogsAction> {
        if !self.open {
            return None;
        }
        let p = tokens::palette(ui.ctx());
        let mut action = None;
        let max_h = (ui.ctx().content_rect().height() * 0.55).max(200.0);

        let panel_resp = egui::Panel::bottom("bd_logs_panel")
            .resizable(true)
            .default_size(self.height.clamp(150.0, max_h))
            .size_range(150.0..=max_h)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8)),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                let has_plot_data = self.current.as_ref().is_some_and(|curr| {
                    self.checked.iter().any(|k| {
                        curr.logged
                            .iter()
                            .any(|e| &e.key == k && !e.t.is_empty() && e.width > 0)
                    })
                });
                // Header row
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = tokens::S;
                    ui.label(
                        RichText::new("LOGGED SIGNALS")
                            .font(super::panels::caption_semibold(ui))
                            .color(p.text_muted),
                    );
                    ui.separator();
                    let compare_changed = ui
                        .checkbox(&mut self.compare_previous, "Compare with previous run")
                        .changed();
                    if compare_changed {
                        self.reset_view = true;
                    }
                    if self.compare_previous && self.previous.is_none() {
                        ui.label(RichText::new("(run again to compare)").color(p.text_muted));
                    }
                    if let Some(tc) = self.cursor_time {
                        ui.separator();
                        ui.label(
                            RichText::new(format!("Cursor: t = {}", format_sim_time(tc)))
                                .color(p.accent),
                        );
                        if ui.small_button("Clear cursor").clicked() {
                            self.cursor_time = None;
                        }
                    } else if has_plot_data {
                        ui.separator();
                        ui.label(RichText::new("Click plot to set cursor").color(p.text_muted));
                    }
                    // R5: on a narrow panel the right-hand controls get their
                    // own row instead of running into the left-hand text.
                    if ui.available_width() < header_controls_width(ui) {
                        ui.end_row();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Close").clicked() {
                            self.open = false;
                        }
                        if ui.small_button("Reset").clicked() {
                            self.reset_view = true;
                        }
                        ui.checkbox(&mut self.autoscale_y, "Autoscale Y");
                    });
                });

                ui.separator();

                // Recompute max |diff| per signal whenever comparing with a previous run.
                self.last_diffs.clear();
                let show_diff = self.compare_previous && self.previous.is_some();
                if show_diff && let (Some(curr), Some(prev)) = (&self.current, &self.previous) {
                    for entry in &curr.logged {
                        if let Some(prev_entry) = prev.logged.iter().find(|e| e.key == entry.key)
                            && let Some(d) = max_abs_diff(entry, prev_entry)
                        {
                            self.last_diffs.push((entry.key.clone(), d));
                        }
                    }
                }

                // Split panel horizontally into two strictly bounded rects:
                // left signal list and right plot filling to the panel's right edge.
                let body_rect = ui.available_rect_before_wrap();
                let avail_w = body_rect.width().max(1.0);
                let avail_h = body_rect.height().max(96.0);
                let has_signals = self.current.as_ref().is_some_and(|c| !c.logged.is_empty());
                let max_list_w = (avail_w - 160.0 - tokens::S).max(100.0);
                let list_w = if has_signals {
                    (avail_w * 0.44).clamp(180.0_f32.min(max_list_w), max_list_w)
                } else {
                    (avail_w * 0.28).clamp(160.0_f32.min(max_list_w), 260.0_f32.min(max_list_w))
                };
                let plot_w = (avail_w - list_w - tokens::S).max(120.0);

                let left_rect =
                    egui::Rect::from_min_size(body_rect.min, egui::vec2(list_w, avail_h));
                let right_rect = egui::Rect::from_min_size(
                    Pos2::new(left_rect.right() + tokens::S, body_rect.min.y),
                    egui::vec2(plot_w, avail_h),
                );
                ui.advance_cursor_after_rect(egui::Rect::from_min_size(
                    body_rect.min,
                    egui::vec2(avail_w, avail_h),
                ));
                #[cfg(test)]
                {
                    self.last_list_rect = Some(left_rect);
                    self.last_plot_rect = Some(right_rect);
                }

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));
                        ui.set_max_width(list_w);
                        action = self.signal_list_ui(ui, diagram, show_diff, list_w);
                    },
                );

                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                    |ui| {
                        ui.set_clip_rect(right_rect.intersect(ui.clip_rect()));
                        // Half of the highest number of the axis stands above
                        // the top of the plot.
                        ui.add_space(tokens::S);
                        self.plot_ui(ui, plot_w, avail_h - tokens::S);
                    },
                );
            });

        self.height = panel_resp.response.rect.height().clamp(150.0, max_h);
        action
    }

    fn signal_list_ui(
        &mut self,
        ui: &mut egui::Ui,
        diagram: Option<&Diagram>,
        show_diff: bool,
        list_w: f32,
    ) -> Option<LogsAction> {
        let p = tokens::palette(ui.ctx());
        let Some(curr) = &self.current else {
            ui.add(
                egui::Label::new(
                    RichText::new("Run the model to view logged signals.").color(p.text_muted),
                )
                .wrap(),
            );
            return None;
        };
        if curr.logged.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "No logged signals in the last run. Right-click a line and choose Log Signal.",
                    )
                    .color(p.text_muted),
                )
                .wrap(),
            );
            return None;
        }

        let entries: Vec<(String, String, String, usize, String, Option<f64>)> = curr
            .logged
            .iter()
            .map(|e| {
                // Refresh display name from the latest Diagram if renamed after run.
                let name = diagram
                    .and_then(|d| lookup_signal_name(d, &e.block_path, e.port))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| e.name.clone());
                let diff = self
                    .last_diffs
                    .iter()
                    .find(|(k, _)| k == &e.key)
                    .map(|(_, v)| *v);
                (
                    e.key.clone(),
                    name,
                    e.block_path.clone(),
                    e.port,
                    e.dims.clone(),
                    diff,
                )
            })
            .collect();

        let fixed_w = if show_diff { 230.0 } else { 170.0 };
        let block_col_w = (list_w - fixed_w).clamp(90.0, 220.0);
        let name_col_w = (list_w * 0.24).clamp(48.0, 120.0);

        let mut action = None;
        egui::ScrollArea::both()
            .id_salt("bd_logs_list")
            .max_width(list_w)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("bd_logs_grid")
                    .striped(true)
                    .spacing([tokens::S, tokens::XS])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Plot").color(p.text_muted).strong());
                        ui.label(RichText::new("Name").color(p.text_muted).strong());
                        ui.label(RichText::new("Block").color(p.text_muted).strong());
                        ui.label(RichText::new("Port").color(p.text_muted).strong());
                        ui.label(RichText::new("Dims").color(p.text_muted).strong());
                        if show_diff {
                            ui.label(RichText::new("Max |diff|").color(p.text_muted).strong());
                        }
                        ui.end_row();

                        for (key, name, block_path, port, dims, diff) in &entries {
                            let mut is_checked = self.checked.contains(key);
                            if ui.checkbox(&mut is_checked, "").changed() {
                                if is_checked {
                                    if !self.checked.contains(key) {
                                        self.checked.push(key.clone());
                                    }
                                } else {
                                    self.checked.retain(|k| k != key);
                                }
                                self.reset_view = true;
                            }

                            let is_hl = self.highlighted_key.as_deref() == Some(key.as_str());
                            let text_color = if is_hl { p.accent } else { p.text };
                            let shown_name = if name.is_empty() { "\u{2014}" } else { name };

                            let mut row_clicked = false;
                            let mut cell =
                                |ui: &mut egui::Ui,
                                 s: &str,
                                 muted: bool,
                                 max_w: Option<f32>,
                                 trunc_left: bool| {
                                    let shown_text: String = if trunc_left && let Some(w) = max_w {
                                        let font = egui::TextStyle::Body.resolve(ui.style());
                                        truncate_left(s, w, &font, ui.painter())
                                    } else {
                                        s.to_string()
                                    };
                                    let rt = if is_hl {
                                        RichText::new(&shown_text).color(p.accent).strong()
                                    } else {
                                        RichText::new(&shown_text).color(if muted {
                                            p.text_muted
                                        } else {
                                            text_color
                                        })
                                    };
                                    let resp = if let Some(w) = max_w {
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(w, tokens::INTERACT_HEIGHT),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.set_max_width(w);
                                                ui.add(
                                                    egui::Label::new(rt)
                                                        .truncate()
                                                        .sense(egui::Sense::click()),
                                                )
                                                .on_hover_text(s)
                                            },
                                        )
                                        .inner
                                    } else {
                                        ui.add(egui::Label::new(rt).sense(egui::Sense::click()))
                                    };
                                    if resp.clicked() {
                                        row_clicked = true;
                                    }
                                };

                            cell(ui, shown_name, name.is_empty(), Some(name_col_w), false);
                            cell(ui, block_path, false, Some(block_col_w), true);
                            cell(ui, &port.to_string(), false, None, false);
                            cell(ui, dims, false, None, false);
                            if show_diff {
                                let diff_str = match diff {
                                    Some(d) => format_num_compact(*d),
                                    None => "\u{2014}".to_string(),
                                };
                                cell(ui, &diff_str, diff.is_none(), None, false);
                            }
                            ui.end_row();

                            if row_clicked {
                                self.highlighted_key = Some(key.clone());
                                action = Some(LogsAction::HighlightSignal {
                                    block_path: block_path.clone(),
                                    port: *port,
                                });
                            }
                        }
                    });
            });

        action
    }

    fn plot_ui(&mut self, ui: &mut egui::Ui, plot_w: f32, plot_h: f32) {
        let p = tokens::palette(ui.ctx());
        self.last_series.clear();

        let mut to_draw: Vec<PlottedLogSeries> = Vec::new();
        let mut color_idx = 0usize;
        let mut x_bounds: Option<(f64, f64)> = None;
        let mut plotted_keys = BTreeSet::new();

        if let Some(curr) = &self.current {
            let entries: Vec<&LoggedSignalData> = self
                .checked
                .iter()
                .filter(|key| plotted_keys.insert(key.as_str()))
                .filter_map(|key| curr.logged.iter().find(|e| &e.key == key))
                .collect();
            let names = distinct_names(
                &entries
                    .iter()
                    .map(|e| (e.name.as_str(), e.block_path.as_str(), e.port))
                    .collect::<Vec<_>>(),
            );
            for (entry, (base, addition)) in entries.into_iter().zip(names) {
                if let (Some(&t0), Some(&t1)) = (entry.t.front(), entry.t.back()) {
                    x_bounds = Some(match x_bounds {
                        Some((a, b)) => (a.min(t0), b.max(t1)),
                        None => (t0, t1),
                    });
                }
                let prev_entry = if self.compare_previous {
                    self.previous
                        .as_ref()
                        .and_then(|pr| pr.logged.iter().find(|e| e.key == entry.key))
                } else {
                    None
                };
                if let Some(pe) = prev_entry
                    && let (Some(&t0), Some(&t1)) = (pe.t.front(), pe.t.back())
                {
                    x_bounds = Some(match x_bounds {
                        Some((a, b)) => (a.min(t0), b.max(t1)),
                        None => (t0, t1),
                    });
                }

                let width = entry.width;
                for elem in 0..width {
                    let label = match entry.shape {
                        Dims::Matrix(rows, _) if rows > 0 => {
                            let r = (elem % rows) + 1;
                            let c = (elem / rows) + 1;
                            format!("{base}({r},{c}){addition}")
                        }
                        _ if width == 1 => format!("{base}{addition}"),
                        _ => format!("{base}({}){addition}", elem + 1),
                    };
                    let color = palette_color(color_idx);
                    color_idx += 1;

                    let pts = decimate_trace_element(
                        &entry.t,
                        &entry.values,
                        width,
                        elem,
                        MAX_PLOT_POINTS,
                    );
                    to_draw.push(PlottedLogSeries {
                        key: entry.key.clone(),
                        label: label.clone(),
                        is_previous: false,
                        color,
                        points: pts,
                        held: entry.held,
                    });

                    if let Some(pe) = prev_entry
                        && elem < pe.width
                    {
                        let prev_pts = decimate_trace_element(
                            &pe.t,
                            &pe.values,
                            pe.width,
                            elem,
                            MAX_PLOT_POINTS,
                        );
                        to_draw.push(PlottedLogSeries {
                            key: entry.key.clone(),
                            label: format!("{label} (prev)"),
                            is_previous: true,
                            color,
                            points: prev_pts,
                            held: pe.held,
                        });
                    }
                }
            }
        }

        self.last_series = to_draw.clone();
        let force_bounds = self.reset_view;
        let model_prefix = self.model.as_deref().map(|m| format!("{m}/"));
        // Other curves leave other corners free.
        let shown: Vec<_> = to_draw.iter().map(|s| (&s.key, s.is_previous)).collect();
        let legend = crate::apps::ChartLegend::new(ui, ("bd_logs", shown));
        let mut chart = crate::response_plot::new_plot("bd_logs_plot")
            .id(egui::Id::new("bd_logs_plot"))
            .width(plot_w.max(120.0))
            .height(plot_h.max(96.0))
            .legend(legend.place())
            .label_formatter(super::bd_scope::hover_values)
            .x_axis_label("Time (s)")
            .x_axis_formatter(|mark, _| super::bd_scope::format_axis_tick(mark))
            .y_axis_formatter(|mark, _| super::bd_scope::format_axis_tick(mark))
            .auto_bounds(egui::Vec2b::new(true, self.autoscale_y))
            .show_background(false);
        if let Some((xmin, xmax)) = x_bounds
            && xmin.is_finite()
            && xmax.is_finite()
        {
            let xmax = if xmax > xmin { xmax } else { xmin + 1.0 };
            chart = legend.beside(chart.include_x(xmin).include_x(xmax), [xmin, xmax]);
        }

        let mut clicked_time = None;
        let plot_resp = chart.show_box_zoom(ui, |plot_ui| {
            if force_bounds {
                plot_ui.set_auto_bounds(egui::Vec2b::new(true, self.autoscale_y));
            }
            let mut names = compact_legend_labels(
                &to_draw.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(),
                model_prefix.as_deref(),
                plot_w,
            );
            // The legend shows a dot of the same colour for both runs.
            for (name, _) in names
                .iter_mut()
                .zip(&to_draw)
                .filter(|(_, s)| s.is_previous)
            {
                name.push_str(", dashed");
            }
            legend.list(
                plot_ui,
                names.iter().cloned().zip(to_draw.iter().map(|s| s.color)),
            );
            for (s, name) in to_draw.iter().zip(names) {
                let line = super::bd_scope::SignalLine::new(name, &s.points, s.held, s.color);
                if s.is_previous {
                    line.dashed().show(plot_ui);
                } else {
                    line.show(plot_ui);
                }
            }
            if let Some(tc) = self.cursor_time {
                plot_ui.vline(
                    egui_plot::VLine::new("Cursor", tc)
                        .color(p.accent)
                        .style(egui_plot::LineStyle::dashed_dense()),
                );
            }
            if plot_ui.response().clicked()
                && let Some(coord) = plot_ui.pointer_coordinate()
                && coord.x.is_finite()
            {
                clicked_time = Some(coord.x);
            }
            legend
        });
        plot_resp.inner.settle(ui, &plot_resp.transform);
        if to_draw.is_empty() {
            let hint = match &self.current {
                None => "Run the model to see data",
                Some(c) if c.logged.is_empty() => "No logged signals in the last run",
                Some(_) => "Select a signal to plot",
            };
            super::bd_scope::paint_empty_plot_hint(ui, plot_resp.response.rect, hint, p);
        }
        if let Some(t) = clicked_time {
            self.cursor_time = Some(t);
        }
        self.reset_view = false;
    }
}

/// Truncates a long block path from the left (`"…/BlockName"`) so the trailing
/// block name stays visible inside `max_w`.
pub(crate) fn truncate_left(
    text: &str,
    max_w: f32,
    font: &egui::FontId,
    painter: &egui::Painter,
) -> String {
    let measure = |s: &str| {
        painter
            .layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if measure(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Binary search for the longest suffix that fits with a leading ellipsis.
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = String::from("\u{2026}");
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand: String = std::iter::once('\u{2026}')
            .chain(chars[chars.len() - mid..].iter().copied())
            .collect();
        if measure(&cand) <= max_w {
            best = cand;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best
}

/// How the legend names each signal, given as (name, path of its block, port):
/// its own name, or path and port where it has none, and an addition for
/// signals that share a name: the part of the path in which they differ, as in
/// `speed (Left)`. The legend has one entry for each name, not for each curve.
pub(super) fn distinct_names(signals: &[(&str, &str, usize)]) -> Vec<(String, String)> {
    let named: Vec<(String, String)> = signals
        .iter()
        .map(|&(name, path, port)| {
            if name.is_empty() {
                return (format!("{path}:{port}"), String::new());
            }
            let twins: Vec<&str> = signals
                .iter()
                .filter(|other| other.0 == name)
                .map(|other| other.1)
                .collect();
            if twins.len() == 1 {
                return (name.to_string(), String::new());
            }
            let own = path_parts(path);
            let paths: Vec<Vec<&str>> = twins.iter().map(|twin| path_parts(twin)).collect();
            let part = differing_part(&own, &paths).join("/");
            let several_ports = twins.iter().filter(|twin| **twin == path).count() > 1;
            let addition = if several_ports {
                format!(" ({part}:{port})")
            } else {
                format!(" ({part})")
            };
            (name.to_string(), addition)
        })
        .collect();
    // A name may look like another one with its addition.
    let whole = |(name, addition): &(String, String)| format!("{name}{addition}");
    named
        .iter()
        .zip(signals)
        .map(|(shown, (_, path, port))| {
            let alike = |other: &&(String, String)| whole(other) == whole(shown);
            if named.iter().filter(alike).count() > 1 {
                (shown.0.clone(), format!("{} ({path}:{port})", shown.1))
            } else {
                shown.clone()
            }
        })
        .collect()
}

/// What is left of the path `own` without the parts that all `paths` start
/// with and those that all end with; of each path at least one part is left.
fn differing_part<'p, 'a>(own: &'p [&'a str], paths: &[Vec<&str>]) -> &'p [&'a str] {
    let shortest = paths.iter().map(Vec::len).min().unwrap_or(1);
    let mut start = 0;
    while start + 1 < shortest && paths.iter().all(|p| p[start] == own[start]) {
        start += 1;
    }
    let mut end = 0;
    while start + end + 1 < shortest
        && paths
            .iter()
            .all(|p| p[p.len() - 1 - end] == own[own.len() - 1 - end])
    {
        end += 1;
    }
    &own[start..own.len() - end]
}

/// The names in a block path, whose own slashes stand there twice.
fn path_parts(path: &str) -> Vec<&str> {
    let bytes = path.as_bytes();
    let (mut parts, mut start, mut i) = (Vec::new(), 0, 0);
    while i < bytes.len() {
        if bytes[i] != b'/' {
            i += 1;
        } else if bytes.get(i + 1) == Some(&b'/') {
            i += 2;
        } else {
            parts.push(&path[start..i]);
            i += 1;
            start = i;
        }
    }
    parts.push(&path[start..]);
    parts
}

/// Shortens legend entries when needed so that the plot legend stays inside
/// `plot_w`; entries that would look the same stay longer.
fn compact_legend_labels(labels: &[&str], model_prefix: Option<&str>, plot_w: f32) -> Vec<String> {
    let max_chars = ((plot_w * 0.55) / 7.5).floor().clamp(12.0, 48.0) as usize;
    let whole: Vec<&str> = labels
        .iter()
        .map(|label| {
            model_prefix
                .and_then(|pfx| label.strip_prefix(pfx))
                .unwrap_or(label)
        })
        .collect();
    let mut shown: Vec<String> = whole
        .iter()
        .map(|label| cut_label(label, max_chars, 0))
        .collect();
    // The end tells them apart where the start does not; else all of it.
    for tail in [max_chars / 2, usize::MAX] {
        let alike: Vec<usize> = (0..shown.len())
            .filter(|&i| (0..shown.len()).any(|k| shown[k] == shown[i] && whole[k] != whole[i]))
            .collect();
        for i in alike {
            shown[i] = cut_label(whole[i], max_chars, tail);
        }
    }
    shown
}

/// `label`, or where it is longer than `max_chars` its start, an ellipsis and
/// its last `tail` characters.
fn cut_label(label: &str, max_chars: usize, tail: usize) -> String {
    let count = label.chars().count();
    if count <= max_chars || tail >= max_chars {
        return label.to_string();
    }
    label
        .chars()
        .take(max_chars - tail - 1)
        .chain(std::iter::once('\u{2026}'))
        .chain(label.chars().skip(count - tail))
        .collect()
}

/// Builds an undoable b2 edit plan that sets `DataLogging` (`'on'` or `'off'`)
/// on an output or state port via `get_param(block, 'PortHandles')`.
pub fn plan_set_data_logging(d: &Diagram, src: PortRef, on: bool) -> Option<EditPlan> {
    if src.block >= d.blocks.len() {
        return None;
    }
    let field = match src.kind {
        PortKind::Outport => "Outport",
        PortKind::State => "State",
        PortKind::Inport => return None,
    };
    let old = d.signal(src).logged;
    if old == on {
        return None;
    }
    let block_path = matlab_char(&d.block_path(src.block));
    let port_expr = format!(
        "get_param({block_path}, 'PortHandles').{field}({})",
        src.port
    );
    let new_val = if on { "'on'" } else { "'off'" };
    let old_val = if old { "'on'" } else { "'off'" };
    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!("set_param({port_expr}, 'DataLogging', {new_val});")],
        undo: vec![format!("set_param({port_expr}, 'DataLogging', {old_val});")],
        label: if on {
            "Log Signal".into()
        } else {
            "Stop Logging Signal".into()
        },
        is_save: false,
        select_added: None,
    })
}

/// Renders a non-interactive hover tooltip near `hover_pos` on the tooltip layer.
pub fn show_hover_tooltip(ctx: &egui::Context, hover_pos: Pos2, text: &str) {
    let p = tokens::palette(ctx);
    egui::Area::new(egui::Id::new("bd_port_hover_tooltip"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fade_in(false)
        .constrain(true)
        .fixed_pos(hover_pos + egui::vec2(12.0, 12.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(480.0);
                for (i, line) in text.lines().enumerate() {
                    let mut rt = if i == 0 {
                        RichText::new(line).color(p.text).strong()
                    } else if line.contains("no data") {
                        RichText::new(line).color(p.text_muted)
                    } else {
                        RichText::new(line).color(p.text)
                    };
                    if i > 0 && line.starts_with(' ') {
                        rt = rt.monospace();
                    }
                    ui.label(rt);
                }
            });
        });
}

/// Formats structured signal dimensions as shown in the Logged Signals list:
/// `"[1]"` / `"[3]"` for 1-D signals, `"[2 3]"` for 2-D matrix signals.
pub fn format_signal_dims(dims: Dims) -> String {
    match dims {
        Dims::Vector(n) => format!("[{n}]"),
        Dims::Matrix(r, c) => format!("[{r} {c}]"),
    }
}

/// Computes `max |curr(t) - prev(t)|` across all elements and overlapping
/// sample times. Exact on matching time grids; between the samples of
/// differing grids it takes the value [`sample_at_time`] gives.
pub fn max_abs_diff(curr: &LoggedSignalData, prev: &LoggedSignalData) -> Option<f64> {
    if curr.width == 0 || curr.width != prev.width || curr.shape != prev.shape {
        return None;
    }
    let w = curr.width;
    let nc = curr.t.len().min(curr.values.len() / w);
    let np = prev.t.len().min(prev.values.len() / w);
    if nc == 0 || np == 0 {
        return None;
    }

    let mut max_d: Option<f64> = None;
    let mut bump = |d: f64| {
        if d.is_finite() {
            max_d = Some(max_d.map_or(d, |cur| cur.max(d)));
        }
    };

    // Fast exact path when timestamps match sample-for-sample.
    if nc == np && (0..nc).all(|i| curr.t[i] == prev.t[i]) {
        for k in 0..(nc * w) {
            bump((curr.values[k] - prev.values[k]).abs());
        }
        return max_d;
    }

    // General path for differing grids (e.g. variable-step solvers).
    for i in 0..nc {
        let t = curr.t[i];
        if let Some(pv) = sample_at_time(&prev.t, &prev.values, w, prev.held, t) {
            for (e, &p_elem) in pv.iter().enumerate() {
                bump((curr.values[i * w + e] - p_elem).abs());
            }
        }
    }
    for i in 0..np {
        let t = prev.t[i];
        if let Some(cv) = sample_at_time(&curr.t, &curr.values, w, curr.held, t) {
            for (e, &c_elem) in cv.iter().enumerate() {
                bump((c_elem - prev.values[i * w + e]).abs());
            }
        }
    }
    max_d
}

/// Returns the final `(t, values)` sample of a trace buffer.
pub fn final_sample(
    t: &VecDeque<f64>,
    values: &VecDeque<f64>,
    width: usize,
) -> Option<(f64, Vec<f64>)> {
    if width == 0 {
        return None;
    }
    let n = t.len().min(values.len() / width);
    if n == 0 {
        return None;
    }
    let idx = n - 1;
    let start = idx * width;
    let vals: Vec<f64> = values.range(start..start + width).copied().collect();
    Some((t[idx], vals))
}

/// Evaluates a `(t, values)` trace at `target_t` (exact at recorded timestamps,
/// `None` outside `[t0, t_last]`): between two samples the value of the first
/// for a `held` signal, else linear interpolation.
pub fn sample_at_time(
    t: &VecDeque<f64>,
    values: &VecDeque<f64>,
    width: usize,
    held: bool,
    target_t: f64,
) -> Option<Vec<f64>> {
    if width == 0 || !target_t.is_finite() {
        return None;
    }
    let n = t.len().min(values.len() / width);
    if n == 0 {
        return None;
    }
    let t0 = t[0];
    let t_last = t[n - 1];
    let eps = 1e-12 * t_last.abs().max(t0.abs()).max(1.0);
    if target_t < t0 - eps || target_t > t_last + eps {
        return None;
    }
    let slice_at = |idx: usize| -> Vec<f64> {
        let start = idx * width;
        values.range(start..start + width).copied().collect()
    };
    if n == 1 || target_t <= t0 + eps {
        return Some(slice_at(0));
    }
    if target_t >= t_last - eps {
        return Some(slice_at(n - 1));
    }

    // Binary search for smallest hi in 0..n with t[hi] >= target_t.
    let mut lo_idx = 0usize;
    let mut hi_idx = n;
    while lo_idx < hi_idx {
        let mid = lo_idx + (hi_idx - lo_idx) / 2;
        if t[mid] < target_t {
            lo_idx = mid + 1;
        } else {
            hi_idx = mid;
        }
    }
    let hi = lo_idx.min(n - 1);
    if hi == 0 || (t[hi] - target_t).abs() <= eps {
        return Some(slice_at(hi));
    }
    let lo = hi - 1;
    if held {
        return Some(slice_at(lo));
    }
    let dt = t[hi] - t[lo];
    if dt <= 0.0 {
        return Some(slice_at(hi));
    }
    let alpha = ((target_t - t[lo]) / dt).clamp(0.0, 1.0);
    let mut out = Vec::with_capacity(width);
    for e in 0..width {
        let v0 = values[lo * width + e];
        let v1 = values[hi * width + e];
        out.push(v0 + alpha * (v1 - v0));
    }
    Some(out)
}

/// Formats one signal sample for hover tooltips: scalars and 1-D vectors stay
/// compact (`6`, `[1, 2, 3]`), while 2-D matrix signals render in MATLAB
/// `format short` (using `matrust::display_format::disp`).
pub fn format_signal_value_dims(vals: &[f64], shape: Dims) -> String {
    match shape {
        Dims::Vector(_) => format_signal_value(vals),
        Dims::Matrix(rows, cols) => {
            if rows == 0 || cols == 0 || vals.len() != rows.saturating_mul(cols) {
                return format_signal_value(vals);
            }
            if rows > 8 || cols > 8 {
                return format!("[{rows}x{cols} double]");
            }
            let fmt = matrust::display_format::DisplayFormat {
                compact: true,
                ..matrust::display_format::DisplayFormat::default()
            };
            matrust::Matrix::from_column_slice(rows, cols, vals)
                .ok()
                .and_then(|m| matrust::display_format::disp(&matrust::Array::Numeric(m), &fmt).ok())
                .flatten()
                .unwrap_or_else(|| format_signal_value(vals))
        }
    }
}

/// Formats one scalar or vector signal value compactly for tooltips.
pub fn format_signal_value(vals: &[f64]) -> String {
    match vals.len() {
        0 => "\u{2014}".to_string(),
        1 => format_num_compact(vals[0]),
        2..=8 => {
            let parts: Vec<String> = vals.iter().map(|&v| format_num_compact(v)).collect();
            format!("[{}]", parts.join(", "))
        }
        n => {
            let parts: Vec<String> = vals[..4].iter().map(|&v| format_num_compact(v)).collect();
            format!("[{}, ... ({n} elements)]", parts.join(", "))
        }
    }
}

/// Formats a finite `f64` compactly (4 decimals trimmed, or scientific notation
/// for very small/large magnitudes).
pub fn format_num_compact(v: f64) -> String {
    if !v.is_finite() {
        return format!("{v}");
    }
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    if !(1e-3..1e6).contains(&abs) {
        format!("{v:.4e}")
    } else {
        let s = format!("{v:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
    }
}

/// Builds the Live trace key `"{block_path}:{port}"` for a source `PortRef`.
pub fn port_key(d: &Diagram, p: PortRef) -> String {
    let idx = match p.kind {
        PortKind::State => d
            .blocks
            .get(p.block)
            .map_or(p.port, |b| b.ports.outport.len() + p.port),
        PortKind::Outport | PortKind::Inport => p.port,
    };
    format!("{}:{idx}", d.block_path(p.block))
}

/// Resolves a trace key `"{block_path}:{port}"` back to a `PortRef` in `d`.
pub fn resolve_port_key(d: &Diagram, key: &str) -> Option<PortRef> {
    let (block_path, port) = split_trace_port(key);
    let bi = (0..d.blocks.len()).find(|&i| d.block_path(i) == block_path)?;
    let n_out = d.blocks[bi].ports.outport.len();
    if port >= 1 && port <= n_out {
        Some(PortRef {
            block: bi,
            port,
            kind: PortKind::Outport,
        })
    } else if port > n_out && port - n_out <= d.blocks[bi].ports.state.len() {
        Some(PortRef {
            block: bi,
            port: port - n_out,
            kind: PortKind::State,
        })
    } else {
        Some(PortRef {
            block: bi,
            port,
            kind: PortKind::Outport,
        })
    }
}

fn split_trace_port(name: &str) -> (String, usize) {
    if let Some((path, port_str)) = name.rsplit_once(':')
        && let Ok(port) = port_str.parse::<usize>()
    {
        return (path.to_string(), port);
    }
    (name.to_string(), 1)
}

fn lookup_signal_name(d: &Diagram, block_path: &str, port: usize) -> Option<String> {
    let key = format!("{block_path}:{port}");
    let pr = resolve_port_key(d, &key)?;
    Some(d.signal(pr).name)
}

fn port_display_label(d: &Diagram, src: PortRef) -> String {
    let sig = d.signal(src);
    if !sig.name.is_empty() {
        return sig.name;
    }
    let Some(b) = d.blocks.get(src.block) else {
        return format!("Port {}", src.port);
    };
    match src.kind {
        PortKind::State => format!("{}/State", b.name),
        PortKind::Outport | PortKind::Inport => {
            let n_out = super::bd_canvas::port_counts(b).1;
            if n_out > 1 {
                format!("{}:{}", b.name, src.port)
            } else {
                b.name.clone()
            }
        }
    }
}

fn candidate_port_keys(d: &Diagram, src: PortRef) -> Vec<String> {
    let mut keys = vec![port_key(d, src)];
    // If hovering a Subsystem output port, also follow inside to its Outport's driver.
    let mut cur = src;
    for _ in 0..8 {
        let Some(b) = d.blocks.get(cur.block) else {
            break;
        };
        if b.block_type != "SubSystem" || cur.kind != PortKind::Outport {
            break;
        }
        let Some(inner) = subsystem_outport_source(d, cur.block, cur.port) else {
            break;
        };
        let k = port_key(d, inner);
        if !keys.contains(&k) {
            keys.push(k);
        }
        cur = inner;
    }
    keys
}

fn resolve_sink_source_keys(d: &Diagram, tr_name: &str) -> Vec<String> {
    let found = (0..d.blocks.len())
        .find(|&i| d.block_path(i) == tr_name)
        .map(|bi| (bi, 1usize))
        .or_else(|| {
            let (prefix, port_str) = tr_name.rsplit_once(':')?;
            let port = port_str.parse::<usize>().ok()?;
            let bi = (0..d.blocks.len()).find(|&i| d.block_path(i) == prefix)?;
            Some((bi, port))
        });
    let Some((sink_idx, sink_port)) = found else {
        return Vec::new();
    };
    let Some(line_idx) = d.line_into(PortRef {
        block: sink_idx,
        port: sink_port,
        kind: PortKind::Inport,
    }) else {
        return Vec::new();
    };
    candidate_port_keys(d, d.lines[line_idx].src)
}

fn subsystem_outport_source(d: &Diagram, sub_idx: usize, outport_1based: usize) -> Option<PortRef> {
    let inner_parent = d.inner_path(sub_idx);
    let mut outports: Vec<(usize, usize)> = d
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.parent == inner_parent && b.block_type == "Outport")
        .enumerate()
        .map(|(ord, (bi, b))| {
            let num = b
                .param("Port")
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(ord + 1);
            (num, bi)
        })
        .collect();
    outports.sort_by_key(|&(num, bi)| (num, bi));
    let (_, out_bi) = outports
        .into_iter()
        .find(|&(num, _)| num == outport_1based)?;
    let line_idx = d.line_into(PortRef {
        block: out_bi,
        port: 1,
        kind: PortKind::Inport,
    })?;
    Some(d.lines[line_idx].src)
}

fn palette_color(idx: usize) -> Color32 {
    let [r, g, b] = matrust::plot::COLORS[idx % matrust::plot::COLORS.len()];
    Color32::from_rgb(r, g, b)
}

/// Width of the header's right-hand group (Autoscale Y, Reset, Close).
fn header_controls_width(ui: &egui::Ui) -> f32 {
    let measure = |text: &str, style: egui::TextStyle| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), style.resolve(ui.style()), Color32::WHITE)
            .size()
            .x
    };
    let s = ui.spacing();
    measure("Autoscale Y", egui::TextStyle::Body)
        + s.icon_width
        + s.icon_spacing
        + measure("Reset", egui::TextStyle::Small)
        + measure("Close", egui::TextStyle::Small)
        + 4.0 * s.button_padding.x
        + 3.0 * s.item_spacing.x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd_canvas;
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
        v.library.open = false;
        v.show_model("m");
        sync(&mut e, &mut v);
        (e, v)
    }

    fn sync(e: &mut Engine, v: &mut BdView) {
        if let Some((name, since)) = v.take_wanted() {
            v.receive(e.blocksim_snapshot(name.as_deref(), since));
        }
    }

    fn flush_edits(e: &mut Engine, v: &mut BdView) {
        while let Some((model, stmts)) = v.take_pending_edit() {
            let mut err = None;
            for s in &stmts {
                if let Err(er) = e.execute(s) {
                    err = Some(er);
                    break;
                }
            }
            let rev = e.blocksim_snapshot(None, 0).revision;
            let res = match err {
                Some(er) => Err(er),
                None => Ok(e.blocksim_snapshot(Some(&model), 0)),
            };
            v.receive_edit(res, rev);
        }
    }

    fn run_live_direct(e: &mut Engine, v: &mut BdView, model: &str) {
        let live = e.blocksim_live(model).unwrap();
        let res = e.execute(&format!(
            "set_param('{}','SimulationCommand','start');",
            model
        ));
        let logs = if res.is_ok() {
            e.blocksim_last_logs(model)
        } else {
            None
        };
        let rev = e.blocksim_snapshot(None, 0).revision;
        v.receive_run_finished(
            crate::bd_run::RunFinished {
                model: model.to_string(),
                live: Some(live),
                logs,
                warnings: Vec::new(),
                error: None,
                stopped: false,
            },
            res.err().as_deref(),
            rev,
        );
        sync(e, v);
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

    fn click_btn(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn click_at(ctx: &egui::Context, v: &mut BdView, pos: Pos2) -> egui::FullOutput {
        frame(ctx, v, vec![egui::Event::PointerMoved(pos)]);
        frame(
            ctx,
            v,
            vec![
                click_btn(pos, egui::PointerButton::Primary, true),
                click_btn(pos, egui::PointerButton::Primary, false),
            ],
        );
        frame(ctx, v, vec![])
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

    fn line_midpoint(v: &BdView, src_block: &str, src_port: usize) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let origin = v.canvas_rect.unwrap().min;
        let parent = v.parent();
        let blocks = bd_canvas::system_blocks(d, &parent);
        let bi = d.block_in(&parent, src_block).unwrap();
        let src = PortRef {
            block: bi,
            port: src_port,
            kind: PortKind::Outport,
        };
        let line = d.lines.iter().find(|l| l.src == src).unwrap();
        let route = bd_canvas::route(d, line).unwrap();
        let [a, b] = route.segments[0];
        let mid_model = [(a.x + b.x) as f64 / 2.0, (a.y + b.y) as f64 / 2.0];
        // Account for cascade offset (0 here since blocks have distinct positions).
        let _ = blocks;
        v.camera.to_screen(origin, mid_model)
    }

    fn outport_pos(v: &BdView, block_name: &str, port: usize) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let origin = v.canvas_rect.unwrap().min;
        let parent = v.parent();
        let blocks = bd_canvas::system_blocks(d, &parent);
        let bi = d.block_in(&parent, block_name).unwrap();
        bd_canvas::port_screen_pos(
            origin,
            &v.camera,
            d,
            &blocks,
            PortRef {
                block: bi,
                port,
                kind: PortKind::Outport,
            },
        )
        .unwrap()
    }

    fn matrix_col(e: &Engine, var: &str) -> Vec<f64> {
        let ws = e.workspace();
        let matrust::Array::Numeric(m) = ws.get(var).unwrap() else {
            panic!("expected numeric variable {var}");
        };
        m.data().to_vec()
    }

    fn char_var(e: &Engine, var: &str) -> String {
        let ws = e.workspace();
        let matrust::Array::Character(c) = ws.get(var).unwrap() else {
            panic!("expected char variable {var}");
        };
        String::from_utf16_lossy(c.units())
    }

    #[test]
    fn bd_f_list_shows_logsout_elements_with_dimensions() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 60 100 100]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2','Position',[180 60 240 100]);
             add_block('simulink/Sinks/Terminator','m/T1','Position',[320 60 380 100]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T1/1');
             add_block('simulink/Sources/Constant','m/Const3','Value','[1 2 3]','Position',[40 160 100 200]);
             add_block('simulink/Sinks/Terminator','m/T2','Position',[200 160 260 200]);
             add_line('m','Const3/1','T2/1');
             ph1 = get_param('m/Gain','PortHandles');
             set_param(ph1.Outport(1),'DataLogging','on','Name','scaled');
             ph2 = get_param('m/Const3','PortHandles');
             set_param(ph2.Outport(1),'DataLogging','on','Name','vec3');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        let out = frame(&ctx, &mut v, vec![]);

        // Toggle Logged Signals panel via toolbar button.
        let toggle_pos =
            text_center(&out, "Logged Signals").expect("Logged Signals toolbar toggle");
        click_at(&ctx, &mut v, toggle_pos);
        assert!(v.logs.open, "toolbar button opens Logged Signals panel");

        run_live_direct(&mut e, &mut v, "m");
        let out = frame(&ctx, &mut v, vec![]);
        let texts = rendered_texts(&out);

        let cur = v.logs.current.as_ref().expect("run captured");
        assert_eq!(cur.logged.len(), 2);
        let g = cur
            .logged
            .iter()
            .find(|s| s.block_path == "m/Gain")
            .unwrap();
        assert_eq!(g.name, "scaled");
        assert_eq!(g.port, 1);
        assert_eq!(g.width, 1);
        assert_eq!(g.dims, "[1]");

        let c3 = cur
            .logged
            .iter()
            .find(|s| s.block_path == "m/Const3")
            .unwrap();
        assert_eq!(c3.name, "vec3");
        assert_eq!(c3.port, 1);
        assert_eq!(c3.width, 3);
        assert_eq!(c3.dims, "[3]");

        for expected in ["scaled", "m/Gain", "[1]", "vec3", "m/Const3", "[3]"] {
            assert!(
                texts.iter().any(|t| t == expected),
                "Logged Signals list must show {expected:?}, got: {texts:?}"
            );
        }
    }

    #[test]
    fn bd_f_plot_checked_signal_matches_headless_sim() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','2','Frequency','1.5','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2.5','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[320 80 380 120]);
             add_line('m','Sine/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','y_out');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1');",
        );

        // Headless reference from sim('m').
        e.execute(
            "ref_out = sim('m');
             ref_t = ref_out.logsout{1}.Values.Time;
             ref_y = ref_out.logsout{1}.Values.Data;",
        )
        .unwrap();
        let ref_t = matrix_col(&e, "ref_t");
        let ref_y = matrix_col(&e, "ref_y");
        assert_eq!(ref_t.len(), ref_y.len());
        assert_eq!(ref_t.len(), 11);

        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        assert!(
            v.logs.checked.iter().any(|k| k == "m/Gain:1"),
            "newly logged signal is ticked by default (S16)"
        );
        assert_eq!(v.logs.last_series.len(), 1);
        let series = &v.logs.last_series[0];
        assert_eq!(series.label, "y_out");
        assert!(!series.is_previous);
        assert_eq!(series.points.len(), ref_t.len());
        for (i, &[pt_t, pt_y]) in series.points.iter().enumerate() {
            assert!(
                (pt_t - ref_t[i]).abs() < 1e-12,
                "time mismatch at {i}: {pt_t} vs {}",
                ref_t[i]
            );
            assert!(
                (pt_y - ref_y[i]).abs() < 1e-12,
                "value mismatch at {i}: {pt_y} vs {}",
                ref_y[i]
            );
        }
    }

    /// R5 (UI review 2): at 500 px the "Autoscale Y" checkbox moves to its
    /// own row instead of running into "Compare with previous run".
    #[test]
    fn r5_narrow_logs_header_keeps_autoscale_clear() {
        let (_e, mut v) = setup("new_system('m');");
        let ctx = egui::Context::default();
        v.logs.open = true;
        let narrow = |ctx: &egui::Context, v: &mut BdView| {
            crate::headless::run(
                ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(500., 700.))),
                    ..Default::default()
                },
                |ui| v.ui(ui),
            )
        };
        narrow(&ctx, &mut v);
        let out = narrow(&ctx, &mut v);
        let rect = |needle: &str| {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == needle => {
                        Some(s.shape.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{needle} is drawn"))
        };
        let compare = rect("Compare with previous run");
        let autoscale = rect("Autoscale Y");
        assert!(
            autoscale.min.y >= compare.max.y || autoscale.min.x >= compare.max.x + 8.0,
            "Autoscale Y {autoscale:?} overlaps Compare {compare:?}"
        );
        assert!(
            autoscale.max.x <= 500.0,
            "Autoscale Y stays on screen: {autoscale:?}"
        );
    }

    #[test]
    fn bd_f_compare_two_runs() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[320 80 380 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','ramp');
             set_param('m','Solver','ode1','FixedStep','0.25','StopTime','1');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);

        // Run 1: Gain = 2 (y(1) = 2).
        run_live_direct(&mut e, &mut v, "m");
        v.logs.checked.push("m/Gain:1".into());
        let out = frame(&ctx, &mut v, vec![]);

        // Toggle "Compare with previous run" via checkbox click.
        let cmp_pos = text_center(&out, "Compare with previous run")
            .expect("Compare with previous run checkbox");
        click_at(&ctx, &mut v, cmp_pos);
        assert!(v.logs.compare_previous);

        // Change Gain to 5 and re-run (y(1) = 5 -> max |diff| = 3).
        e.execute("set_param('m/Gain','Gain','5');").unwrap();
        v.refresh();
        sync(&mut e, &mut v);
        run_live_direct(&mut e, &mut v, "m");
        let out = frame(&ctx, &mut v, vec![]);
        let texts = rendered_texts(&out);

        assert_eq!(v.logs.last_series.len(), 2, "current + previous overlay");
        let curr_s = &v.logs.last_series[0];
        let prev_s = &v.logs.last_series[1];
        assert!(!curr_s.is_previous);
        assert!(prev_s.is_previous);
        assert_eq!(
            curr_s.color, prev_s.color,
            "previous run overlay must share the same colour"
        );
        assert!((curr_s.points.last().unwrap()[1] - 5.0).abs() < 1e-12);
        assert!((prev_s.points.last().unwrap()[1] - 2.0).abs() < 1e-12);

        let diff = v
            .logs
            .last_diffs
            .iter()
            .find(|(k, _)| k == "m/Gain:1")
            .map(|(_, d)| *d)
            .expect("max |diff| computed for m/Gain:1");
        assert!(
            (diff - 3.0).abs() < 1e-12,
            "expected max |diff| = 3, got {diff}"
        );
        assert!(
            texts.iter().any(|t| t == "Max |diff|"),
            "Max |diff| column header must render: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "3"),
            "Max |diff| value '3' must render: {texts:?}"
        );
    }

    /// Fault 344: between two samples a signal with a sample time keeps its
    /// value, also where the panel reads or compares it.
    #[test]
    fn a_held_signal_keeps_its_value_between_samples() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 80 120]);
             add_block('simulink/Discrete/Zero-Order Hold','m/Hold','SampleTime','1','Position',[120 80 160 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[200 80 240 120]);
             add_line('m','Clock/1','Hold/1'); add_line('m','Hold/1','T/1');
             set_param(get_param('m/Clock','PortHandles').Outport(1),'DataLogging','on','Name','t');
             set_param(get_param('m/Hold','PortHandles').Outport(1),'DataLogging','on','Name','n');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','3');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;
        v.logs.compare_previous = true;
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        let shown = |v: &BdView| -> Vec<(String, bool)> {
            let series = v.logs.last_series.iter();
            series.map(|s| (s.label.clone(), s.held)).collect()
        };
        assert_eq!(
            shown(&v),
            [("t".to_string(), false), ("n".to_string(), true)]
        );
        // floor(t), as the run recorded it.
        assert_eq!(
            v.logs.last_series[1].points,
            [
                [0., 0.],
                [0.5, 0.],
                [1., 1.],
                [1.5, 1.],
                [2., 2.],
                [2.5, 2.],
                [3., 3.]
            ]
        );

        v.logs.cursor_time = Some(1.75);
        let d = v.diagram.clone().unwrap();
        let tip = |v: &BdView, block: &str| {
            let block = d.block_index(block).unwrap();
            v.logs.hover_tooltip(
                &d,
                PortRef {
                    block,
                    port: 1,
                    kind: PortKind::Outport,
                },
            )
        };
        assert!(
            tip(&v, "Hold").ends_with("At t = 1.75: 1"),
            "{}",
            tip(&v, "Hold")
        );
        assert!(
            tip(&v, "Clock").ends_with("At t = 1.75: 1.75"),
            "{}",
            tip(&v, "Clock")
        );

        // The same signal on other sample times: nothing has changed.
        e.execute("set_param('m','FixedStep','0.25');").unwrap();
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(
            v.logs.last_diffs,
            [("m/Clock:1".to_string(), 0.), ("m/Hold:1".to_string(), 0.)]
        );
    }

    /// Fault 345: the choice of another model threw away the last run and the
    /// one before.
    #[test]
    fn each_open_model_keeps_its_last_two_runs() {
        let model = |m: &str| {
            format!(
                "new_system('{m}'); add_block('simulink/Sources/Clock','{m}/C');
                 add_block('simulink/Math Operations/Gain','{m}/G','Gain','2');
                 add_block('simulink/Sinks/Terminator','{m}/T');
                 add_line('{m}','C/1','G/1'); add_line('{m}','G/1','T/1');
                 set_param(get_param('{m}/G','PortHandles').Outport(1),'DataLogging','on','Name','y');
                 set_param('{m}','Solver','ode1','FixedStep','1','StopTime','2');"
            )
        };
        let (mut e, mut v) = setup(&(model("other") + &model("m")));
        let ctx = egui::Context::default();
        v.logs.open = true;
        v.logs.compare_previous = true;
        // The last value of the run and of the one before.
        let ends = |v: &BdView| {
            let last = |run: &Option<RunData>| {
                let signal = &run.as_ref()?.logged[0];
                Some(*signal.values.back().unwrap())
            };
            (last(&v.logs.current), last(&v.logs.previous))
        };
        let choose = |e: &mut Engine, v: &mut BdView, name: &str| {
            v.show_model(name);
            sync(e, v);
            frame(&ctx, v, vec![]);
        };
        run_live_direct(&mut e, &mut v, "m");
        assert_eq!(ends(&v), (Some(4.), None));
        choose(&mut e, &mut v, "other");
        assert_eq!(ends(&v), (None, None));
        e.execute("set_param('other/G','Gain','3'); set_param('m/G','Gain','5');")
            .unwrap();
        run_live_direct(&mut e, &mut v, "other");
        assert_eq!(ends(&v), (Some(6.), None));

        choose(&mut e, &mut v, "m");
        assert_eq!(ends(&v), (Some(4.), None));
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(ends(&v), (Some(10.), Some(4.)));
        assert_eq!(v.logs.last_diffs, [("m/G:1".to_string(), 6.)]);

        // A run that ends while another model is shown belongs to its model.
        v.logs.checked.clear();
        choose(&mut e, &mut v, "other");
        e.execute("set_param('m/G','Gain','7');").unwrap();
        run_live_direct(&mut e, &mut v, "m");
        assert_eq!(ends(&v), (Some(6.), None));
        choose(&mut e, &mut v, "m");
        assert_eq!(ends(&v), (Some(14.), Some(10.)));
        assert!(v.logs.checked.is_empty(), "the choice of signals stays too");

        // They go when the model is closed.
        e.execute("close_system('other',0);").unwrap();
        v.receive(e.blocksim_snapshot(Some("m"), 0));
        assert!(v.logs.others.is_empty());
        e.execute("close_system('m',0);").unwrap();
        v.receive(e.blocksim_snapshot(Some("m"), 0));
        assert_eq!(ends(&v), (None, None));
        e.execute(&model("m")).unwrap();
        choose(&mut e, &mut v, "m");
        assert_eq!(ends(&v), (None, None));
    }

    /// Fault 293: with curves in all four corners the legend lay on one of them.
    #[test]
    fn a_legend_without_a_free_corner_stands_beside_the_curves() {
        let signal = |name: &str, value: &str| {
            format!(
                "add_block('simulink/Sources/Constant','m/{name}','Value','{value}');
                 add_block('simulink/Sinks/Terminator','m/T{name}');
                 add_line('m','{name}/1','T{name}/1');
                 set_param(get_param('m/{name}','PortHandles').Outport(1),'DataLogging','on','Name','{name}');"
            )
        };
        let (mut e, mut v) = setup(&format!(
            "new_system('m'); {} {} set_param('m','Solver','ode1','FixedStep','1','StopTime','9');",
            signal("cold", "0"),
            signal("warm", "9")
        ));
        let ctx = egui::Context::default();
        v.logs.open = true;
        run_live_direct(&mut e, &mut v, "m");
        let ends = |v: &mut BdView, name: &str, colour: Color32| {
            (0..8).for_each(|_| drop(frame(&ctx, v, vec![])));
            let out = frame(&ctx, v, vec![]);
            let curve = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Path(p)
                    if p.stroke.color == eframe::epaint::ColorMode::Solid(colour) =>
                {
                    Some(p.points.last()?.x)
                }
                _ => None,
            });
            let entry = out.shapes.iter().filter_map(|s| match &s.shape {
                // The list of signals on the left has the same names.
                egui::Shape::Text(t) if t.galley.text() == name => Some(t.pos.x),
                _ => None,
            });
            (curve.fold(0., f32::max), entry.fold(0., f32::max))
        };
        let (curve, entry) = ends(&mut v, "warm", palette_color(1));
        assert!(curve > 0. && entry > curve, "{entry} is not past {curve}");
        // One of them alone leaves two corners free, and the axis ends with it.
        v.logs.checked.retain(|key| key.contains("cold"));
        assert_eq!(v.logs.checked.len(), 1);
        let (alone, entry) = ends(&mut v, "cold", palette_color(0));
        assert!(
            alone > curve + 20. && entry < alone,
            "{entry} {alone} {curve}"
        );
    }

    /// Fault 346: signals with the same name shared one entry of the legend.
    #[test]
    fn signals_with_the_same_name_have_entries_of_their_own() {
        let side = |name: &str, gain: &str| {
            format!(
                "add_block('simulink/Ports & Subsystems/Subsystem','m/{name}');
                 add_block('simulink/Sources/Clock','m/{name}/C');
                 add_block('simulink/Math Operations/Gain','m/{name}/G','Gain','{gain}');
                 add_block('simulink/Sinks/Terminator','m/{name}/T');
                 add_line('m/{name}','C/1','G/1'); add_line('m/{name}','G/1','T/1');
                 set_param(get_param('m/{name}/G','PortHandles').Outport(1),'DataLogging','on','Name','speed');"
            )
        };
        let (mut e, mut v) = setup(&format!(
            "new_system('m'); {} {}
             add_block('simulink/Sinks/Floating Scope','m/Look','Position',[40 80 80 120]);
             set_param('m','Solver','ode1','FixedStep','1','StopTime','2');",
            side("Left", "2"),
            side("Right", "3")
        ));
        let ctx = egui::Context::default();
        v.logs.open = true;
        run_live_direct(&mut e, &mut v, "m");
        (0..3).for_each(|_| drop(frame(&ctx, &mut v, vec![])));
        let out = frame(&ctx, &mut v, vec![]);
        let labels: Vec<&str> = v.logs.last_series.iter().map(|s| &*s.label).collect();
        assert_eq!(labels, ["speed (Left)", "speed (Right)"]);
        let texts = rendered_texts(&out);
        for (label, colour) in labels.iter().zip([palette_color(0), palette_color(1)]) {
            assert!(texts.iter().any(|t| t == label), "{label}: {texts:?}");
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.fill == colour)),
                "no entry in the colour of {label}"
            );
        }

        // The same in a Floating Scope.
        let d = v.diagram.clone().unwrap();
        assert!(v.scopes.open(&d, d.block_index("Look").unwrap()));
        v.scopes.windows[0].selected_traces = vec!["m/Left/G:1".into(), "m/Right/G:1".into()];
        frame(&ctx, &mut v, vec![]);
        frame(&ctx, &mut v, vec![]);
        let scope = &v.scopes.windows[0].last_series;
        let labels: Vec<&str> = scope.iter().map(|s| &*s.label).collect();
        assert_eq!(labels, ["speed (Left)", "speed (Right)"]);
    }

    #[test]
    fn names_differ_by_the_shortest_part_of_the_path() {
        let names = |signals: &[(&str, &str, usize)]| -> Vec<String> {
            let named = distinct_names(signals).into_iter();
            named.map(|(name, addition)| name + &addition).collect()
        };
        assert_eq!(names(&[("", "m/A", 2), ("x", "m/B", 1)]), ["m/A:2", "x"]);
        assert_eq!(
            names(&[
                ("v", "m/Left/Motor", 1),
                ("i", "m/Left/Motor", 2),
                ("v", "m/Right/Motor", 1)
            ]),
            ["v (Left)", "i", "v (Right)"]
        );
        assert_eq!(
            names(&[("v", "m/Bus", 1), ("v", "m/Bus", 2), ("v", "m/a//b", 1)]),
            ["v (Bus:1)", "v (Bus:2)", "v (a//b)"]
        );
        assert_eq!(
            names(&[("v", "m/A", 1), ("v", "m/A/A", 1)]),
            ["v (A)", "v (A/A)"]
        );
        assert_eq!(
            names(&[
                ("v", "m/A/x/G", 1),
                ("v", "m/A/y/G", 1),
                ("v", "m/B/x/G", 1)
            ]),
            ["v (A/x)", "v (A/y)", "v (B/x)"]
        );
    }

    /// Long names are cut for the legend, but not into the same name.
    #[test]
    fn cut_legend_entries_stay_different() {
        let cut = |labels: &[&str]| compact_legend_labels(labels, Some("m/"), 120.);
        assert_eq!(cut(&["m/Gain:1", "speed"]), ["Gain:1", "speed"]);
        assert_eq!(
            cut(&["angular velocity (Left)", "torque"]),
            ["angular vel\u{2026}", "torque"]
        );
        assert_eq!(
            cut(&["angular velocity (Left)", "angular velocity (Right)"]),
            ["angul\u{2026}(Left)", "angul\u{2026}Right)"]
        );
        let long = [
            "angular velocity (Left/Motor)",
            "angular velocity (Right/Motor)",
        ];
        assert_eq!(cut(&long), long);
    }

    #[test]
    fn bd_f_log_signal_context_menu_persists() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[240 80 300 120]);
             add_line('m','Clock/1','T/1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);

        let mid = line_midpoint(&v, "Clock", 1);
        // Right-click the signal line -> context menu shows "Log Signal".
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(mid)]);
        let out = frame(
            &ctx,
            &mut v,
            vec![
                click_btn(mid, egui::PointerButton::Secondary, true),
                click_btn(mid, egui::PointerButton::Secondary, false),
            ],
        );
        let item_pos = text_center(&out, "Log Signal").unwrap_or_else(|| {
            let out2 = frame(&ctx, &mut v, vec![]);
            text_center(&out2, "Log Signal").expect("Log Signal context menu item")
        });
        click_at(&ctx, &mut v, item_pos);
        flush_edits(&mut e, &mut v);

        // Persisted in engine via set_param port DataLogging.
        e.execute("dl__ = get_param(get_param('m/Clock','PortHandles').Outport(1),'DataLogging');")
            .unwrap();
        assert_eq!(char_var(&e, "dl__"), "on");

        // Toggle off via context menu again.
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(mid)]);
        let out = frame(
            &ctx,
            &mut v,
            vec![
                click_btn(mid, egui::PointerButton::Secondary, true),
                click_btn(mid, egui::PointerButton::Secondary, false),
            ],
        );
        let item_pos = text_center(&out, "Log Signal").unwrap_or_else(|| {
            let out2 = frame(&ctx, &mut v, vec![]);
            text_center(&out2, "Log Signal").expect("Log Signal context menu item")
        });
        click_at(&ctx, &mut v, item_pos);
        flush_edits(&mut e, &mut v);

        e.execute("dl__ = get_param(get_param('m/Clock','PortHandles').Outport(1),'DataLogging');")
            .unwrap();
        assert_eq!(char_var(&e, "dl__"), "off");

        // Undo restores DataLogging 'on'.
        assert!(v.request_undo());
        flush_edits(&mut e, &mut v);
        e.execute("dl__ = get_param(get_param('m/Clock','PortHandles').Outport(1),'DataLogging');")
            .unwrap();
        assert_eq!(char_var(&e, "dl__"), "on");
    }

    #[test]
    fn bd_f_hover_tooltip_shows_final_value_and_cursor_value() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','3','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','ramp3');
             set_param('m','Solver','ode1','FixedStep','0.25','StopTime','2');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        // Hover output port of Gain -> shows final value 6 at t = 2.
        let p_out = outport_pos(&v, "Gain", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        let out = frame(&ctx, &mut v, vec![]);
        let tip = v
            .last_hover_tooltip
            .as_deref()
            .expect("hovering output port after run shows tooltip");
        assert!(tip.contains("ramp3"), "tooltip names signal: {tip}");
        assert!(
            tip.contains("Final (t = 2): 6"),
            "tooltip shows final value: {tip}"
        );
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t.contains("Final (t = 2): 6")),
            "rendered tooltip shows final value: {texts:?}"
        );

        // Set plot cursor to t = 0.5 and hover the line -> also shows value at cursor (1.5).
        v.logs.cursor_time = Some(0.5);
        let line_mid = line_midpoint(&v, "Gain", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(line_mid)]);
        let out = frame(&ctx, &mut v, vec![]);
        let tip = v
            .last_hover_tooltip
            .as_deref()
            .expect("hovering line shows tooltip");
        assert!(tip.contains("Final (t = 2): 6"), "final still shown: {tip}");
        assert!(
            tip.contains("At t = 0.5: 1.5"),
            "cursor value shown when cursor is set: {tip}"
        );
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t.contains("At t = 0.5: 1.5")),
            "rendered tooltip shows cursor value: {texts:?}"
        );
    }

    #[test]
    fn bd_f_hover_unlogged_port_says_no_data() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','3','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        let p_out = outport_pos(&v, "Gain", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        let out = frame(&ctx, &mut v, vec![]);
        let tip = v
            .last_hover_tooltip
            .as_deref()
            .expect("hovering unlogged port after run shows tooltip");
        assert!(
            tip.contains("no data - log this signal"),
            "unlogged port tooltip must say no data: {tip}"
        );
        let texts = rendered_texts(&out);
        assert!(
            texts
                .iter()
                .any(|t| t.contains("no data - log this signal")),
            "rendered tooltip says no data: {texts:?}"
        );
    }

    #[test]
    fn bd_f_hover_uses_live_sink_trace_when_unlogged() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','4.5','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_line('m','C/1','Scope/1');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        assert!(v.logs.current.as_ref().unwrap().logged.is_empty());
        let p_out = outport_pos(&v, "C", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        let tip = v
            .last_hover_tooltip
            .as_deref()
            .expect("hovering Scope-fed port shows Live trace value");
        assert!(
            tip.contains("Final (t = 1): 4.5"),
            "unlogged port fed into Scope should use Live trace: {tip}"
        );
    }

    #[test]
    fn bd_f_row_click_highlights_line_on_canvas() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Clock','PortHandles').Outport(1),'DataLogging','on','Name','sig1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','sig2');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        let out = frame(&ctx, &mut v, vec![]);
        assert_eq!(v.painted.highlighted_lines, 0);
        assert!(v.logs.highlighted_key.is_none());

        // Click row "sig2" (m/Gain:1) -> highlights the Gain->T line on the canvas.
        let row_pos = text_center(&out, "sig2").expect("sig2 row in Logged Signals");
        click_at(&ctx, &mut v, row_pos);
        assert_eq!(v.logs.highlighted_key.as_deref(), Some("m/Gain:1"));
        assert_eq!(
            v.painted.highlighted_lines, 1,
            "clicked signal's line must be painted highlighted"
        );

        // Click row "sig1" (m/Clock:1) -> highlight switches to Clock->Gain line.
        let out2 = frame(&ctx, &mut v, vec![]);
        let row1_pos = text_center(&out2, "sig1").expect("sig1 row in Logged Signals");
        click_at(&ctx, &mut v, row1_pos);
        assert_eq!(v.logs.highlighted_key.as_deref(), Some("m/Clock:1"));
        assert_eq!(v.painted.highlighted_lines, 1);
    }

    #[test]
    fn bd_f_new_run_replaces_previous() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','1','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','C/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','y');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;
        v.logs.compare_previous = true;
        frame(&ctx, &mut v, vec![]);

        // Run 1: Gain = 1.
        run_live_direct(&mut e, &mut v, "m");
        assert!(v.logs.previous.is_none());
        assert_eq!(v.logs.current.as_ref().unwrap().logged[0].values[0], 1.0);

        // Run 2: Gain = 4 -> previous is Run 1 (1.0), diff = 3.0.
        e.execute("set_param('m/Gain','Gain','4');").unwrap();
        v.refresh();
        sync(&mut e, &mut v);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.logs.current.as_ref().unwrap().logged[0].values[0], 4.0);
        assert_eq!(v.logs.previous.as_ref().unwrap().logged[0].values[0], 1.0);
        assert!((v.logs.last_diffs[0].1 - 3.0).abs() < 1e-12);

        // Run 3: Gain = 6 -> previous is replaced by Run 2 (4.0), diff = 2.0 (not 5.0).
        e.execute("set_param('m/Gain','Gain','6');").unwrap();
        v.refresh();
        sync(&mut e, &mut v);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.logs.current.as_ref().unwrap().logged[0].values[0], 6.0);
        assert_eq!(v.logs.previous.as_ref().unwrap().logged[0].values[0], 4.0);
        assert!(
            (v.logs.last_diffs[0].1 - 2.0).abs() < 1e-12,
            "Run 3 must compare against Run 2 (diff 2), got {}",
            v.logs.last_diffs[0].1
        );
    }

    #[test]
    fn bd_f_click_plot_sets_cursor_and_clear_resets() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','y');
             set_param('m','Solver','ode1','FixedStep','0.1','StopTime','1');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        v.logs.checked.push("m/Gain:1".into());
        frame(&ctx, &mut v, vec![]);

        // Click inside the plot rectangle to place the cursor.
        let plot_mem = egui_plot::PlotMemory::load(&ctx, egui::Id::new("bd_logs_plot"))
            .expect("logs plot memory");
        let center = plot_mem.transform().frame().center();
        let out = click_at(&ctx, &mut v, center);
        let tc = v
            .logs
            .cursor_time
            .expect("clicking logs plot must set cursor_time");
        assert!(
            (0.0..=1.0).contains(&tc),
            "cursor time should lie inside [0, 1], got {tc}"
        );

        // Click "Clear cursor" button to clear it.
        let clear_pos = text_center(&out, "Clear cursor").expect("Clear cursor button");
        click_at(&ctx, &mut v, clear_pos);
        assert!(v.logs.cursor_time.is_none());
    }

    #[test]
    fn bd_fx3_matrix_signal_shows_2x3() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','[1.5 2.25 3; 4 5.125 6]','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','mat2x3');
             set_param('m','Solver','ode1','FixedStep','0.25','StopTime','1');",
        );

        // Headless reference from sim('m').
        e.execute(
            "ref_out = sim('m');
             ref_t = ref_out.logsout{1}.Values.Time;
             ref_d = ref_out.logsout{1}.Values.Data;
             ref_final = ref_d(:,:,end);
             ref_mid = ref_d(:,:,3);",
        )
        .unwrap();
        let ref_t = matrix_col(&e, "ref_t");
        let ref_d = matrix_col(&e, "ref_d");
        let ref_final = matrix_col(&e, "ref_final");
        let ref_mid = matrix_col(&e, "ref_mid");
        assert_eq!(ref_t.len(), 5);
        assert_eq!(ref_final.len(), 6);

        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        let out = frame(&ctx, &mut v, vec![]);
        let texts = rendered_texts(&out);

        let cur = v.logs.current.as_ref().expect("run captured");
        assert_eq!(cur.logged.len(), 1);
        let entry = &cur.logged[0];
        assert_eq!(entry.name, "mat2x3");
        assert_eq!(entry.block_path, "m/Gain");
        assert_eq!(entry.port, 1);
        assert_eq!(entry.width, 6);
        assert_eq!(entry.shape, Dims::Matrix(2, 3));
        assert_eq!(entry.dims, "[2 3]");
        assert!(
            texts.iter().any(|t| t == "[2 3]"),
            "Logged Signals list must show '[2 3]', got: {texts:?}"
        );

        // Check signal -> 6 lines plotted, matching headless sim element-for-element.
        v.logs.checked.push("m/Gain:1".into());
        frame(&ctx, &mut v, vec![]);
        assert_eq!(
            v.logs.last_series.len(),
            6,
            "2x3 matrix signal must plot 6 lines"
        );
        let expected_labels = [
            "mat2x3(1,1)",
            "mat2x3(2,1)",
            "mat2x3(1,2)",
            "mat2x3(2,2)",
            "mat2x3(1,3)",
            "mat2x3(2,3)",
        ];
        for (elem, &expected_label) in expected_labels.iter().enumerate() {
            let s = &v.logs.last_series[elem];
            assert_eq!(s.label, expected_label);
            assert_eq!(s.points.len(), ref_t.len());
            for (k, &[pt_t, pt_y]) in s.points.iter().enumerate() {
                assert!((pt_t - ref_t[k]).abs() < 1e-12);
                let want = ref_d[k * 6 + elem];
                assert!(
                    (pt_y - want).abs() < 1e-12,
                    "elem {elem} sample {k}: {pt_y} vs {want}"
                );
            }
            let final_y = s.points.last().unwrap()[1];
            assert!(
                (final_y - ref_final[elem]).abs() < 1e-12,
                "final value mismatch for {expected_label}: {final_y} vs {}",
                ref_final[elem]
            );
        }

        // Hover output port -> final value displays the 2x3 matrix in format short.
        let fmt = matrust::display_format::DisplayFormat {
            compact: true,
            ..matrust::display_format::DisplayFormat::default()
        };
        let expected_final_short = matrust::display_format::disp(
            &matrust::Array::Numeric(matrust::Matrix::from_column_slice(2, 3, &ref_final).unwrap()),
            &fmt,
        )
        .unwrap()
        .unwrap();
        let expected_mid_short = matrust::display_format::disp(
            &matrust::Array::Numeric(matrust::Matrix::from_column_slice(2, 3, &ref_mid).unwrap()),
            &fmt,
        )
        .unwrap()
        .unwrap();

        let p_out = outport_pos(&v, "Gain", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        let out = frame(&ctx, &mut v, vec![]);
        let tip = v
            .last_hover_tooltip
            .as_deref()
            .expect("hovering matrix output port shows tooltip");
        assert!(tip.contains("mat2x3"), "tooltip names signal: {tip}");
        assert!(
            tip.contains("Final (t = 1):\n"),
            "tooltip has Final header: {tip}"
        );
        assert!(
            tip.contains(&expected_final_short),
            "tooltip must show 2x3 matrix in format short:\nwant:\n{expected_final_short}\ngot:\n{tip}"
        );
        let tip_texts = rendered_texts(&out);
        for row_line in expected_final_short.lines() {
            assert!(
                tip_texts.iter().any(|t| t == row_line),
                "rendered tooltip missing format short row {row_line:?}: {tip_texts:?}"
            );
        }

        // Cursor at t = 0.5 -> hover also shows the matrix at t = 0.5 in format short.
        v.logs.cursor_time = Some(0.5);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        frame(&ctx, &mut v, vec![]);
        let tip = v.last_hover_tooltip.as_deref().unwrap();
        assert!(
            tip.contains(&expected_mid_short),
            "cursor tooltip must show 2x3 matrix at t=0.5 in format short:\nwant:\n{expected_mid_short}\ngot:\n{tip}"
        );
    }

    #[test]
    fn bd_fx3_long_run_keeps_every_sample() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2.5','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','long_ramp');
             set_param('m','Solver','ode1','FixedStep','0.001','StopTime','25');",
        );

        // Headless reference from sim('m'): 25 001 samples (> Live DEFAULT_CAPACITY = 20 000).
        e.execute(
            "ref_out = sim('m');
             ref_t = ref_out.logsout{1}.Values.Time;
             ref_y = ref_out.logsout{1}.Values.Data;",
        )
        .unwrap();
        let ref_t = matrix_col(&e, "ref_t");
        let ref_y = matrix_col(&e, "ref_y");
        let live_cap = matrust::blocksim::live::DEFAULT_CAPACITY;
        assert_eq!(ref_t.len(), 25_001);
        assert!(ref_t.len() > live_cap);

        let ctx = egui::Context::default();
        v.logs.open = true;
        frame(&ctx, &mut v, vec![]);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        // Confirm the Live ring buffer really truncated this run.
        let live = v.run.live().expect("Live attached");
        let live_logged = live
            .snapshot()
            .into_iter()
            .find(|tr| tr.kind == "Logged")
            .expect("Live logged trace");
        assert_eq!(
            live_logged.t.len(),
            live_cap,
            "Live ring should be capped at DEFAULT_CAPACITY"
        );
        assert!(
            *live_logged.t.front().unwrap() > 0.0,
            "Live ring drops early samples"
        );

        // BdLogs must hold EVERY sample from logsout, not the capped ring.
        let entry = &v.logs.current.as_ref().unwrap().logged[0];
        assert_eq!(entry.t.len(), ref_t.len());
        assert_eq!(entry.values.len(), ref_y.len());
        assert!((*entry.t.front().unwrap() - ref_t[0]).abs() < 1e-12);
        assert!((*entry.values.front().unwrap() - ref_y[0]).abs() < 1e-12);
        assert!((*entry.t.back().unwrap() - *ref_t.last().unwrap()).abs() < 1e-12);
        assert!((*entry.values.back().unwrap() - *ref_y.last().unwrap()).abs() < 1e-12);
        // Sample 1000 (t = 1.0) was evicted from the 20k ring but is present here.
        assert!((entry.t[1000] - ref_t[1000]).abs() < 1e-12);
        assert!((entry.values[1000] - ref_y[1000]).abs() < 1e-12);

        // Plotting decimates for display only while preserving exact first/last endpoints.
        v.logs.checked.push("m/Gain:1".into());
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.logs.last_series.len(), 1);
        let pts = &v.logs.last_series[0].points;
        assert!(pts.len() <= MAX_PLOT_POINTS);
        assert!((pts[0][0] - ref_t[0]).abs() < 1e-12);
        assert!((pts[0][1] - ref_y[0]).abs() < 1e-12);
        let last = pts.last().unwrap();
        assert!((last[0] - *ref_t.last().unwrap()).abs() < 1e-12);
        assert!((last[1] - *ref_y.last().unwrap()).abs() < 1e-12);

        // Cursor at t = 0.0 (dropped by Live ring) resolves cleanly in hover tooltip.
        v.logs.cursor_time = Some(0.0);
        let p_out = outport_pos(&v, "Gain", 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p_out)]);
        frame(&ctx, &mut v, vec![]);
        let tip = v.last_hover_tooltip.as_deref().unwrap();
        assert!(tip.contains("Final (t = 25): 62.5"), "tip: {tip}");
        assert!(tip.contains("At t = 0: 0"), "tip: {tip}");
    }

    #[test]
    fn bd_fx3_worker_run_delivers_logsout_end_to_end() {
        use crate::worker::{Job, Worker};
        use std::time::{Duration, Instant};

        let ctx = egui::Context::default();
        let mut worker = Worker::new(ctx.clone());

        let wait_reply = |worker: &Worker, what: &str| {
            let start = Instant::now();
            loop {
                if let Ok(reply) = worker.receive.try_recv() {
                    return reply;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "timed out waiting for worker {what}"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        };

        // Build a model with both a 2x3 matrix logged signal and > 20 000 samples.
        let setup_code = "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Mat','Gain','[1 2 3; 4 5 6]','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[340 80 400 120]);
             add_line('m','Clock/1','Mat/1');
             add_line('m','Mat/1','T/1');
             set_param(get_param('m/Mat','PortHandles').Outport(1),'DataLogging','on','Name','M');
             set_param('m','Solver','ode1','FixedStep','0.001','StopTime','21');";
        worker
            .send
            .send(worker.request(Job::Script(setup_code.into())))
            .unwrap();
        let reply = wait_reply(&worker, "setup command");
        assert!(reply.result.is_ok(), "setup failed: {:?}", reply.result);

        worker
            .send
            .send(worker.request(Job::BlockDiagramSnapshot(Some("m".into()), 0)))
            .unwrap();
        let snap_reply = wait_reply(&worker, "snapshot");
        let mut v = BdView::default();
        v.open = true;
        v.library.open = false;
        v.logs.open = true;
        v.show_model("m");
        v.receive(snap_reply.block_diagram.expect("snapshot"));
        frame(&ctx, &mut v, vec![]);

        // Run via Job::BlockDiagramRun on the real worker.
        worker
            .send
            .send(worker.request(Job::BlockDiagramRun("m".into())))
            .unwrap();
        let run_reply = wait_reply(&worker, "BlockDiagramRun");
        assert!(
            run_reply.result.is_ok(),
            "BlockDiagramRun failed: {:?}",
            run_reply.result
        );
        let finished = run_reply
            .block_diagram_run
            .expect("Finished.block_diagram_run populated");
        assert!(
            finished.logs.is_some(),
            "Worker must attach logsout LoggedSignals to RunFinished"
        );
        v.receive_run_finished(finished, None, run_reply.block_revision);
        frame(&ctx, &mut v, vec![]);
        worker.shutdown();

        let cur = v.logs.current.as_ref().expect("run captured");
        assert_eq!(cur.logged.len(), 1);
        let entry = &cur.logged[0];
        assert_eq!(entry.name, "M");
        assert_eq!(entry.dims, "[2 3]");
        assert_eq!(entry.shape, Dims::Matrix(2, 3));
        assert_eq!(entry.t.len(), 21_001);
        assert_eq!(entry.values.len(), 21_001 * 6);
        assert!((*entry.t.front().unwrap() - 0.0).abs() < 1e-12);
        assert!((*entry.t.back().unwrap() - 21.0).abs() < 1e-12);
        // Final sample at t = 21: 21 * [1 2 3; 4 5 6] in column-major order.
        let (_, final_vals) = final_sample(&entry.t, &entry.values, entry.width).unwrap();
        let expected_final = [21.0, 84.0, 42.0, 105.0, 63.0, 126.0];
        for (a, b) in final_vals.iter().zip(expected_final) {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }
    }

    #[test]
    fn bd_fx3_matrix_compare_two_runs_and_dims_mix() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 40 100 80]);
             add_block('simulink/Math Operations/Gain','m/Scalar','Gain','2','Position',[180 40 240 80]);
             add_block('simulink/Sinks/Terminator','m/T1','Position',[340 40 400 80]);
             add_line('m','Clock/1','Scalar/1');
             add_line('m','Scalar/1','T1/1');
             add_block('simulink/Sources/Constant','m/Vec3','Value','[1 2 3]','Position',[40 120 100 160]);
             add_block('simulink/Sinks/Terminator','m/T2','Position',[200 120 260 160]);
             add_line('m','Vec3/1','T2/1');
             add_block('simulink/Math Operations/Gain','m/Mat','Gain','[1 2 3; 4 5 6]','Position',[180 200 240 240]);
             add_block('simulink/Sinks/Terminator','m/T3','Position',[340 200 400 240]);
             add_line('m','Clock/1','Mat/1');
             add_line('m','Mat/1','T3/1');
             set_param(get_param('m/Scalar','PortHandles').Outport(1),'DataLogging','on','Name','s');
             set_param(get_param('m/Vec3','PortHandles').Outport(1),'DataLogging','on','Name','v3');
             set_param(get_param('m/Mat','PortHandles').Outport(1),'DataLogging','on','Name','m23');
             set_param('m','Solver','ode1','FixedStep','0.5','StopTime','1');",
        );

        let ctx = egui::Context::default();
        v.logs.open = true;
        v.logs.compare_previous = true;
        frame(&ctx, &mut v, vec![]);

        // Run 1 (all 3 logged signals are auto-checked by default; focus on Mat for overlay check).
        run_live_direct(&mut e, &mut v, "m");
        assert_eq!(v.logs.checked.len(), 3);
        v.logs.checked = vec!["m/Mat:1".into()];
        let out = frame(&ctx, &mut v, vec![]);
        let texts = rendered_texts(&out);
        for dim_text in ["[1]", "[3]", "[2 3]"] {
            assert!(
                texts.iter().any(|t| t == dim_text),
                "expected dims {dim_text} in list: {texts:?}"
            );
        }

        // Run 2: bump entry (2,3) of Mat from 6 to 10 -> max |diff| at t=1 is |10 - 6| = 4.
        e.execute("set_param('m/Mat','Gain','[1 2 3; 4 5 10]');")
            .unwrap();
        v.refresh();
        sync(&mut e, &mut v);
        run_live_direct(&mut e, &mut v, "m");
        frame(&ctx, &mut v, vec![]);

        assert_eq!(
            v.logs.last_series.len(),
            12,
            "6 current + 6 previous overlay lines for 2x3 matrix"
        );
        for elem in 0..6 {
            let cur_s = &v.logs.last_series[elem * 2];
            let prev_s = &v.logs.last_series[elem * 2 + 1];
            assert!(!cur_s.is_previous);
            assert!(prev_s.is_previous);
            assert_eq!(cur_s.color, prev_s.color);
        }
        let mat_diff = v
            .logs
            .last_diffs
            .iter()
            .find(|(k, _)| k == "m/Mat:1")
            .map(|(_, d)| *d)
            .expect("max |diff| for 2x3 matrix");
        assert!((mat_diff - 4.0).abs() < 1e-12, "got {mat_diff}");
    }

    #[test]
    fn bd_fx3_engine_last_logs_edge_cases() {
        let mut e = Engine::default();
        assert!(e.blocksim_last_logs("missing").is_none());

        e.execute(
            "new_system('m1');
             add_block('simulink/Sources/Constant','m1/C','Value','[1 2; 3 4]','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Terminator','m1/T','Position',[220 80 280 120]);
             add_line('m1','C/1','T/1');
             set_param('m1','Solver','ode1','FixedStep','0.5','StopTime','1');",
        )
        .unwrap();
        // Never run yet -> None.
        assert!(e.blocksim_last_logs("m1").is_none());

        // Run with 0 logged signals -> Some([]).
        e.execute("set_param('m1','SimulationCommand','start');")
            .unwrap();
        assert_eq!(e.blocksim_last_logs("m1"), Some(Vec::new()));

        // Enable logging with a custom SignalLoggingName.
        e.execute(
            "set_param('m1','SignalLoggingName','mylogs');
             set_param(get_param('m1/C','PortHandles').Outport(1),'DataLogging','on','Name','M22');
             set_param('m1','SimulationCommand','start');",
        )
        .unwrap();
        let logs = e
            .blocksim_last_logs("m1")
            .expect("custom SignalLoggingName");
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].name, "M22");
        assert_eq!(logs[0].dims, Dims::Matrix(2, 2));
        assert_eq!(logs[0].times.len(), 3);

        // A second never-run model must not pick up m1's workspace `out`.
        e.execute("new_system('m2');").unwrap();
        assert!(e.blocksim_last_logs("m2").is_none());

        // ReturnWorkspaceOutputs = 'off': reads workspace variable, and clears when logging is turned off.
        e.execute(
            "set_param('m1','ReturnWorkspaceOutputs','off','SignalLoggingName','logsout');
             set_param('m1','SimulationCommand','start');",
        )
        .unwrap();
        let logs = e
            .blocksim_last_logs("m1")
            .expect("ReturnWorkspaceOutputs off");
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].dims, Dims::Matrix(2, 2));

        e.execute(
            "set_param(get_param('m1/C','PortHandles').Outport(1),'DataLogging','off');
             set_param('m1','SimulationCommand','start');",
        )
        .unwrap();
        assert_eq!(
            e.blocksim_last_logs("m1"),
            Some(Vec::new()),
            "disabling logging with ReturnWorkspaceOutputs off must not return stale logsout"
        );
    }

    #[test]
    fn bd_u1_m7_logs_plot_stays_in_bounds_and_fills_width_when_empty() {
        let (mut e, mut v) = setup(
            "new_system('demo2_mass_spring_damper_long_model_name');
             add_block('simulink/Sources/Clock','demo2_mass_spring_damper_long_model_name/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','demo2_mass_spring_damper_long_model_name/DisplacementVeryLongBlockName','Gain','2','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','demo2_mass_spring_damper_long_model_name/T','Position',[320 80 380 120]);
             add_line('demo2_mass_spring_damper_long_model_name','Clock/1','DisplacementVeryLongBlockName/1');
             add_line('demo2_mass_spring_damper_long_model_name','DisplacementVeryLongBlockName/1','T/1');
             set_param(get_param('demo2_mass_spring_damper_long_model_name/DisplacementVeryLongBlockName','PortHandles').Outport(1),'DataLogging','on');
             set_param('demo2_mass_spring_damper_long_model_name','Solver','ode1','FixedStep','0.2','StopTime','1');",
        );
        v.show_model("demo2_mass_spring_damper_long_model_name");
        sync(&mut e, &mut v);
        v.logs.open = true;

        let ctx = egui::Context::default();
        let run_at = |v: &mut BdView, w: f32, h: f32| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h))),
                ..Default::default()
            };
            crate::headless::run(&ctx, input, |ui| v.ui(ui))
        };

        // Empty state at 1280 px: plot right edge must reach the panel right edge (no ~350 px gap).
        run_at(&mut v, 1280.0, 800.0);
        run_at(&mut v, 1280.0, 800.0);
        let empty_plot = v.logs.last_plot_rect.expect("empty plot rect");
        assert!(
            empty_plot.right() >= 1280.0 - 20.0 && empty_plot.right() <= 1280.0 + 1.0,
            "empty Logged Signals plot must fill to the right edge without gap: {empty_plot:?}"
        );

        // Populated state with very long block path at 800 px: list + plot + legend stay inside window.
        run_live_direct(&mut e, &mut v, "demo2_mass_spring_damper_long_model_name");
        run_at(&mut v, 800.0, 640.0);
        let out = run_at(&mut v, 800.0, 640.0);
        let list_r = v.logs.last_list_rect.expect("populated list rect");
        let plot_r = v.logs.last_plot_rect.expect("populated plot rect");
        assert!(
            list_r.right() < plot_r.left() && plot_r.right() <= 800.0 + 1.0,
            "list ({list_r:?}) and plot ({plot_r:?}) must not overlap or exceed 800 px window"
        );
        // Every rendered text shape inside the plot band must stay inside the 800 px window.
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                let r = t.visual_bounding_rect();
                if r.top() >= plot_r.top() - 2.0 {
                    assert!(
                        r.right() <= 800.0 + 2.0,
                        "Logged Signals text '{}' ({r:?}) must stay inside 800 px window",
                        t.galley.text()
                    );
                }
            }
        }
    }

    #[test]
    fn bd_u1_s16_n10_newly_logged_signal_auto_checked_and_cursor_hint_only_with_data() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/Gain','Gain','2','Position',[180 80 240 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[320 80 380 120]);
             add_line('m','Clock/1','Gain/1');
             add_line('m','Gain/1','T/1');
             set_param(get_param('m/Gain','PortHandles').Outport(1),'DataLogging','on','Name','sig_a');
             set_param('m','Solver','ode1','FixedStep','0.2','StopTime','1');",
        );
        let ctx = egui::Context::default();
        v.logs.open = true;

        // N10: before any run, "Click plot to set cursor" must NOT show.
        let out_empty = frame(&ctx, &mut v, vec![]);
        let texts_empty = rendered_texts(&out_empty);
        assert!(
            !texts_empty
                .iter()
                .any(|t| t.contains("Click plot to set cursor")),
            "cursor hint must not show when there is no plot data: {texts_empty:?}"
        );

        // S16: after first run, newly logged signal is checked and plotted by default,
        // and N10: cursor hint appears because plot now has data.
        run_live_direct(&mut e, &mut v, "m");
        let out_run = frame(&ctx, &mut v, vec![]);
        let texts_run = rendered_texts(&out_run);
        assert!(
            v.logs.checked.iter().any(|k| k == "m/Gain:1"),
            "newly logged signal must be checked by default"
        );
        assert_eq!(
            v.logs.last_series.len(),
            1,
            "auto-checked signal must plot immediately after first run"
        );
        assert!(
            texts_run
                .iter()
                .any(|t| t.contains("Click plot to set cursor")),
            "cursor hint should show when plot has data: {texts_run:?}"
        );

        // Untick the signal and re-run -> stays unticked and cursor hint hides again.
        v.logs.checked.clear();
        run_live_direct(&mut e, &mut v, "m");
        let out_unticked = frame(&ctx, &mut v, vec![]);
        let texts_unticked = rendered_texts(&out_unticked);
        assert!(
            v.logs.checked.is_empty(),
            "manually unticked signal must stay unticked across re-runs"
        );
        assert!(v.logs.last_series.is_empty());
        assert!(
            !texts_unticked
                .iter()
                .any(|t| t.contains("Click plot to set cursor")),
            "cursor hint must hide when no checked signal has data: {texts_unticked:?}"
        );
    }

    #[test]
    fn bd_u2_n9_empty_logged_plot_shows_run_hint() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','2','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/G','Gain','3','Position',[160 80 220 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[280 80 340 120]);
             add_line('m','C/1','G/1');
             add_line('m','G/1','T/1');
             set_param(get_param('m/G','PortHandles').Outport(1),'DataLogging','on');
             set_param('m','Solver','ode1','StopTime','1','FixedStep','0.5');",
        );
        v.logs.open = true;
        let ctx = egui::Context::default();

        // Before running, empty Logged Signals plot shows "Run the model to see data".
        let out_empty = frame(&ctx, &mut v, vec![]);
        let texts_empty = rendered_texts(&out_empty);
        assert!(
            texts_empty.iter().any(|t| t == "Run the model to see data"),
            "empty Logged plot must display run hint: {texts_empty:?}"
        );

        // After running, signal plots and run hint disappears.
        run_live_direct(&mut e, &mut v, "m");
        let out_run = frame(&ctx, &mut v, vec![]);
        let texts_run = rendered_texts(&out_run);
        assert!(
            !texts_run.iter().any(|t| t == "Run the model to see data"),
            "populated Logged plot must hide run hint: {texts_run:?}"
        );
    }

    #[test]
    fn bd_u3_n4_empty_plot_hint_has_backing_and_consistent_logged_text() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','2','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Terminator','m/T','Position',[160 80 220 120]);
             add_line('m','C/1','T/1');
             set_param('m','Solver','ode1','StopTime','1','FixedStep','0.5');",
        );
        v.logs.open = true;
        let ctx = egui::Context::default();
        let p = crate::tokens::palette(&ctx);

        // Before run: hint has an opaque surface backing rect behind it so the zero axis never strikes through.
        let out_before = frame(&ctx, &mut v, vec![]);
        let hint_rect = out_before
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Run the model to see data" => {
                    Some(t.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("empty plot hint text");
        let has_backing = out_before.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => {
                r.fill == p.surface && r.rect.contains_rect(hint_rect.shrink(1.0))
            }
            _ => false,
        });
        assert!(
            has_backing,
            "empty plot hint must be painted on an opaque surface backing rect"
        );

        // After a run with zero logged signals: plot hint matches the list message (not "Run the model to see data").
        run_live_direct(&mut e, &mut v, "m");
        let out_after = frame(&ctx, &mut v, vec![]);
        let texts_after = rendered_texts(&out_after);
        assert!(
            texts_after
                .iter()
                .any(|t| t == "No logged signals in the last run"),
            "empty logged plot after run must report no logged signals: {texts_after:?}"
        );
        assert!(
            !texts_after.iter().any(|t| t == "Run the model to see data"),
            "plot must not tell user to run after a run already completed: {texts_after:?}"
        );
    }

    #[test]
    fn bd_u3_n9_block_column_truncates_from_left() {
        let ctx = egui::Context::default();
        let mut truncated = String::new();
        let full = "demo2_mass_spring_damper/Displacement";
        let _ = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    truncated = truncate_left(full, 110.0, &font, ui.painter());
                });
            },
        );
        assert!(
            truncated.starts_with('\u{2026}'),
            "long block path must truncate from the left with ellipsis: {truncated:?}"
        );
        assert!(
            truncated.ends_with("Displacement"),
            "left-truncated block path must preserve the trailing block name: {truncated:?}"
        );
    }
}
