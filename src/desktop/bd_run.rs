//! Block Diagram run control toolbar (stage 3 e): Run, Pause/Continue, Stop,
//! StopTime field, status text (`stopped` / `initializing` / `running` /
//! `paused` / `terminating`) and simulation time.
//!
//! Run submits `Job::BlockDiagramRun(model)` on the worker, which attaches the
//! model's `Arc<Live>` and publishes it immediately while executing
//! `set_param(model,'SimulationCommand','start')`. Pause, Continue and Stop
//! write `Live`'s atomic flags directly from the UI thread (never through a
//! queued worker job, because the worker is busy running the solver).
use super::bd_edit::{EditPlan, matlab_char};
use super::tokens;
use eframe::egui::{self, RichText};
use matrust::blocksim::Diagram;
use matrust::blocksim::live::{Live, Status};
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub const STOP_TIME_ID: &str = "bd_stop_time";

/// Completion payload of `Job::BlockDiagramRun` returned from the worker.
#[derive(Clone, Debug)]
pub struct RunFinished {
    pub model: String,
    pub live: Option<Arc<Live>>,
    /// Logged signals read from the finished run's `logsout` Dataset (`None`
    /// if unavailable, e.g. on error or Live-only callers).
    pub logs: Option<Vec<matrust::LoggedSignal>>,
    /// Warning lines emitted during the run (e.g. algebraic-loop warnings).
    pub warnings: Vec<String>,
    /// Failure message from a toolbar run (the Command Window shows it too).
    pub error: Option<String>,
    /// True when the run terminated because the user requested Stop.
    pub stopped: bool,
}

/// Action emitted by the run toolbar during a frame.
#[derive(Clone, Debug, PartialEq)]
pub enum RunAction {
    None,
    /// Queue a `set_param(m, 'StopTime', ...)` edit job.
    CommitStopTime(EditPlan),
    /// Queue the StopTime edit and start a run as soon as it succeeds.
    CommitStopTimeThenRun(EditPlan),
    /// A new run was queued (`pending_run` is populated); clear open sink windows.
    RunStarted,
}

/// Run control state for the currently shown Block Diagram model.
#[derive(Default)]
pub struct BdRun {
    /// Model name `live` belongs to.
    model: Option<String>,
    /// Shared Live view attached to the open model; kept after a run ends.
    live: Option<Arc<Live>>,
    /// Model queued for `Job::BlockDiagramRun`.
    pending_run: Option<String>,
    /// A `Job::BlockDiagramRun` is currently running on the worker thread.
    pub(super) run_in_flight: bool,
    /// User pressed Stop before `Arc<Live>` arrived from the worker.
    pending_stop: bool,
    /// Start a run as soon as the pending StopTime edit completes cleanly.
    run_after_edit: bool,
    /// Keep sink windows cleared after starting a new run until the new run
    /// enters Running/Paused or finishes successfully.
    cleared_for_new_run: bool,
    /// Current text of the StopTime toolbar input.
    pub stop_time_text: String,
    /// Inline validation error for the StopTime toolbar input (rejected before undo stack).
    pub stop_time_error: Option<String>,
    /// Last StopTime value synced from the Diagram snapshot.
    synced_stop_time: String,
    /// Whether the StopTime TextEdit had keyboard focus on the last frame.
    stop_time_focused: bool,
}

impl BdRun {
    /// Clears all run state when the model closes or switches.
    pub fn reset(&mut self) {
        self.model = None;
        self.live = None;
        self.pending_run = None;
        self.run_in_flight = false;
        self.pending_stop = false;
        self.run_after_edit = false;
        self.cleared_for_new_run = false;
        self.stop_time_text.clear();
        self.stop_time_error = None;
        self.synced_stop_time.clear();
        self.stop_time_focused = false;
    }

    /// Whether the shown model has run to an end and nothing runs now.
    pub fn has_finished(&self) -> bool {
        !self.is_running()
            && !self.cleared_for_new_run
            && self
                .live
                .as_ref()
                .is_some_and(|live| live.status() == Status::Stopped && live.time() > 0.)
    }

    /// The shown model got a new name (Save As): its last run stays.
    pub fn rename_model(&mut self, old: &str, new: &str) {
        if self.model.as_deref() == Some(old) {
            self.model = Some(new.to_string());
            if let Some(live) = &self.live {
                live.rename_model(old, new);
            }
        }
    }

    /// Syncs the model name and StopTime field from the latest `Diagram` snapshot.
    pub fn sync_from_diagram(&mut self, d: &Diagram) {
        let diag_stop = d
            .config
            .get("StopTime")
            .map(String::as_str)
            .unwrap_or("10.0");
        let switched = self.model.as_deref() != Some(d.name.as_str());
        if switched {
            self.model = Some(d.name.clone());
            self.live = None;
            self.pending_run = None;
            self.pending_stop = false;
            self.run_after_edit = false;
            self.cleared_for_new_run = false;
            self.stop_time_text = diag_stop.to_string();
            self.stop_time_error = None;
            self.synced_stop_time = diag_stop.to_string();
        } else if !self.stop_time_focused && self.synced_stop_time != diag_stop {
            self.stop_time_text = diag_stop.to_string();
            self.stop_time_error = None;
            self.synced_stop_time = diag_stop.to_string();
        }
    }

    /// Attaches the shared `Arc<Live>` for `model` (from `Worker::take_bd_live`
    /// or direct engine tests). Applies a pending Stop if the user clicked Stop
    /// before the worker published `Live`.
    pub fn attach_live(&mut self, model: &str, live: Arc<Live>) {
        if self.model.is_none() || self.model.as_deref() == Some(model) {
            if self.pending_stop {
                live.stop.store(true, Ordering::Release);
                live.pause.store(false, Ordering::Release);
                self.pending_stop = false;
            }
            self.model = Some(model.to_string());
            self.live = Some(live);
        }
    }

    /// The attached `Live`, if any.
    pub fn live(&self) -> Option<&Arc<Live>> {
        self.live.as_ref()
    }

    /// The `Live` whose data should be displayed by live sink windows (`None`
    /// while cleared for a new run that has not started stepping yet).
    pub fn visible_live(&self) -> Option<&Arc<Live>> {
        if self.cleared_for_new_run {
            None
        } else {
            self.live.as_ref()
        }
    }

    /// Polls the live status once per frame to un-clear sink windows once a new
    /// run has passed initialization and begun stepping.
    pub fn poll(&mut self) {
        if self.cleared_for_new_run
            && self
                .live
                .as_ref()
                .is_some_and(|l| matches!(l.status(), Status::Running | Status::Paused))
        {
            self.cleared_for_new_run = false;
        }
    }

    /// Whether a simulation is currently active (in flight, initializing,
    /// running, paused or terminating).
    pub fn is_running(&self) -> bool {
        self.run_in_flight
            || self
                .live
                .as_ref()
                .is_some_and(|l| l.status() != Status::Stopped)
    }

    /// Status label shown in the toolbar:
    /// `stopped` / `initializing` / `running` / `paused` / `terminating`.
    pub fn status_text(&self) -> &'static str {
        match self.live.as_ref() {
            Some(live) => {
                let s = live.status();
                if s != Status::Stopped && live.stop.load(Ordering::Acquire) {
                    "terminating"
                } else if s == Status::Stopped && self.run_in_flight {
                    if self.pending_stop {
                        "terminating"
                    } else {
                        "initializing"
                    }
                } else {
                    s.name()
                }
            }
            None if self.run_in_flight => {
                if self.pending_stop {
                    "terminating"
                } else {
                    "initializing"
                }
            }
            None => "stopped",
        }
    }

    /// Current simulation time (0 before any run or while cleared for a new run).
    pub fn sim_time(&self) -> f64 {
        if self.cleared_for_new_run {
            0.0
        } else {
            self.live.as_ref().map_or(0.0, |l| l.time())
        }
    }

    /// Requests starting a simulation of `d`. If the StopTime field has an
    /// uncommitted edit, validates and commits it first and queues the run right after.
    pub fn request_run(&mut self, d: &Diagram) -> RunAction {
        if self.is_running() || self.pending_run.is_some() {
            return RunAction::None;
        }
        let trimmed = self.stop_time_text.trim();
        let old = d
            .config
            .get("StopTime")
            .map(String::as_str)
            .unwrap_or("10.0");
        if trimmed != old {
            if let Err(msg) = validate_stop_time(trimmed) {
                self.stop_time_error = Some(msg);
                return RunAction::None;
            }
            self.stop_time_error = None;
            if let Some(plan) = plan_stop_time(d, trimmed) {
                self.run_after_edit = true;
                return RunAction::CommitStopTimeThenRun(plan);
            }
        } else if parse_stop_time(trimmed).is_none() {
            self.stop_time_error = Some("Enter a number or inf".into());
            return RunAction::None;
        } else {
            self.stop_time_error = None;
        }
        self.queue_run(&d.name);
        RunAction::RunStarted
    }

    fn queue_run(&mut self, model: &str) {
        self.model = Some(model.to_string());
        self.live = None;
        self.pending_run = Some(model.to_string());
        self.pending_stop = false;
        self.cleared_for_new_run = true;
    }

    /// Called when an edit job finishes; starts the deferred run if one was
    /// waiting on a StopTime commit.
    pub fn on_edit_finished(&mut self, model: &str, ok: bool) -> bool {
        if !self.run_after_edit {
            return false;
        }
        self.run_after_edit = false;
        if ok {
            self.queue_run(model);
            true
        } else {
            false
        }
    }

    /// Takes the next pending model name for `Job::BlockDiagramRun`.
    pub fn take_pending_run(&mut self) -> Option<String> {
        if self.run_in_flight {
            return None;
        }
        let model = self.pending_run.take()?;
        self.run_in_flight = true;
        Some(model)
    }

    /// Restores in-flight state if the worker rejected job submission.
    pub fn abort_in_flight(&mut self) {
        self.run_in_flight = false;
        self.pending_stop = false;
    }

    /// Called when `Job::BlockDiagramRun` completes on the worker.
    /// Returns the finished run's `Arc<Live>` when the run succeeded so
    /// downstream viewers (such as Logged Signals) can capture its snapshot.
    pub fn receive_run(
        &mut self,
        model: &str,
        live: Option<Arc<Live>>,
        ok: bool,
    ) -> Option<Arc<Live>> {
        self.run_in_flight = false;
        self.pending_stop = false;
        if let Some(l) = live {
            self.attach_live(model, l);
        }
        if ok {
            self.cleared_for_new_run = false;
            self.live.clone()
        } else {
            None
        }
    }

    /// Completes a `Job::BlockDiagramRun` reply and hands the run's `logsout`
    /// signals (falling back to the `Live` snapshot if absent) to `BdLogs`.
    pub fn finish_run(
        &mut self,
        finished: RunFinished,
        ok: bool,
        diagram: Option<&Diagram>,
        logs_panel: &mut super::bd_logs::BdLogs,
    ) {
        // While it ran, the user may have chosen another model.
        let other_shown = self.model.as_ref().is_some_and(|m| *m != finished.model);
        let own = finished.live.clone().filter(|_| ok);
        let shown = self.receive_run(&finished.model, finished.live, ok);
        if let Some(live) = if other_shown { own } else { shown } {
            logs_panel.on_run_finished(&finished.model, diagram, &live, finished.logs);
        }
    }

    /// Toggles pause / continue by writing `Live::pause` directly from the UI
    /// thread (never through a queued worker job).
    pub fn request_pause_or_continue(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        if live.stop.load(Ordering::Acquire) {
            return;
        }
        match live.status() {
            Status::Paused => live.pause.store(false, Ordering::Release),
            Status::Running | Status::Initializing => live.pause.store(true, Ordering::Release),
            Status::Stopped => {}
        }
    }

    /// Requests stopping the active run by writing `Live::stop` and clearing
    /// `Live::pause` directly from the UI thread (never through a queued job).
    pub fn request_stop(&mut self) {
        if let Some(live) = &self.live {
            if live.status() != Status::Stopped {
                live.stop.store(true, Ordering::Release);
                live.pause.store(false, Ordering::Release);
            } else if self.run_in_flight {
                live.stop.store(true, Ordering::Release);
                live.pause.store(false, Ordering::Release);
                self.pending_stop = true;
            }
        } else if self.run_in_flight {
            self.pending_stop = true;
        }
    }

    /// Renders the run/pause/stop toolbar row with StopTime, status and sim time.
    #[allow(dead_code)]
    pub fn toolbar_ui(
        &mut self,
        ui: &mut egui::Ui,
        d: Option<&Diagram>,
        edit_busy: bool,
    ) -> RunAction {
        self.toolbar_ui_with_extra(ui, d, edit_busy, |_| {})
    }

    /// Renders the run/pause/stop toolbar row plus optional trailing controls
    /// inside the same wrapped horizontal flow.
    pub fn toolbar_ui_with_extra(
        &mut self,
        ui: &mut egui::Ui,
        d: Option<&Diagram>,
        edit_busy: bool,
        extra: impl FnOnce(&mut egui::Ui),
    ) -> RunAction {
        let p = tokens::palette(ui.ctx());
        let mut action = RunAction::None;
        let running = self.is_running();
        let status = self.status_text();
        let paused = status == "paused";
        let terminating = status == "terminating";
        let can_run = d.is_some() && !running && !edit_busy && self.pending_run.is_none();
        let can_pause = running && !terminating && self.live.is_some();
        let can_stop = running && !terminating;

        egui::Panel::top("bd_run_toolbar")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8)),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.set_min_height(tokens::CONTROL);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = tokens::XS;
                    if ui
                        .add_enabled(can_run, egui::Button::new("Run"))
                        .on_hover_text("Run simulation (Ctrl+T)")
                        .clicked()
                        && let Some(d) = d
                    {
                        action = self.request_run(d);
                    }
                    let pause_label = if paused { "Continue" } else { "Pause" };
                    let pause_tip = if paused {
                        "Resume paused simulation"
                    } else {
                        "Pause running simulation"
                    };
                    let btn_font = egui::TextStyle::Button.resolve(ui.style());
                    let pause_w = ui
                        .painter()
                        .layout_no_wrap("Continue".to_owned(), btn_font.clone(), p.text)
                        .size()
                        .x
                        .max(
                            ui.painter()
                                .layout_no_wrap("Pause".to_owned(), btn_font, p.text)
                                .size()
                                .x,
                        )
                        + 2.0 * ui.spacing().button_padding.x
                        + 2.0;
                    if ui
                        .add_enabled(
                            can_pause,
                            egui::Button::new(pause_label).min_size(egui::vec2(pause_w, 0.0)),
                        )
                        .on_hover_text(pause_tip)
                        .clicked()
                    {
                        self.request_pause_or_continue();
                    }
                    if ui
                        .add_enabled(can_stop, egui::Button::new("Stop"))
                        .on_hover_text("Stop simulation (Ctrl+Shift+T)")
                        .clicked()
                    {
                        self.request_stop();
                    }

                    ui.separator();
                    ui.label(RichText::new("Stop time").color(p.text_muted));
                    let stop_id = egui::Id::new(STOP_TIME_ID);
                    let had_focus_before = ui.memory(|m| m.has_focus(stop_id));
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let edit_resp = ui.add_enabled(
                        d.is_some() && !running && !edit_busy,
                        egui::TextEdit::singleline(&mut self.stop_time_text)
                            .id(stop_id)
                            .desired_width(68.0),
                    );
                    if edit_resp.changed() && validate_stop_time(&self.stop_time_text).is_ok() {
                        self.stop_time_error = None;
                    }
                    let was_focused = self.stop_time_focused;
                    self.stop_time_focused = edit_resp.has_focus();
                    let entered_stop = (had_focus_before || edit_resp.has_focus()) && enter;
                    if entered_stop {
                        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    }
                    let commit_stop = (was_focused && edit_resp.lost_focus()) || entered_stop;
                    if commit_stop
                        && matches!(action, RunAction::None)
                        && let Some(d) = d
                    {
                        let trimmed = self.stop_time_text.trim();
                        let old = d
                            .config
                            .get("StopTime")
                            .map(String::as_str)
                            .unwrap_or("10.0");
                        if trimmed != old {
                            match validate_stop_time(trimmed) {
                                Ok(_) => {
                                    self.stop_time_error = None;
                                    if let Some(plan) = plan_stop_time(d, trimmed) {
                                        action = RunAction::CommitStopTime(plan);
                                    }
                                }
                                Err(msg) => {
                                    self.stop_time_error = Some(msg);
                                }
                            }
                        } else if parse_stop_time(trimmed).is_none() {
                            self.stop_time_error = Some("Enter a number or inf".into());
                        } else {
                            self.stop_time_error = None;
                        }
                    }
                    if let Some(err) = &self.stop_time_error {
                        ui.painter().rect_stroke(
                            edit_resp.rect,
                            tokens::CONTROL_RADIUS as f32,
                            egui::Stroke::new(1.5, p.error),
                            egui::StrokeKind::Outside,
                        );
                        ui.label(RichText::new(err).size(tokens::CAPTION).color(p.error));
                    }

                    ui.separator();
                    if paused {
                        egui::Frame::new()
                            .fill(p.accent_soft)
                            .corner_radius(tokens::CHIP_RADIUS)
                            .inner_margin(egui::Margin::symmetric(tokens::XS as i8, 1))
                            .show(ui, |ui| {
                                ui.label(RichText::new(status).color(p.accent_text).strong());
                            });
                    } else {
                        let status_color = match status {
                            "running" | "initializing" => p.accent,
                            "terminating" => p.text,
                            _ => p.text_muted,
                        };
                        ui.label(RichText::new(status).color(status_color).strong());
                    }
                    ui.label(RichText::new("\u{b7}").color(p.text_muted));
                    ui.label(
                        RichText::new(format!("t = {}", format_sim_time(self.sim_time())))
                            .color(p.text),
                    );
                    extra(ui);
                });
            });

        action
    }
}

/// Validates a StopTime input string before committing it to `set_param` or
/// pushing it onto the Undo stack. Accepts finite non-negative numbers.
pub fn validate_stop_time(value: &str) -> Result<f64, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Enter a number".into());
    }
    match parse_stop_time(trimmed) {
        Some(v) if v >= 0.0 => Ok(v),
        Some(_) => Err("Must be >= 0".into()),
        None => Err("Enter a number or inf".into()),
    }
}

/// A Stop time entry: a finite number, or `inf`/`Inf` to run until Stop (N16).
pub fn parse_stop_time(value: &str) -> Option<f64> {
    match value.trim() {
        "inf" | "Inf" => Some(f64::INFINITY),
        t => t.parse::<f64>().ok().filter(|v| v.is_finite()),
    }
}

/// Builds an undoable `set_param(model, 'StopTime', value)` plan when `value`
/// is a valid non-negative number (or inf) differing from the diagram's current `StopTime`.
pub fn plan_stop_time(d: &Diagram, value: &str) -> Option<EditPlan> {
    let trimmed = value.trim();
    if validate_stop_time(trimmed).is_err() {
        return None;
    }
    let old = d
        .config
        .get("StopTime")
        .map(String::as_str)
        .unwrap_or("10.0");
    if trimmed == old {
        return None;
    }
    Some(EditPlan {
        model: d.name.clone(),
        forward: vec![format!(
            "set_param({}, 'StopTime', {});",
            matlab_char(&d.name),
            matlab_char(trimmed)
        )],
        undo: vec![format!(
            "set_param({}, 'StopTime', {});",
            matlab_char(&d.name),
            matlab_char(old)
        )],
        label: "Set StopTime".into(),
        is_save: false,
        select_added: None,
    })
}

/// Formats simulation time compactly for the toolbar readout.
pub fn format_sim_time(t: f64) -> String {
    if !t.is_finite() {
        return format!("{t}");
    }
    if t == 0.0 {
        return "0".into();
    }
    let abs = t.abs();
    if !(1e-3..1e6).contains(&abs) {
        format!("{t:.4e}")
    } else {
        let s = format!("{t:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bd_view::BdView;
    use eframe::egui::{Pos2, Vec2};
    use matrust::BlocksimExt;
    use matrust::Engine;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const SIZE: Vec2 = Vec2::new(1280., 800.);

    const LONG_MODEL: &str = "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
         add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
         add_line('m','Clock/1','Scope/1');
         set_param('m','Solver','ode1','FixedStep','1e-3','StopTime','2000');";

    fn setup(code: &str) -> (Engine, BdView) {
        let mut e = Engine::default();
        e.execute(code)
            .unwrap_or_else(|err| panic!("{code}: {err}"));
        let mut v = BdView::default();
        v.open = true;
        v.show_model("m");
        if let Some((name, since)) = v.take_wanted() {
            v.receive(e.blocksim_snapshot(name.as_deref(), since));
        }
        (e, v)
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

    fn click_btn(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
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

    fn click_toolbar_button(ctx: &egui::Context, v: &mut BdView, label: &str) {
        let out = frame(ctx, v, vec![]);
        let pos = text_center(&out, label)
            .unwrap_or_else(|| panic!("toolbar button {label:?} not found"));
        frame(ctx, v, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, v, vec![click_btn(pos, true), click_btn(pos, false)]);
        frame(ctx, v, vec![]);
    }

    fn spawn_long_run() -> (Arc<Live>, std::thread::JoinHandle<Result<(), String>>) {
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut e = Engine::default();
            e.execute(LONG_MODEL).unwrap();
            let live = e.blocksim_live("m").unwrap();
            tx.send(live).unwrap();
            e.execute("set_param('m','SimulationCommand','start');")
                .map(|_| ())
        });
        let live = rx.recv().unwrap();
        (live, handle)
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn bd_e_stop_time_field_persists() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             set_param('m','StopTime','10.0');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.run.stop_time_text, "10.0");

        // Focus StopTime field, replace text with "2.5", press Enter.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(STOP_TIME_ID)));
        frame(&ctx, &mut v, vec![]);
        v.run.stop_time_text = "2.5".into();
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
        flush_edits(&mut e, &mut v);

        e.execute("st__ = get_param('m','StopTime');").unwrap();
        let ws = e.workspace();
        let matrust::Array::Character(c) = ws.get("st__").unwrap() else {
            panic!("expected char StopTime");
        };
        assert_eq!(String::from_utf16_lossy(c.units()), "2.5");

        // Re-reading snapshot keeps "2.5" in the toolbar field.
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(STOP_TIME_ID)));
        v.refresh();
        if let Some((name, since)) = v.take_wanted() {
            v.receive(e.blocksim_snapshot(name.as_deref(), since));
        }
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.run.stop_time_text, "2.5");
    }

    #[test]
    fn bd_e_pause_stops_time_advancing_and_continue_resumes() {
        let (_e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        let (live, handle) = spawn_long_run();
        v.attach_live("m", live.clone());

        wait_for("running with t > 0", || {
            live.status() == Status::Running && live.time() > 0.0
        });
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.run.status_text(), "running");

        // Click Pause button: writes live.pause directly (no edit/run job queued).
        click_toolbar_button(&ctx, &mut v, "Pause");
        assert!(v.take_pending_edit().is_none());
        assert_eq!(v.run.status_text(), "paused");
        // Wait for the in-progress major step to reach wait_while_paused.
        let mut held = v.run.sim_time();
        wait_for("paused time settles", || {
            std::thread::sleep(Duration::from_millis(30));
            let now = v.run.sim_time();
            if now == held {
                true
            } else {
                held = now;
                false
            }
        });
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(v.run.sim_time(), held, "time must not advance while paused");

        // Click Continue button: resumes and advances sim time.
        click_toolbar_button(&ctx, &mut v, "Continue");
        assert_eq!(v.run.status_text(), "running");
        wait_for("time advances after continue", || live.time() > held);

        // Stop cleanly so the worker thread finishes.
        click_toolbar_button(&ctx, &mut v, "Stop");
        handle.join().unwrap().unwrap();
        assert_eq!(v.run.status_text(), "stopped");
    }

    #[test]
    fn bd_e_stop_ends_with_status_stopped() {
        let (_e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        let (live, handle) = spawn_long_run();
        v.attach_live("m", live.clone());

        wait_for("running", || {
            live.status() == Status::Running && live.time() > 0.0
        });
        frame(&ctx, &mut v, vec![]);
        click_toolbar_button(&ctx, &mut v, "Stop");
        let res = handle.join().unwrap();
        assert!(res.is_ok(), "stopped run finishes cleanly: {res:?}");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.run.status_text(), "stopped");
        assert!(v.run.sim_time() > 0.0 && v.run.sim_time() < 2000.0);
    }

    #[test]
    fn bd_e_stop_while_paused_ends() {
        let (_e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        let (live, handle) = spawn_long_run();
        v.attach_live("m", live.clone());

        wait_for("running", || {
            live.status() == Status::Running && live.time() > 0.0
        });
        click_toolbar_button(&ctx, &mut v, "Pause");
        assert_eq!(v.run.status_text(), "paused");
        std::thread::sleep(Duration::from_millis(40));

        // Stop while paused clears pause and ends without hanging.
        click_toolbar_button(&ctx, &mut v, "Stop");
        let res = handle.join().unwrap();
        assert!(res.is_ok(), "stop while paused finishes cleanly: {res:?}");
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.run.status_text(), "stopped");
    }

    #[test]
    fn bd_e_run_error_shown_in_status() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[220 80 280 120]);
             add_line('m','C/1','S/1');
             set_param('m','StopTime','-5');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        click_toolbar_button(&ctx, &mut v, "Run");
        let model = v.take_pending_run().expect("run job queued");
        let live = e.blocksim_live(&model).unwrap();
        let err = e
            .execute("set_param('m','SimulationCommand','start');")
            .unwrap_err();
        let rev = e.blocksim_snapshot(None, 0).revision;
        v.receive_run(&model, Some(live), Some(&err), rev);

        assert!(v.error.as_deref().is_some_and(|s| s.contains("StopTime")));
        assert!(
            !v.status().contains("StopTime"),
            "status must not repeat run error: {}",
            v.status()
        );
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
            texts.iter().any(|t| t.contains("StopTime")),
            "error strip must render run error: {texts:?}"
        );
    }

    #[test]
    fn bd_fxr_c_16_startup_stop_not_cleared_by_run_entry() {
        let (mut e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);

        // Click Run, then immediately click Stop before the worker publishes Live.
        click_toolbar_button(&ctx, &mut v, "Run");
        let model = v.take_pending_run().expect("run job queued");
        frame(&ctx, &mut v, vec![]);
        click_toolbar_button(&ctx, &mut v, "Stop");

        // Worker arms Live, publishes it, UI drains it (applying pending_stop),
        // then worker enters set_param(..., 'SimulationCommand', 'start').
        let live = e.blocksim_live(&model).unwrap();
        live.arm_for_start();
        v.attach_live(&model, live.clone());
        assert!(live.stop.load(Ordering::Acquire));

        let res = e.execute("set_param('m','SimulationCommand','start');");
        live.disarm();
        assert!(res.is_ok(), "startup stop finishes cleanly: {res:?}");
        let rev = e.blocksim_snapshot(None, 0).revision;
        v.receive_run(&model, Some(live), None, rev);

        e.execute("n__ = numel(out.tout);").unwrap();
        let ws = e.workspace();
        let matrust::Array::Numeric(n) = ws.get("n__").unwrap() else {
            panic!("expected numeric n__");
        };
        assert_eq!(
            n.data(),
            &[1.0],
            "startup Stop must halt at t = 0 instead of running to StopTime"
        );
    }

    #[test]
    fn bd_fxr_c_18_unapplied_live_tune_reconciles_on_stop() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1','Position',[40 80 100 120]);
             add_block('simulink/Math Operations/Gain','m/G','Gain','2','Position',[160 80 220 120]);
             add_block('simulink/Continuous/Integrator','m/I','Position',[280 80 340 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[400 80 460 120]);
             add_line('m','C/1','G/1');
             add_line('m','G/1','I/1');
             add_line('m','I/1','S/1');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','10');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);

        let g_idx = v.diagram.as_ref().unwrap().block_index("G").unwrap();
        let d_snap = v.diagram.clone().unwrap();
        v.params.open(&d_snap, g_idx);

        // Start a paused run, change Gain to "5", click Apply, then Stop without continuing.
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let live = e.blocksim_live("m").unwrap();
            live.pause.store(true, Ordering::Release);
            tx.send(live.clone()).unwrap();
            let res = e
                .execute("set_param('m','SimulationCommand','start');")
                .map(|_| ());
            let rev = e.blocksim_snapshot(None, 0).revision;
            (res, e, live, rev)
        });
        let live = rx.recv().unwrap();
        v.attach_live("m", live.clone());
        wait_for("paused at t = 0", || live.is_paused_at_step());
        frame(&ctx, &mut v, vec![]);

        // Edit Gain field in the open dialog and click Apply.
        assert!(v.params.set_field_value("Gain", "5"));
        let out = frame(&ctx, &mut v, vec![]);
        let apply_pos = text_center(&out, "Apply").expect("Apply button in Block Parameters");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(apply_pos)]);
        frame(
            &ctx,
            &mut v,
            vec![click_btn(apply_pos, true), click_btn(apply_pos, false)],
        );
        frame(&ctx, &mut v, vec![]);

        // Baseline (`original`) must NOT be prematurely overwritten before the worker applies it.
        let gain_field = v.params.fields().iter().find(|f| f.name == "Gain").unwrap();
        assert_eq!(gain_field.original, "2");

        // Stop before continuing: the queued tune never runs.
        v.request_stop();
        assert!(live.stop.load(Ordering::Acquire), "Stop must set live.stop");
        let (res, mut e, live, rev) = worker.join().unwrap();
        res.unwrap();
        v.receive_run("m", Some(live), None, rev);
        frame(&ctx, &mut v, vec![]);

        // Dialog must reconcile back to "2", matching the Registry.
        let gain_field = v.params.fields().iter().find(|f| f.name == "Gain").unwrap();
        assert_eq!(gain_field.original, "2");
        assert_eq!(gain_field.value, "2");
        e.execute("g__ = get_param('m/G','Gain');").unwrap();
        let ws = e.workspace();
        let matrust::Array::Character(c) = ws.get("g__").unwrap() else {
            panic!("expected char Gain");
        };
        assert_eq!(String::from_utf16_lossy(c.units()), "2");
    }

    #[test]
    fn bd_u1_s9_enter_in_stop_time_does_not_open_block_parameters() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Math Operations/Gain','m/G','Position',[80 80 140 120]);
             set_param('m','StopTime','10');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        // Select block G on the canvas by clicking its center.
        let canvas = v.canvas_rect.expect("canvas_rect");
        let g_pos = v.camera.to_screen(canvas.min, [110.0, 100.0]);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(g_pos)]);
        frame(
            &ctx,
            &mut v,
            vec![click_btn(g_pos, true), click_btn(g_pos, false)],
        );
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.selected_block_names(), vec!["G"]);

        // Focus StopTime field, edit value, and press Enter.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(STOP_TIME_ID)));
        frame(&ctx, &mut v, vec![]);
        v.run.stop_time_text = "25".into();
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
            !v.params.is_open(),
            "Enter in Stop time field must NOT open Block Parameters for selected block"
        );
        flush_edits(&mut e, &mut v);
        assert_eq!(
            v.diagram
                .as_ref()
                .unwrap()
                .config
                .get("StopTime")
                .map(String::as_str),
            Some("25"),
            "StopTime edit must still commit on Enter"
        );
    }

    #[test]
    fn bd_u1_n4_n5_pause_continue_same_width_and_paused_status_highlighted() {
        let (mut e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);

        let live = e.blocksim_live("m").unwrap();
        live.set_status(Status::Running);
        v.attach_live("m", live.clone());
        let out_running = frame(&ctx, &mut v, vec![]);
        let stop_x_running = text_center(&out_running, "Stop")
            .expect("Stop while running")
            .x;

        // Pause -> label switches to "Continue" with identical button width so Stop does not shift.
        live.set_status(Status::Paused);
        let out_paused = frame(&ctx, &mut v, vec![]);
        let stop_x_paused = text_center(&out_paused, "Stop")
            .expect("Stop while paused")
            .x;
        assert!(
            (stop_x_running - stop_x_paused).abs() <= 1.0,
            "Pause/Continue toggle must not shift Stop button: {stop_x_running} -> {stop_x_paused}"
        );

        // N5: "paused" status uses accent highlight color, not plain/muted text.
        let p = tokens::palette(&ctx);
        let paused_shape = out_paused
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "paused" => Some(t),
                _ => None,
            })
            .expect("paused status label rendered");
        let paused_color = paused_shape
            .galley
            .job
            .sections
            .first()
            .map(|sec| sec.format.color)
            .unwrap_or(paused_shape.override_text_color.unwrap_or_default());
        assert_eq!(
            paused_color, p.accent_text,
            "paused status must use accent highlight color (accent_text), got {paused_color:?}"
        );
        assert_ne!(paused_color, p.text);
        assert_ne!(paused_color, p.text_muted);
    }

    #[test]
    fn n16_stop_time_accepts_inf_to_run_until_stop() {
        assert_eq!(validate_stop_time("inf"), Ok(f64::INFINITY));
        assert_eq!(validate_stop_time(" Inf "), Ok(f64::INFINITY));
        assert!(validate_stop_time("-inf").is_err());
        assert!(validate_stop_time("NaN").is_err());
        assert!(validate_stop_time("infinity").is_err());
        assert_eq!(validate_stop_time("2.5"), Ok(2.5));
    }

    #[test]
    fn bd_u2_s2_stop_time_rejects_non_numeric_and_keeps_off_undo_stack() {
        let (mut e, mut v) = setup(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             set_param('m','StopTime','10.0');",
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![]);
        assert!(!v.can_undo());

        // Enter non-numeric "abc" in Stop time and press Enter.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(STOP_TIME_ID)));
        frame(&ctx, &mut v, vec![]);
        v.run.stop_time_text = "abc".into();
        let out = frame(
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
            v.run.stop_time_error.is_some(),
            "non-numeric Stop time must mark an error"
        );
        assert!(
            v.take_pending_edit().is_none(),
            "invalid Stop time must not emit set_param or enter Undo stack"
        );
        assert!(!v.can_undo(), "invalid Stop time must stay off Undo stack");

        // Clicking Run with invalid Stop time must also be rejected cleanly.
        assert!(!v.request_run());
        assert!(v.take_pending_run().is_none());
        assert!(v.take_pending_edit().is_none());

        // Red error label is rendered next to the Stop time box.
        let out_after = frame(&ctx, &mut v, vec![]);
        let texts: Vec<String> = out_after
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("Enter a number or inf")),
            "Stop time error hint must render: {texts:?}"
        );
        let _ = out;

        // Replacing with valid numeric "5" clears error, commits, and enters Undo stack.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(STOP_TIME_ID)));
        frame(&ctx, &mut v, vec![]);
        v.run.stop_time_text = "5".into();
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
        assert!(v.run.stop_time_error.is_none());
        flush_edits(&mut e, &mut v);
        assert!(v.can_undo(), "valid Stop time edit lands on Undo stack");
        assert_eq!(
            v.diagram
                .as_ref()
                .unwrap()
                .config
                .get("StopTime")
                .map(String::as_str),
            Some("5")
        );
    }

    // Review item 12 — Simulink Model Callbacks reference: PauseFcn runs on acknowledged
    // transition to paused, ContinueFcn runs on resume from paused (not on stop-while-paused).
    #[test]
    fn bd_fxrc_12_pause_continue_callbacks_in_live_desktop_run() {
        let (_e, mut v) = setup(LONG_MODEL);
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut e = Engine::default();
            e.execute(LONG_MODEL).unwrap();
            e.execute(
                "cb_log = {}; \
                 set_param('m', \
                    'StartFcn', 'cb_log{end+1} = ''start'';', \
                    'PauseFcn', 'cb_log{end+1} = ''pause'';', \
                    'ContinueFcn', 'cb_log{end+1} = ''continue'';', \
                    'StopFcn', 'cb_log{end+1} = ''stop'';');",
            )
            .unwrap();
            let live = e.blocksim_live("m").unwrap();
            tx.send(live).unwrap();
            let res = e
                .execute("set_param('m','SimulationCommand','start');")
                .map(|_| ());
            (res, e)
        });
        let live = rx.recv().unwrap();
        v.attach_live("m", live.clone());

        wait_for("running with t > 0", || {
            live.status() == Status::Running && live.time() > 0.0
        });
        frame(&ctx, &mut v, vec![]);

        // Pause -> Continue -> Stop through the real desktop toolbar.
        click_toolbar_button(&ctx, &mut v, "Pause");
        wait_for("solver entered pause wait", || live.is_paused_at_step());
        let paused_t = live.time();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            live.time(),
            paused_t,
            "sim time must stay frozen while paused"
        );

        click_toolbar_button(&ctx, &mut v, "Continue");
        wait_for("sim time advances after continue", || {
            !live.is_paused_at_step() && live.time() > paused_t
        });

        // Second pause followed directly by Stop: PauseFcn runs, ContinueFcn must NOT.
        click_toolbar_button(&ctx, &mut v, "Pause");
        wait_for("solver entered second pause wait", || {
            live.is_paused_at_step()
        });
        click_toolbar_button(&ctx, &mut v, "Stop");

        let (res, mut e) = worker.join().unwrap();
        assert!(
            res.is_ok(),
            "live run with pause/continue callbacks failed: {res:?}"
        );
        e.execute(
            "ok__ = double(isequal(cb_log, {'start', 'pause', 'continue', 'pause', 'stop'}));",
        )
        .unwrap();
        let matrust::Array::Numeric(ok) = e.workspace().get("ok__").unwrap().clone() else {
            panic!("expected numeric ok__");
        };
        assert_eq!(
            ok.data(),
            &[1.0],
            "expected cb_log = {{'start','pause','continue','pause','stop'}}, got {:?}",
            e.execute("cb_log")
        );
    }
}
