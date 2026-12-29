//! Block Diagram tool (stage 3 b1/b2) wiring in the desktop: snapshot and
//! edit jobs on the worker, the revision check after every finished job, the
//! Tools menu entry, save shortcuts and open_system opening the tab.
use super::*;
use matrust::BlocksimExt;

/// Pending unsaved-model confirmation, save/conflict flow, and session restore state.
#[derive(Clone, Debug, Default)]
pub(super) struct BdCloseState {
    /// Confirmation modal open for closing a single dirty model (tab or Close button).
    pub pending: Option<PendingBdClose>,
    /// Active save-before-close/quit sequence running save jobs.
    pub saving: Option<BdSaveFlow>,
    /// External disk modification modal open when Save hits a changed file.
    pub conflict: Option<bd_view::BdSaveConflict>,
    /// Tab interaction generation captured when a `BlockDiagramOpen` started (item 25).
    pub open_generation: Option<(u64, bool)>,
    /// Legacy pre-stage-3 session model awaiting conversion into the Registry (item 1).
    pub legacy_restore: Option<PendingLegacyModel>,
    /// Whether `Job::BlockDiagramRestoreLegacy` is currently running on the worker.
    pub legacy_in_flight: bool,
    /// Saved stage-3 model path awaiting reload into the fresh Registry on restart (item 24).
    pub path_restore: Option<PendingBdRestorePath>,
    /// Adopted model handles from cancelled opens awaiting silent rollback (without `CloseFcn`).
    pub pending_discards: Vec<u64>,
    /// Main-window status text to apply right after `Workspace::receive` finishes a BD run
    /// (e.g. `"Stopped"` when the user pressed Stop, instead of `"Completed in ... ms"`).
    pub pending_status: Option<String>,
    /// The error of a finished BD run, for the Command Window below the warnings
    /// of the same run.
    pub pending_error: Option<String>,
}

/// Legacy session model payload preserved until converted into the Registry.
#[derive(Clone, Debug)]
pub(super) struct PendingLegacyModel {
    pub model: matrust::simulation::Model,
    pub path: Option<PathBuf>,
    pub baseline: Option<matrust::simulation::Model>,
    pub dirty: bool,
    pub activate: bool,
}

/// Saved model path restored from a stage-3 session before selecting the model.
#[derive(Clone, Debug)]
pub(super) struct PendingBdRestorePath {
    pub path: PathBuf,
    pub activate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingBdClose {
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BdSaveFlow {
    pub mode: BdSaveMode,
    pub active_model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BdSaveMode {
    Quit,
    CloseModel { model: String },
}

fn find_referenced_model_file(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = PathBuf::from(trimmed);
    if raw.is_absolute() && raw.is_file() {
        return Some(raw);
    }
    let has_ext = raw.extension().is_some();
    for dir in dirs {
        if has_ext {
            let p = dir.join(trimmed);
            if p.is_file() {
                return Some(p);
            }
        } else {
            for ext in ["slx", "mrsim", "mdl"] {
                let p = dir.join(format!("{trimmed}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

impl Workspace {
    /// Whether any open block-diagram model in the engine Registry has `Dirty` on.
    pub(super) fn has_dirty_block_models(&self) -> bool {
        self.toolkits.bd.has_dirty_models()
    }

    /// Names of unsaved block-diagram models to list in the unsaved-work modal.
    pub(super) fn unsaved_model_names(&self, quit: bool) -> Vec<String> {
        if quit {
            if !self.toolkits.bd.dirty_models.is_empty() {
                return self
                    .toolkits
                    .bd
                    .dirty_models
                    .iter()
                    .map(|m| m.name.clone())
                    .collect();
            }
            if self.toolkits.bd.is_dirty()
                && let Some(name) = &self.toolkits.bd.model
            {
                return vec![name.clone()];
            }
            return Vec::new();
        }
        self.bd_close
            .pending
            .as_ref()
            .map(|p| vec![p.model.clone()])
            .unwrap_or_default()
    }

    /// Handles the Block Diagram tool's Close button (`close_system`): asks if
    /// Dirty is on, otherwise rechecks dirty state on the worker behind any
    /// queued edits or active run before closing.
    pub(super) fn bd_request_close_model(&mut self) {
        let Some(model) = self.toolkits.bd.model.clone() else {
            return;
        };
        let dirty = self
            .toolkits
            .bd
            .dirty_models
            .iter()
            .any(|m| m.name == model)
            || self.toolkits.bd.is_dirty();
        if dirty {
            self.bd_close.pending = Some(PendingBdClose { model });
            self.status.clear();
        } else {
            self.toolkits.bd.queue_close_check(model);
            self.bd_advance();
        }
    }

    /// Starts saving dirty block-diagram model(s) before quitting or closing.
    pub(super) fn bd_begin_save_flow(&mut self, mode: BdSaveMode, ctx: &egui::Context) {
        self.bd_close.saving = Some(BdSaveFlow {
            mode,
            active_model: None,
        });
        self.bd_advance_close_save(ctx);
    }

    /// Advances an active save-before-close/quit sequence one model at a time.
    pub(super) fn bd_advance_close_save(&mut self, ctx: &egui::Context) {
        if self.toolkits.bd.take_pending_open_model() {
            #[cfg(test)]
            let has_mock_picker = self.root_open.picker.is_some();
            #[cfg(not(test))]
            let has_mock_picker = false;
            if !has_mock_picker && let Some(reason) = bd_view::native_picker_unavailable() {
                self.toolkits.bd.open_path_prompt_open(reason, &self.folder);
            } else {
                self.queue_root_open(ctx, open_files::PickerKind::Model);
            }
        }
        if self.busy || self.toolkits.bd.asking || self.bd_close.conflict.is_some() {
            return;
        }
        let Some(flow) = self.bd_close.saving.as_ref() else {
            return;
        };
        if flow.active_model.is_some() {
            return;
        }
        let next_dirty = match &flow.mode {
            BdSaveMode::Quit => self.toolkits.bd.dirty_models.first().cloned().or_else(|| {
                self.toolkits
                    .bd
                    .is_dirty()
                    .then(|| worker::DirtyBlockModel {
                        name: self.toolkits.bd.model.clone().unwrap_or_default(),
                        file: self
                            .toolkits
                            .bd
                            .diagram
                            .as_ref()
                            .and_then(|d| d.file.clone()),
                    })
            }),
            BdSaveMode::CloseModel { model, .. } => self
                .toolkits
                .bd
                .dirty_models
                .iter()
                .find(|m| m.name == *model)
                .cloned()
                .or_else(|| {
                    (self.toolkits.bd.model.as_deref() == Some(model.as_str())
                        && self.toolkits.bd.is_dirty())
                    .then(|| worker::DirtyBlockModel {
                        name: model.clone(),
                        file: self
                            .toolkits
                            .bd
                            .diagram
                            .as_ref()
                            .and_then(|d| d.file.clone()),
                    })
                }),
        };
        if let Some(dm) = next_dirty {
            let kind = if dm.file.is_some() {
                bd_view::BdSaveKind::SaveExisting
            } else {
                match bd_view::pick_save_as_outcome(&dm.name, None) {
                    bd_view::PickerOutcome::Picked(path) => bd_view::BdSaveKind::SaveAs(path),
                    bd_view::PickerOutcome::Cancelled => {
                        self.bd_close.saving = None;
                        self.status = format!("Save cancelled; model '{}' remains open", dm.name);
                        return;
                    }
                    bd_view::PickerOutcome::Unavailable(reason) => {
                        self.bd_close.saving = None;
                        self.toolkits
                            .bd
                            .open_path_prompt_save_as(dm.name, reason, None);
                        return;
                    }
                }
            };
            if let Some(flow) = self.bd_close.saving.as_mut() {
                flow.active_model = Some(dm.name.clone());
            }
            self.toolkits.bd.queue_save(dm.name, kind);
            self.bd_advance();
            return;
        }
        let Some(flow) = self.bd_close.saving.take() else {
            return;
        };
        match flow.mode {
            BdSaveMode::Quit => {
                self.pending_quit = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            BdSaveMode::CloseModel { model } => {
                self.bd_close.pending = None;
                self.toolkits.bd.queue_close_check(model);
                self.bd_advance();
            }
        }
    }

    /// Renders the external disk-conflict modal for Block Diagram saves.
    pub(super) fn bd_conflict_ui(&mut self, ctx: &egui::Context) {
        let Some(conflict) = self.bd_close.conflict.as_ref() else {
            return;
        };
        let mut action = 0u8;
        let viewport = ctx.content_rect();
        let shown = egui::Modal::new(egui::Id::new("bd_disk_conflict"))
            .frame(dialog_windows::dialog_frame(ctx))
            .show(ctx, |ui| {
                dialog_windows::window_chrome(
                    ui,
                    &format!("Model '{}' changed on disk", conflict.model),
                    None,
                    |ui| {
                        ui.set_width((viewport.width() - 48.).clamp(240., 520.));
                        ui.label(crate::path_label::display(&conflict.path).to_string());
                        match conflict.observed {
                            bd_view::BdDiskVersion::Unknown => {
                                ui.label(
                                    "The saved disk version is unknown. Choose Reload, Overwrite, or Save As.",
                                );
                            }
                            bd_view::BdDiskVersion::Missing => {
                                ui.label(
                                    "The model file was deleted or moved. Overwrite will recreate it with your current model.",
                                );
                            }
                            bd_view::BdDiskVersion::Present { bytes, .. } => {
                                ui.label(format!(
                                    "Disk version: {bytes} bytes. Reload replaces your current model; overwrite replaces the disk file."
                                ));
                            }
                        }
                        if !self.status.is_empty() {
                            ui.add(egui::Label::new(&self.status).truncate());
                        }
                        ui.separator();
                        ui.add_enabled_ui(!self.busy, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        matches!(
                                            conflict.observed,
                                            bd_view::BdDiskVersion::Present { .. }
                                        ),
                                        egui::Button::new("Reload"),
                                    )
                                    .clicked()
                                {
                                    action = 1;
                                }
                                if ui.button("Overwrite").clicked() {
                                    action = 2;
                                }
                                if ui.button("Save As").clicked() {
                                    action = 3;
                                }
                                if ui.button("Cancel").clicked() {
                                    action = 4;
                                }
                            });
                        });
                    },
                );
            });
        if shown.is_top_modal
            && !shown.any_popup_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            action = 4;
        }
        if action == 0 {
            return;
        }
        let conflict = self.bd_close.conflict.take().unwrap();
        match action {
            1 => {
                self.bd_close.saving = None;
                self.bd_close.pending = None;
                self.pending_quit = false;
                self.toolkits.bd.queue_reload(conflict.model, conflict.path);
                self.bd_advance();
            }
            2 => {
                if let Some(flow) = self.bd_close.saving.as_mut() {
                    flow.active_model = Some(conflict.model.clone());
                }
                self.toolkits.bd.queue_save(
                    conflict.model,
                    bd_view::BdSaveKind::OverwriteConfirmed(conflict.observed),
                );
                self.bd_advance();
            }
            3 => match bd_view::pick_save_as_outcome(&conflict.model, Some(&conflict.path)) {
                bd_view::PickerOutcome::Picked(path) => {
                    if let Some(flow) = self.bd_close.saving.as_mut() {
                        flow.active_model = Some(conflict.model.clone());
                    }
                    self.toolkits
                        .bd
                        .queue_save(conflict.model, bd_view::BdSaveKind::SaveAs(path));
                    self.bd_advance();
                }
                bd_view::PickerOutcome::Cancelled => {
                    self.bd_close.saving = None;
                    self.bd_close.pending = None;
                    self.pending_quit = false;
                    self.status = format!(
                        "Save cancelled; model '{}' keeps unsaved changes",
                        conflict.model
                    );
                }
                bd_view::PickerOutcome::Unavailable(reason) => {
                    self.bd_close.saving = None;
                    self.bd_close.pending = None;
                    self.pending_quit = false;
                    self.toolkits.bd.open_path_prompt_save_as(
                        conflict.model,
                        reason,
                        Some(&conflict.path),
                    );
                }
            },
            _ => {
                self.bd_close.saving = None;
                self.bd_close.pending = None;
                self.pending_quit = false;
                self.status = format!(
                    "Save cancelled; model '{}' keeps unsaved changes",
                    conflict.model
                );
            }
        }
    }

    /// Whether single-model Block Diagram close and conflict modals should render
    /// inside the separate Apps window rather than the main window behind it.
    pub(super) fn bd_modal_in_apps_window(&self) -> bool {
        self.separate_windows()
            && self.toolkits.selected_tool() == Some(toolkits::Tool::BlockDiagram)
            && !self.allow_close
    }

    /// Renders the single-model unsaved-changes modal over `host` (the Block
    /// Diagram window in Separate mode) so it is never hidden behind the tool.
    pub(super) fn bd_pending_close_modal_ui(&mut self, host: &egui::Ui) {
        if self.pending_quit
            || self.pending_close.is_some()
            || self.script_io.pending()
            || self.bd_close.saving.is_some()
            || self.bd_close.conflict.is_some()
            || self.allow_close
            || self.script_conflict.is_some()
            || self.figure_conflict.is_some()
        {
            return;
        }
        let Some(pending) = self.bd_close.pending.clone() else {
            return;
        };
        let ctx = host.ctx().clone();
        let viewport = ctx.content_rect();
        let mut save = false;
        let mut discard = false;
        let mut cancel = false;
        let shown = egui::Modal::new(egui::Id::new("bd_unsaved_close"))
            .frame(dialog_windows::dialog_frame(&ctx))
            .show(host, |ui| {
                dialog_windows::window_chrome(ui, "Unsaved work", None, |ui| {
                    ui.set_width((viewport.width() - 48.).clamp(240., 420.));
                    ui.label("Save changes before closing?");
                    let line = format!("Model: {}", pending.model.replace(['\n', '\r'], " "));
                    ui.add(egui::Label::new(line).truncate())
                        .on_hover_text(&pending.model);
                    let p = tokens::palette(ui.ctx());
                    ui.horizontal(|ui| {
                        let save_btn = egui::Button::new(RichText::new("Save").color(p.on_accent))
                            .fill(p.accent_fill)
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(tokens::CONTROL_RADIUS)
                            .min_size(egui::vec2(64., tokens::CONTROL));
                        save = ui.add(save_btn).clicked();
                        discard = ui
                            .add(
                                egui::Button::new("Discard changes")
                                    .min_size(egui::vec2(0., tokens::CONTROL)),
                            )
                            .clicked();
                        cancel = ui
                            .add(
                                egui::Button::new("Cancel")
                                    .min_size(egui::vec2(64., tokens::CONTROL)),
                            )
                            .clicked();
                    });
                    if !self.status.is_empty() {
                        ui.add(egui::Label::new(&self.status).truncate());
                    }
                });
            });
        if shown.is_top_modal
            && !shown.any_popup_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            cancel = true;
        }
        if save {
            self.bd_begin_save_flow(
                BdSaveMode::CloseModel {
                    model: pending.model,
                },
                &ctx,
            );
        } else if discard {
            self.bd_discard_pending_close();
        } else if cancel {
            self.bd_close.pending = None;
            self.bd_close.saving = None;
        }
    }

    /// Discards the pending single-model close (`close_system(m, 0)`).
    pub(super) fn bd_discard_pending_close(&mut self) {
        let Some(pending) = self.bd_close.pending.take() else {
            return;
        };
        self.toolkits
            .bd
            .queue_edit(bd_edit::plan_close_system(&pending.model));
        self.bd_advance();
    }

    /// A finished job: note the Registry revision; a Block Diagram snapshot,
    /// edit, save, reload, close-check, or open/new job's reply is taken here
    /// (true: the reply belonged to the Block Diagram tool).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bd_receive(
        &mut self,
        revision: u64,
        snapshot: Option<matrust::blocksim::registry::Snapshot>,
        edit: Option<std::result::Result<matrust::blocksim::registry::Snapshot, String>>,
        save: Option<std::result::Result<bd_view::BdSaveOutcome, String>>,
        reload: Option<std::result::Result<bd_convert::BdOpenOutcome, String>>,
        close: Option<std::result::Result<bd_view::BdCloseOutcome, String>>,
        run: Option<bd_run::RunFinished>,
        open: Option<std::result::Result<bd_convert::BdOpenOutcome, String>>,
        run_error: Option<&str>,
    ) -> bool {
        if let Some(save_result) = save {
            match save_result {
                Ok(bd_view::BdSaveOutcome::Saved { model, snapshot }) => {
                    self.bd_close.conflict = None;
                    if let Some(flow) = self.bd_close.saving.as_mut()
                        && flow.active_model.is_some()
                    {
                        flow.active_model = None;
                        if let BdSaveMode::CloseModel { model: target, .. } = &mut flow.mode
                            && let Some(d) = &snapshot.diagram
                        {
                            *target = d.name.clone();
                        }
                    }
                    self.toolkits
                        .bd
                        .receive_save_snapshot(&model, *snapshot, revision);
                    self.recovery_dirty = true;
                }
                Ok(bd_view::BdSaveOutcome::Conflict(conflict)) => {
                    self.toolkits.bd.asking = false;
                    self.toolkits.bd.error = None;
                    self.toolkits.bd.note_revision(revision);
                    if let Some(flow) = self.bd_close.saving.as_mut() {
                        flow.active_model = None;
                    }
                    self.bd_close.conflict = Some(conflict);
                    self.status.clear();
                }
                Ok(bd_view::BdSaveOutcome::NeedsSaveAs(model)) => {
                    self.toolkits.bd.asking = false;
                    self.toolkits.bd.note_revision(revision);
                    match bd_view::pick_save_as_outcome(&model, None) {
                        bd_view::PickerOutcome::Picked(path) => {
                            if let Some(flow) = self.bd_close.saving.as_mut() {
                                flow.active_model = Some(model.clone());
                            }
                            self.toolkits
                                .bd
                                .queue_save(model, bd_view::BdSaveKind::SaveAs(path));
                        }
                        bd_view::PickerOutcome::Cancelled => {
                            self.bd_close.saving = None;
                            self.status =
                                format!("Save cancelled; model '{model}' keeps unsaved changes");
                        }
                        bd_view::PickerOutcome::Unavailable(reason) => {
                            self.bd_close.saving = None;
                            self.toolkits
                                .bd
                                .open_path_prompt_save_as(model, reason, None);
                        }
                    }
                }
                Err(err) => {
                    self.status = err.clone();
                    self.bd_close.saving = None;
                    self.toolkits.bd.receive_save_error(err, revision);
                }
            }
            return true;
        }
        if let Some(reload_result) = reload {
            match reload_result {
                Ok(outcome) => {
                    self.bd_close.conflict = None;
                    self.bd_close.saving = None;
                    self.bd_close.pending = None;
                    self.pending_quit = false;
                    let warnings = outcome.warnings.clone();
                    self.toolkits.bd.receive_reload(
                        outcome.snapshot,
                        &outcome.model,
                        outcome.warnings,
                    );
                    self.status = outcome.status;
                    for w in warnings {
                        self.console.push(format!("Warning: {w}"));
                    }
                    self.recovery_dirty = true;
                }
                Err(err) => {
                    self.toolkits.bd.asking = false;
                    self.toolkits.bd.error = Some(err.clone());
                    self.status = err;
                    self.toolkits.bd.note_revision(revision);
                }
            }
            return true;
        }
        if let Some(close_result) = close {
            match close_result {
                Ok(bd_view::BdCloseOutcome::Closed(snap)) => {
                    self.toolkits.bd.receive(snap);
                    self.recovery_dirty = true;
                }
                Ok(bd_view::BdCloseOutcome::Dirty { model, snapshot }) => {
                    self.toolkits.bd.receive(snapshot);
                    self.bd_close.pending = Some(PendingBdClose { model });
                    self.status.clear();
                }
                Err(err) => {
                    self.toolkits.bd.asking = false;
                    self.toolkits.bd.error = Some(err.clone());
                    self.status = err;
                    self.toolkits.bd.note_revision(revision);
                }
            }
            return true;
        }
        if let Some(open_result) = open {
            self.worker.opening = false;
            let open_gen = self.bd_close.open_generation.take();
            let was_legacy = std::mem::take(&mut self.bd_close.legacy_in_flight);
            if self.worker.cancel.load(Ordering::Relaxed) {
                if let Ok(outcome) = open_result
                    && let Some(handle) = outcome.adopted_handle
                {
                    self.bd_close.pending_discards.push(handle.to_bits());
                }
                self.status = "Model opening cancelled".into();
                self.toolkits.bd.note_revision(revision);
                return true;
            }
            match open_result {
                Ok(outcome) => {
                    if was_legacy {
                        self.bd_close.legacy_restore = None;
                    }
                    let warnings_for_console = outcome.warnings.clone();
                    self.toolkits.bd.receive_open(
                        outcome.snapshot,
                        &outcome.model,
                        outcome.warnings,
                    );
                    let should_activate = match open_gen {
                        Some((generation, activate)) => {
                            activate
                                && outcome.activate
                                && generation == self.document_save.interaction_generation()
                        }
                        None => outcome.activate,
                    };
                    if should_activate {
                        self.bd_open_tab();
                    } else {
                        let prev = self.toolkits.selected_tool();
                        self.toolkits.open_tool(toolkits::Tool::BlockDiagram);
                        match prev {
                            Some(t) => self.toolkits.select_tool(t),
                            None => self.toolkits.deselect_tool(),
                        }
                        // Loaded in the background: the windows stay as they are.
                        self.toolkits.raise_window = false;
                    }
                    self.status = outcome.status;
                    for w in warnings_for_console {
                        self.console.push(format!("Warning: {w}"));
                    }
                    self.recovery_dirty = true;
                }
                Err(error) => {
                    if was_legacy {
                        self.recovery_blocked = true;
                    }
                    self.status = error.lines().next().unwrap_or_default().into();
                    self.console.push(format!("Error: {error}"));
                    // Whoever chose the file in the window reads it there.
                    if self.toolkits.bd.open {
                        self.toolkits.bd.error = Some(error);
                    }
                    self.toolkits.bd.note_revision(revision);
                }
            }
            return true;
        }
        if let Some(finished) = run {
            let was_stopped = finished.stopped;
            let err_text = finished
                .error
                .clone()
                .or_else(|| run_error.map(str::to_string));
            self.toolkits
                .bd
                .receive_run_finished(finished, err_text.as_deref(), revision);
            if let Some(err) = &err_text {
                if run_error.is_none() {
                    let err = bd_view::clean_tool_error(err);
                    self.bd_close.pending_error = Some(if err.starts_with("Error") {
                        err
                    } else {
                        format!("Error: {err}")
                    });
                }
                self.bd_close.pending_status = Some("Run failed".into());
            } else if was_stopped {
                self.bd_close.pending_status = Some("Stopped".into());
            }
            // Fall through so Workspace::receive updates workspace variables
            // (`out`) and any non-error output.
            return false;
        }
        if let Some(edit) = edit {
            if let Some(flow) = self.bd_close.saving.as_mut()
                && flow.active_model.is_some()
            {
                match &edit {
                    Ok(snap) => {
                        flow.active_model = None;
                        if let BdSaveMode::CloseModel { model, .. } = &mut flow.mode
                            && let Some(d) = &snap.diagram
                        {
                            *model = d.name.clone();
                        }
                    }
                    Err(err) => {
                        self.status = err.clone();
                        self.bd_close.saving = None;
                    }
                }
            }
            self.toolkits.bd.receive_edit(edit, revision);
            return true;
        }
        let Some(snapshot) = snapshot else {
            self.toolkits.bd.note_revision(revision);
            return false;
        };
        if self.toolkits.bd.receive(snapshot) {
            self.bd_open_tab();
        }
        true
    }

    /// Whether the worker is currently running a Block Diagram simulation.
    pub(super) fn bd_run_active(&self) -> bool {
        self.busy && self.toolkits.bd.has_active_run()
    }

    /// Whether an active Block Diagram simulation is currently paused.
    pub(super) fn bd_run_paused(&self) -> bool {
        self.bd_run_active() && self.toolkits.bd.active_run_status() == Some("paused")
    }

    /// Whether the main window UI should appear busy/disabled (a Block Diagram
    /// simulation runs in its own tool window and must not grey out the main window).
    pub(super) fn main_busy(&self) -> bool {
        self.busy && !self.bd_run_active()
    }

    /// Sends the next pending Block Diagram edit, run or wanted snapshot job
    /// when the worker is idle, and polls the live slot even while busy.
    pub(super) fn bd_advance(&mut self) {
        if let Some(st) = self.bd_close.pending_status.take() {
            self.status = st;
        }
        if let Some(error) = self.bd_close.pending_error.take() {
            self.console.push(error);
            self.console_rows.retain_output(&mut self.console);
        }
        if self.toolkits.bd.workspace_folder.as_deref() != Some(self.folder.as_path()) {
            self.toolkits.bd.workspace_folder = Some(self.folder.clone());
        }
        if self.toolkits.bd.open {
            self.toolkits.bd.base_vars = self.variables.clone();
        }
        if let Some((model, live)) = self.worker.take_bd_live() {
            self.toolkits.bd.attach_live(&model, live);
        }
        if self.bd_run_paused() {
            if self.status == chrome::RUNNING {
                self.status = "Paused".into();
            }
        } else if self.bd_run_active() && self.status == "Paused" {
            self.status = chrome::RUNNING.into();
        }
        if self.layout.bd_library_width != self.toolkits.bd.library.width {
            self.layout.bd_library_width = self.toolkits.bd.library.width;
            self.recovery_dirty = true;
        }
        if self.toolkits.bd.take_close_requested() {
            self.bd_request_close_model();
        }
        if self.busy {
            return;
        }
        if let Some(handle_bits) = self.bd_close.pending_discards.pop() {
            let status = self.status.clone();
            let keep = self.toolkits.bd.model.clone();
            self.submit(Job::BlockDiagramDiscardOpen(handle_bits, keep));
            self.status = status;
            if !self.busy {
                self.bd_close.pending_discards.push(handle_bits);
            }
            return;
        }
        if self.toolkits.bd.take_pending_new_model() {
            self.bd_new_model();
            return;
        }
        if let Some(example_idx) = self.toolkits.bd.take_pending_example() {
            self.bd_open_example(example_idx);
            return;
        }
        if let Some(path) = self.toolkits.bd.take_pending_open_path() {
            self.bd_open_file(path, true);
            return;
        }
        if let Some(ref_name) = self.toolkits.bd.take_pending_open_ref_model() {
            let mut dirs = Vec::new();
            if let Some(dir) = self
                .toolkits
                .bd
                .diagram
                .as_ref()
                .and_then(|d| d.file.as_ref())
                .and_then(|p| p.parent())
            {
                dirs.push(dir.to_path_buf());
            }
            if !dirs.contains(&self.folder) {
                dirs.push(self.folder.clone());
            }
            let found = find_referenced_model_file(&ref_name, &dirs);
            if let Some(path) = found {
                self.bd_open_file(path, true);
            } else {
                let msg = format!(
                    "Referenced model '{ref_name}' is not loaded and was not found in the current folder."
                );
                self.status = msg.clone();
                self.toolkits.bd.error = Some(msg);
            }
            return;
        }
        if !self.bd_close.legacy_in_flight
            && !self.recovery_blocked
            && let Some(legacy) = self.bd_close.legacy_restore.clone()
        {
            self.bd_close.legacy_in_flight = true;
            self.submit(Job::BlockDiagramRestoreLegacy(Box::new(legacy)));
            if !self.busy {
                self.bd_close.legacy_in_flight = false;
            }
            return;
        }
        if let Some(restore) = self.bd_close.path_restore.take() {
            self.bd_open_file(restore.path, restore.activate);
            return;
        }
        if let Some((model, stmts)) = self.toolkits.bd.take_pending_edit() {
            let status = self.status.clone();
            self.submit(Job::BlockDiagramEdit(model, stmts));
            self.status = status;
            if !self.busy {
                self.toolkits.bd.abort_in_flight();
            }
            return;
        }
        if let Some((model, path)) = self.toolkits.bd.take_pending_reload() {
            let status = self.status.clone();
            self.submit(Job::BlockDiagramReload(model, path));
            self.status = status;
            if !self.busy {
                self.toolkits.bd.asking = false;
            }
            return;
        }
        if let Some((model, kind)) = self.toolkits.bd.take_pending_save() {
            let status = self.status.clone();
            self.submit(Job::BlockDiagramSave(model, kind));
            self.status = status;
            if !self.busy {
                self.toolkits.bd.asking = false;
            }
            return;
        }
        if let Some(model) = self.toolkits.bd.take_pending_close_check() {
            let status = self.status.clone();
            self.submit(Job::BlockDiagramCloseIfClean(model));
            self.status = status;
            if !self.busy {
                self.toolkits.bd.asking = false;
            }
            return;
        }
        if let Some(model) = self.toolkits.bd.take_pending_run() {
            self.submit(Job::BlockDiagramRun(model));
            if !self.busy {
                self.toolkits.bd.abort_run_in_flight();
            }
            return;
        }
        if let Some((name, since)) = self.toolkits.bd.take_wanted() {
            // A short read: the status bar keeps the last command's text.
            let status = self.status.clone();
            self.submit(Job::BlockDiagramSnapshot(name, since));
            self.status = status;
            if !self.busy {
                self.toolkits.bd.asking = false;
            }
        }
    }

    /// Handles Ctrl+S / Ctrl+Shift+S when the Block Diagram tab is active.
    pub(super) fn bd_handle_save_shortcut(&mut self, save_as: bool) -> bool {
        if self.toolkits.selected_tool() != Some(toolkits::Tool::BlockDiagram)
            || self.toolkits.bd.renaming()
        {
            return false;
        }
        if self.toolkits.bd.model.is_none() {
            return true;
        }
        if save_as {
            self.toolkits.bd.request_save_as(None);
        } else {
            self.toolkits.bd.request_save();
        }
        true
    }

    /// Handles Ctrl+W when the Block Diagram tab is active.
    pub(super) fn bd_handle_close_shortcut(&mut self) -> bool {
        if self.toolkits.selected_tool() != Some(toolkits::Tool::BlockDiagram)
            || self.toolkits.bd.renaming()
        {
            return false;
        }
        if self.toolkits.bd.model.is_some() {
            self.bd_request_close_model();
        } else {
            self.toolkits.close_tool(toolkits::Tool::BlockDiagram);
        }
        true
    }

    /// Handles Ctrl+T (run) and Ctrl+Shift+T (stop) when the Block Diagram tab
    /// is active.
    pub(super) fn bd_handle_run_shortcut(&mut self, ctx: &egui::Context) -> bool {
        if self.toolkits.selected_tool() != Some(toolkits::Tool::BlockDiagram)
            || self.toolkits.bd.renaming()
            || self.toolkits.bd.model.is_none()
        {
            return false;
        }
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::T,
            ) || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::T)
        }) {
            self.toolkits.bd.request_stop();
            return true;
        }
        if ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::T)
                || i.consume_key(egui::Modifiers::CTRL, egui::Key::T)
        }) {
            self.toolkits.bd.request_run();
            return true;
        }
        false
    }

    /// Handles Ctrl+F when the Block Diagram tab is active: opens the library
    /// side panel if hidden and focuses its search box.
    pub(super) fn bd_handle_find_shortcut(&mut self, ctx: &egui::Context) -> bool {
        if self.toolkits.selected_tool() != Some(toolkits::Tool::BlockDiagram)
            || self.toolkits.bd.renaming()
            || self.toolkits.bd.model.is_none()
        {
            return false;
        }
        if ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)
                || i.consume_key(egui::Modifiers::CTRL, egui::Key::F)
        }) {
            self.toolkits.bd.focus_library_search();
            return true;
        }
        false
    }

    /// Opens (or focuses) the Block Diagram tab.
    pub(super) fn bd_open_tab(&mut self) {
        self.toolkits.open_tool(toolkits::Tool::BlockDiagram);
        self.document_save.command_selected();
    }

    pub(super) fn can_new_model(&self) -> bool {
        !self.busy && !self.file_action_pending() && !self.allow_close
    }

    /// Menu > File > New model: creates a fresh untitled blocksim model in the
    /// Block Diagram tool.
    pub(super) fn bd_new_model(&mut self) {
        if !self.can_new_model() {
            return;
        }
        self.submit(Job::BlockDiagramNew);
        if self.busy {
            self.status = "Creating new block diagram…".into();
        }
    }

    /// Builds and opens one of the 6 built-in Block Diagram demo models.
    pub(super) fn bd_open_example(&mut self, index: usize) {
        if !self.can_new_model() {
            return;
        }
        self.submit(Job::BlockDiagramExample(index));
        if self.busy {
            self.status = "Opening block diagram example…".into();
        }
    }

    /// Opens a `.mrsim` (new or legacy format), `.slx`, or `.mdl` file in the Block
    /// Diagram tool via the worker thread.
    pub(super) fn bd_open_file(&mut self, path: PathBuf, activate: bool) {
        self.submit(Job::BlockDiagramOpen(path, activate));
        self.worker.opening = self.busy;
        if self.busy {
            self.bd_close.open_generation =
                Some((self.document_save.interaction_generation(), activate));
            self.status = "Opening block diagram…".into();
        }
    }

    /// Adds a filter designed in Filter Designer to the active Block Diagram
    /// model (creating an untitled model if none is loaded) and opens the tab.
    pub(super) fn bd_add_filter_block(
        &mut self,
        block: matrust::simulation::Block,
        summary: String,
    ) {
        let target = self.toolkits.bd.model.clone();
        self.submit(Job::BlockDiagramAddFilter(target, block, summary));
        if self.busy {
            self.status = "Adding filter to block diagram…".into();
        }
    }

    /// Tools > Block Diagram: the loaded models (refreshed when the menu
    /// opens), or the empty tool.
    pub(super) fn bd_tools_menu(&mut self, ui: &mut egui::Ui) {
        let menu = ui.menu_button("Block Diagram", |ui| {
            let models = self.toolkits.bd.models.clone();
            if models.is_empty() {
                ui.label(
                    RichText::new("No models loaded").color(tokens::palette(ui.ctx()).text_muted),
                );
            }
            let mut chosen = None;
            for m in &models {
                if ui.button(m).clicked() {
                    chosen = Some(Some(m.clone()));
                }
            }
            ui.separator();
            if ui.button("Open Block Diagram").clicked() {
                chosen = Some(None);
            }
            // N14: the examples are listed here rather than in a third
            // cascade that opened on top of the Tools list.
            let mut chosen_example = None;
            ui.separator();
            ui.label(RichText::new("Examples").color(tokens::palette(ui.ctx()).text_muted));
            for (idx, ex) in bd_view::DEMO_EXAMPLES.iter().enumerate() {
                if ui.button(ex.title).on_hover_text(ex.description).clicked() {
                    chosen_example = Some(idx);
                }
            }
            if let Some(idx) = chosen_example {
                self.bd_open_example(idx);
                ui.close();
            } else if let Some(choice) = chosen {
                if let Some(m) = choice {
                    self.toolkits.bd.show_model(&m);
                } else {
                    self.toolkits.bd.refresh();
                }
                self.bd_open_tab();
                ui.close();
            }
        });
        if menu.response.clicked() {
            self.toolkits.bd.refresh();
        }
    }
}

/// Worker-side save with external-change verification and version recording.
pub(super) fn perform_bd_save(
    engine: &mut matrust::Engine,
    model: &str,
    kind: bd_view::BdSaveKind,
    bd_versions: &mut std::collections::BTreeMap<u64, (PathBuf, bd_view::BdDiskVersion)>,
) -> matrust::Result<bd_view::BdSaveOutcome> {
    let (handle_bits, existing_file) = {
        let reg = engine.blocksim_registry_mut();
        let m = reg
            .model_index(model)
            .ok_or_else(|| format!("save_system: the model '{model}' is not loaded."))?;
        let d = &reg.diagrams[m];
        (d.handle.to_bits(), d.file.clone())
    };
    let save_stmt = match kind {
        bd_view::BdSaveKind::SaveExisting => {
            let Some(path) = existing_file else {
                return Ok(bd_view::BdSaveOutcome::NeedsSaveAs(model.to_string()));
            };
            let observed = bd_view::inspect_bd_file(&path)?;
            let unchanged = bd_versions
                .get(&handle_bits)
                .is_some_and(|(p, ver)| matrust::document::same_path(p, &path) && *ver == observed);
            if !unchanged {
                return Ok(bd_view::BdSaveOutcome::Conflict(bd_view::BdSaveConflict {
                    model: model.to_string(),
                    path,
                    observed,
                }));
            }
            bd_edit::plan_save(model)
                .forward
                .into_iter()
                .next()
                .unwrap()
        }
        bd_view::BdSaveKind::OverwriteConfirmed(expected) => {
            let Some(path) = existing_file else {
                return Ok(bd_view::BdSaveOutcome::NeedsSaveAs(model.to_string()));
            };
            let observed = bd_view::inspect_bd_file(&path)?;
            if observed != expected {
                return Ok(bd_view::BdSaveOutcome::Conflict(bd_view::BdSaveConflict {
                    model: model.to_string(),
                    path,
                    observed,
                }));
            }
            bd_edit::plan_save(model)
                .forward
                .into_iter()
                .next()
                .unwrap()
        }
        bd_view::BdSaveKind::SaveAs(target) => {
            let target_str = target.to_string_lossy().replace('\\', "/");
            bd_edit::plan_save_as(model, &target_str)
                .forward
                .into_iter()
                .next()
                .unwrap()
        }
    };
    engine.execute(&save_stmt)?;
    let (new_name, saved_file) = {
        let reg = engine.blocksim_registry_mut();
        let d = reg
            .diagrams
            .iter()
            .find(|d| d.handle.to_bits() == handle_bits)
            .ok_or_else(|| format!("save_system: the model '{model}' is no longer loaded."))?;
        (d.name.clone(), d.file.clone())
    };
    if let Some(path) = saved_file
        && let Ok(ver) = bd_view::inspect_bd_file(&path)
    {
        bd_versions.insert(handle_bits, (path, ver));
    }
    let snapshot = engine.blocksim_snapshot(Some(&new_name), 0);
    Ok(bd_view::BdSaveOutcome::Saved {
        model: model.to_string(),
        snapshot: Box::new(snapshot),
    })
}

/// Worker-side atomic reload of a model from disk after a conflict decision.
pub(super) fn perform_bd_reload(
    engine: &mut matrust::Engine,
    model: &str,
    path: &std::path::Path,
    bd_versions: &mut std::collections::BTreeMap<u64, (PathBuf, bd_view::BdDiskVersion)>,
) -> matrust::Result<bd_convert::BdOpenOutcome> {
    let is_slx = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(matrust::blocksim::file::SLX_EXTENSION));

    let cancel = engine.cancellation();
    let (version, loaded) = if is_slx {
        let bytes = matrust::blocksim::file::read_bounded_bytes(
            path,
            matrust::blocksim::file::MAX_FILE_BYTES,
            &cancel,
        )
        .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
        let version = bd_view::hash_bd_bytes(&bytes);
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(model);
        let parse_name = if matrust::blocksim::registry::valid_model_name(stem) {
            stem
        } else if matrust::blocksim::registry::valid_model_name(model) {
            model
        } else {
            "model"
        };
        let reg = engine.blocksim_registry_mut();
        let mut handles = reg.handles.clone();
        let d = matrust::blocksim::slx::from_slx_bytes(&bytes, parse_name, &mut handles, &cancel)
            .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
        (version, (d, Vec::new(), handles))
    } else {
        let source = matrust::blocksim::file::read_bounded_string(
            path,
            matrust::blocksim::file::MAX_FILE_BYTES,
            &cancel,
        )
        .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
        let version = bd_view::hash_bd_bytes(source.as_bytes());
        let fmt = bd_convert::detect_mrsim_format(&source)
            .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
        let reg = engine.blocksim_registry_mut();
        let mut handles = reg.handles.clone();
        let (diagram, warnings) = match fmt {
            bd_convert::MrsimFormat::BlocksimV2 => {
                let d = matrust::blocksim::file::from_json(&source, &mut handles)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
                (d, Vec::new())
            }
            bd_convert::MrsimFormat::LegacyModel { .. } => {
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(model);
                let converted = bd_convert::from_old_mrsim_json(&source, stem, &mut handles)
                    .map_err(|e| format!("{}: {e}", crate::path_label::display(path)))?;
                (converted.diagram, converted.warnings)
            }
        };
        (version, (diagram, warnings, handles))
    };

    let (mut diagram, warnings, handles) = loaded;
    let reg = engine.blocksim_registry_mut();
    let existing = reg.model_index(model).or_else(|| {
        reg.diagrams.iter().position(|d| {
            d.file
                .as_deref()
                .is_some_and(|p| matrust::document::same_path(p, path))
        })
    });
    let collides = |candidate: &str| {
        reg.diagrams
            .iter()
            .enumerate()
            .any(|(i, d)| Some(i) != existing && d.name == candidate)
    };
    if collides(&diagram.name) {
        if matrust::blocksim::registry::valid_model_name(model) && !collides(model) {
            diagram.name = model.to_string();
        } else {
            diagram.name = bd_convert::unique_model_name(reg, &diagram.name);
        }
    }
    diagram.file = Some(path.to_path_buf());
    diagram.dirty = false;
    let new_name = diagram.name.clone();
    let new_handle = diagram.handle.to_bits();

    if let Some(idx) = existing {
        let old_handle = reg.diagrams[idx].handle.to_bits();
        bd_versions.remove(&old_handle);
        reg.close(idx);
    }
    reg.handles = handles;
    let m = reg.adopt(diagram)?;
    reg.note_open(m);
    bd_versions.insert(new_handle, (path.to_path_buf(), version));
    let snapshot = reg.snapshot(Some(&new_name), 0);
    Ok(bd_convert::BdOpenOutcome {
        model: new_name.clone(),
        adopted_handle: Some(f64::from_bits(new_handle)),
        snapshot,
        warnings,
        status: format!("Reloaded model '{new_name}' from disk"),
        activate: false,
    })
}

/// Worker-side clean close: closes `model` through the engine close lifecycle
/// (`CloseFcn` + live detach) only if its `Dirty` flag is off on the worker;
/// otherwise returns `Dirty` with the fresh snapshot so the UI asks.
pub(super) fn perform_bd_close_if_clean(
    engine: &mut matrust::Engine,
    model: &str,
    bd_versions: &mut std::collections::BTreeMap<u64, (PathBuf, bd_view::BdDiskVersion)>,
) -> matrust::Result<bd_view::BdCloseOutcome> {
    let (handle, handle_bits) = {
        let reg = engine.blocksim_registry_mut();
        let Some(m) = reg.model_index(model) else {
            return Ok(bd_view::BdCloseOutcome::Closed(reg.snapshot(None, 0)));
        };
        if reg.diagrams[m].dirty {
            let snapshot = reg.snapshot(Some(model), 0);
            return Ok(bd_view::BdCloseOutcome::Dirty {
                model: model.to_string(),
                snapshot,
            });
        }
        let h = reg.diagrams[m].handle;
        (h, h.to_bits())
    };
    engine.blocksim_close_handle(handle)?;
    bd_versions.remove(&handle_bits);
    Ok(bd_view::BdCloseOutcome::Closed(
        engine.blocksim_snapshot(None, 0),
    ))
}

/// Worker-side conversion of a legacy pre-stage-3 session model into the
/// Registry, preserving its dirty state and backing path.
pub(super) fn perform_bd_restore_legacy(
    engine: &mut matrust::Engine,
    legacy: &PendingLegacyModel,
    bd_versions: &mut std::collections::BTreeMap<u64, (PathBuf, bd_view::BdDiskVersion)>,
) -> matrust::Result<bd_convert::BdOpenOutcome> {
    let reg = engine.blocksim_registry_mut();
    let stem = legacy
        .path
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str());
    let model_name = match stem {
        Some(s) => bd_convert::unique_model_name(reg, s),
        None => reg.untitled_name(),
    };
    let converted =
        bd_convert::from_simulation_model(&legacy.model, &model_name, &mut reg.handles)?;
    let mut d = converted.diagram;
    d.dirty = legacy.dirty;
    if let Some(path) = &legacy.path {
        if stem.is_some_and(|s| matrust::blocksim::registry::valid_model_name(s) && d.name == s) {
            d.file = Some(path.clone());
        } else {
            d.file = None;
            d.dirty = true;
        }
    } else {
        d.file = None;
    }
    let handle_bits = d.handle.to_bits();
    let preserved_file = d.file.clone();
    let m = reg.adopt(d)?;
    reg.note_open(m);
    if let Some(path) = preserved_file {
        let matches_baseline = legacy.baseline.as_ref().is_some_and(|base| {
            matrust::simulation::Model::load(&path).is_ok_and(|disk| disk.same_storage(base))
        });
        let ver = if matches_baseline {
            bd_view::inspect_bd_file(&path).unwrap_or(bd_view::BdDiskVersion::Unknown)
        } else {
            bd_view::BdDiskVersion::Unknown
        };
        bd_versions.insert(handle_bits, (path, ver));
    }
    let snapshot = reg.snapshot(Some(&model_name), 0);
    let status = if converted.warnings.is_empty() {
        "Recovered legacy block model from the last session.".to_string()
    } else {
        format!(
            "Recovered legacy block model from the last session with {} warning(s).",
            converted.warnings.len()
        )
    };
    Ok(bd_convert::BdOpenOutcome {
        model: model_name,
        adopted_handle: Some(f64::from_bits(handle_bits)),
        snapshot,
        warnings: converted.warnings,
        status,
        activate: legacy.activate,
    })
}

/// Keeps the worker's recorded disk-version baselines in sync with Registry models
/// opened or saved via Command Window commands (`load_system`, `open_system`, `save_system`).
pub(super) fn sync_bd_versions(
    engine: &mut matrust::Engine,
    dirty_before: &std::collections::BTreeMap<u64, bool>,
    bd_versions: &mut std::collections::BTreeMap<u64, (PathBuf, bd_view::BdDiskVersion)>,
) {
    let reg = engine.blocksim_registry_mut();
    let live_handles: std::collections::HashSet<u64> =
        reg.diagrams.iter().map(|d| d.handle.to_bits()).collect();
    bd_versions.retain(|h, _| live_handles.contains(h));
    for d in &reg.diagrams {
        let h = d.handle.to_bits();
        let Some(path) = &d.file else {
            bd_versions.remove(&h);
            continue;
        };
        let was_dirty = dirty_before.get(&h).copied().unwrap_or(true);
        let needs_record = match bd_versions.get(&h) {
            None => true,
            Some((p, _)) => !matrust::document::same_path(p, path) || (was_dirty && !d.dirty),
        };
        if needs_record && let Ok(ver) = bd_view::inspect_bd_file(path) {
            bd_versions.insert(h, (path.clone(), ver));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn finish(app: &mut Workspace) {
        let until = Instant::now() + Duration::from_secs(10);
        while app.busy && Instant::now() < until {
            app.receive();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.busy, "{}", app.status);
    }

    pub(super) fn frame(app: &mut Workspace, ctx: &egui::Context) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 800.),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui),
        )
    }

    /// Runs `source` in the Command Window and lets the Block Diagram
    /// refresh (finish, frame, finish, frame).
    pub(super) fn command(app: &mut Workspace, ctx: &egui::Context, source: &str) {
        app.run(source.into());
        finish(app);
        for _ in 0..3 {
            frame(app, ctx);
            finish(app);
        }
    }

    #[test]
    fn bd_b1_command_window_open_system_opens_the_tab() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(&mut app, &ctx, "x = 1;");
        assert!(
            !app.toolkits.bd.open,
            "plain commands leave the tool closed"
        );
        command(
            &mut app,
            &ctx,
            "new_system('m'); add_block('simulink/Math Operations/Gain','m/G');",
        );
        assert!(!app.toolkits.bd.open, "new_system opens no window");
        assert_eq!(app.toolkits.bd.models, ["m"], "the model list is current");
        command(&mut app, &ctx, "open_system('m');");
        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));
        let d = app.toolkits.bd.diagram.as_ref().expect("the copy arrived");
        assert!(d.block_index("G").is_some());
        // A later edit in the Command Window refreshes the open view.
        command(&mut app, &ctx, "add_block('simulink/Sinks/Scope','m/S');");
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert!(d.block_index("S").is_some(), "the view follows the engine");
        let saved = app
            .toolkits
            .tab_layout()
            .expect("the Block Diagram tab is saved in the layout");
        assert!(saved.open.contains(matrust::session::ToolTab::BlockDiagram));
        assert_eq!(
            saved.selected,
            Some(matrust::session::ToolTab::BlockDiagram)
        );
        // Closing the tab and opening the model again focuses it again.
        app.toolkits.close_tool(toolkits::Tool::BlockDiagram);
        assert!(!app.toolkits.bd.open);
        command(&mut app, &ctx, "open_system('m');");
        assert!(app.toolkits.bd.open);
    }

    fn frame_events(
        app: &mut Workspace,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| app.ui(ui),
        )
    }

    #[test]
    fn bd_b1_fix_snapshot_keeps_variable_editor_edit_and_selection() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "A = [1 2; 3 4]; C = {10, 20}; new_system('m');",
        );

        // Open Variable Editor on A, click cell (1, 1) -> selection (row 2, col 2),
        // and leave an uncommitted edit in the editor field.
        app.inspect_variable("A".into());
        frame(&mut app, &ctx);
        frame(&mut app, &ctx);
        let cell_pos = app.numeric_editor.cells[&(1, 1)].center();
        let click = |pressed| egui::Event::PointerButton {
            pos: cell_pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(cell_pos)]);
        frame_events(&mut app, &ctx, vec![click(true)]);
        frame_events(&mut app, &ctx, vec![click(false)]);
        assert_eq!((app.edit_row, app.edit_col), (2, 2));
        app.edit_value = "999".into();

        // Opening Block Diagram from the menu triggers a BlockDiagramSnapshot job.
        app.toolkits.bd.refresh();
        app.bd_open_tab();
        for _ in 0..3 {
            frame(&mut app, &ctx);
            finish(&mut app);
        }
        assert!(app.toolkits.bd.open);
        assert_eq!(app.toolkits.bd.models, ["m"]);
        assert_eq!(app.editing_variable.as_deref(), Some("A"));
        assert_eq!((app.edit_row, app.edit_col), (2, 2));
        assert_eq!(
            app.edit_value, "999",
            "uncommitted Variable Editor text must survive Block Diagram snapshot"
        );

        // Also verify an open cell-replacement target survives a Block Diagram snapshot.
        app.inspect_variable("C".into());
        frame(&mut app, &ctx);
        let binding = matrust::variable_edit::cell_replace::Binding::new(
            "C".into(),
            app.variables["C"].clone(),
        )
        .unwrap();
        let target =
            matrust::variable_edit::cell_replace::CellTarget::new(binding, vec![0]).unwrap();
        app.typed_inspector
            .replacement
            .open(target, app.numeric_editor.revision());
        assert!(app.typed_inspector.replacement.has_target());
        app.toolkits.bd.show_model("m");
        for _ in 0..3 {
            frame(&mut app, &ctx);
            finish(&mut app);
        }
        assert!(app.toolkits.bd.diagram.is_some());
        assert!(
            app.typed_inspector.replacement.has_target(),
            "cell replacement selection must survive Block Diagram snapshot"
        );
    }

    #[test]
    fn bd_b1_fix_only_open_system_sets_shown_model() {
        let dir = tempfile::tempdir().unwrap();
        let dir_s = dir.path().to_string_lossy().replace('\\', "/");
        let n_file = dir
            .path()
            .join("n.mrsim")
            .to_string_lossy()
            .replace('\\', "/");
        let k_file = dir
            .path()
            .join("k.mrsim")
            .to_string_lossy()
            .replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // Save n and k to disk and unload them, leaving m loaded.
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('m'); add_block('simulink/Sources/Constant','m/C'); \
                 new_system('n'); add_block('simulink/Math Operations/Gain','n/G'); \
                 save_system('n','{n_file}'); close_system('n',0); \
                 new_system('k'); add_block('simulink/Sources/Constant','k/C'); \
                 add_block('simulink/Sinks/Out1','k/Out'); add_line('k','C/1','Out/1'); \
                 save_system('k','{k_file}'); close_system('k',0);"
            ),
        );
        assert!(!app.toolkits.bd.open);

        // Explicit open_system('m') opens and shows m.
        command(&mut app, &ctx, "open_system('m');");
        assert!(app.toolkits.bd.open);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));

        // load_system from disk and on an already-loaded model must keep showing m.
        command(&mut app, &ctx, &format!("load_system('{n_file}');"));
        assert!(app.toolkits.bd.models.contains(&"n".to_string()));
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));
        command(&mut app, &ctx, "load_system('n');");
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));

        // Implicit load by sim must also keep showing m.
        command(&mut app, &ctx, &format!("addpath('{dir_s}'); sim('k');"));
        assert!(app.toolkits.bd.models.contains(&"k".to_string()));
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));

        // Starting with the tool closed, load_system alone must not open the tab.
        let mut closed = Workspace::with_context(ctx.clone(), true);
        frame(&mut closed, &ctx);
        command(&mut closed, &ctx, &format!("load_system('{n_file}');"));
        assert!(!closed.toolkits.bd.open);
        assert_eq!(closed.toolkits.bd.models, ["n"]);
    }

    #[test]
    fn bd_b1_fix_session_persists_block_diagram_tab() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(&mut app, &ctx, "new_system('m');");

        // Open in a specific order: BlockDiagram, Designer; keep BlockDiagram selected on 'm'.
        app.toolkits.bd.show_model("m");
        app.bd_open_tab();
        app.toolkits.open_tool(toolkits::Tool::Designer);
        app.toolkits.select_tool(toolkits::Tool::BlockDiagram);
        for _ in 0..2 {
            frame(&mut app, &ctx);
            finish(&mut app);
        }

        let saved = app.snapshot();
        let json = serde_json::to_string(&saved).expect("session serializes");
        let mut loaded: matrust::session::Session =
            serde_json::from_str(&json).expect("session deserializes");
        loaded.validate().expect("session validates");

        let tools = loaded.layout.tools.expect("tool tabs persisted");
        let open_tabs: Vec<_> = tools.open.iter().collect();
        assert_eq!(
            open_tabs,
            vec![
                matrust::session::ToolTab::BlockDiagram,
                matrust::session::ToolTab::Designer,
            ]
        );
        assert_eq!(
            tools.selected,
            Some(matrust::session::ToolTab::BlockDiagram)
        );
        assert_eq!(loaded.block_diagram_model.as_deref(), Some("m"));

        let mut restored = Workspace::with_context(ctx.clone(), true);
        restored.restore_session(loaded);
        assert!(restored.toolkits.bd.open);
        assert_eq!(
            restored.toolkits.tabs().collect::<Vec<_>>(),
            vec![toolkits::Tool::BlockDiagram, toolkits::Tool::Designer]
        );
        assert_eq!(
            restored.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(restored.toolkits.bd.model.as_deref(), Some("m"));

        // Closing BlockDiagram removes it and its saved model from the session snapshot.
        app.toolkits.close_tool(toolkits::Tool::BlockDiagram);
        let after_close = app.snapshot();
        assert!(after_close.block_diagram_model.is_none());
        assert!(
            !after_close
                .layout
                .tools
                .unwrap()
                .open
                .contains(matrust::session::ToolTab::BlockDiagram)
        );
    }

    pub(super) fn pump(app: &mut Workspace, ctx: &egui::Context) {
        for _ in 0..4 {
            frame(app, ctx);
            finish(app);
        }
    }

    #[test]
    fn bd_b2_save_and_load_system_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let save_path = dir.path().join("saved_roundtrip.mrsim");
        let save_str = save_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 80 120]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[240 80 280 120]); \
             open_system('m');",
        );
        assert!(app.toolkits.bd.is_dirty());

        // Edit via BlockDiagramEdit worker job (move + connect), then Save As via Ctrl+Shift+S.
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let c = d.block_index("C").unwrap();
        let s = d.block_index("S").unwrap();
        app.toolkits
            .bd
            .queue_edit(bd_edit::plan_move(&d, &[(s, [256., 96., 296., 136.])]).unwrap());
        pump(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.clone().unwrap();
        app.toolkits.bd.queue_edit(
            bd_edit::plan_connect(
                &d,
                matrust::blocksim::diagram::PortRef {
                    block: c,
                    port: 1,
                    kind: matrust::blocksim::PortKind::Outport,
                },
                matrust::blocksim::diagram::PortRef {
                    block: s,
                    port: 1,
                    kind: matrust::blocksim::PortKind::Inport,
                },
            )
            .unwrap(),
        );
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.is_dirty());

        // Trigger Save As with Ctrl+Shift+S using the headless picker hook.
        bd_view::BdView::set_test_save_as_choice(Some(save_path.clone()));
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            }],
        );
        finish(&mut app);
        pump(&mut app, &ctx);

        assert!(save_path.exists(), "saved file must exist on disk");
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("saved_roundtrip"));
        assert!(!app.toolkits.bd.is_dirty(), "save_system clears Dirty flag");
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram"
        );

        // Close and reload with load_system to verify full round trip.
        command(
            &mut app,
            &ctx,
            &format!(
                "close_system('saved_roundtrip', 0); load_system('{save_str}'); open_system('saved_roundtrip');"
            ),
        );
        let reloaded = app.toolkits.bd.diagram.as_ref().expect("reloaded diagram");
        let s_idx = reloaded.block_index("S").unwrap();
        assert_eq!(reloaded.blocks[s_idx].position, [256., 96., 296., 136.]);
        assert_eq!(reloaded.lines.len(), 1);
        assert!(!reloaded.dirty);
    }

    #[test]
    fn bd_b2_edit_error_shown_inline_and_keeps_snapshot() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[160 80 200 120]); \
             open_system('m');",
        );
        let before_rev = app.toolkits.bd.revision;
        let before_blocks: Vec<String> = app
            .toolkits
            .bd
            .diagram
            .as_ref()
            .unwrap()
            .blocks
            .iter()
            .map(|b| b.name.clone())
            .collect();

        // Try to rename G to C (duplicate name) -> engine rejects it.
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let g = d.block_index("G").unwrap();
        app.toolkits
            .bd
            .queue_edit(bd_edit::plan_rename(&d, g, "C").unwrap());
        pump(&mut app, &ctx);

        let err = app
            .toolkits
            .bd
            .error
            .clone()
            .expect("engine error must be recorded inline");
        assert!(err.contains("already exists"), "unexpected error: {err}");
        let (status_text, status_kind) = app
            .toolkits
            .app_status(toolkits::Tool::BlockDiagram, false)
            .unwrap();
        assert_eq!(status_kind, toolkits::AppStatus::Plain);
        assert!(
            !status_text.contains("already exists"),
            "status bar must not repeat inline error: {status_text}"
        );

        // Verify the error is painted inline in the tool frame and snapshot is untouched.
        let out = frame(&mut app, &ctx);
        let rendered: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            rendered.iter().any(|t| t.contains("already exists")),
            "inline error must be rendered in UI: {rendered:?}"
        );
        let after_blocks: Vec<String> = app
            .toolkits
            .bd
            .diagram
            .as_ref()
            .unwrap()
            .blocks
            .iter()
            .map(|b| b.name.clone())
            .collect();
        assert_eq!(after_blocks, before_blocks, "snapshot stayed as before");
        assert_eq!(app.toolkits.bd.revision, before_rev);

        // Next valid edit clears the inline error.
        app.toolkits
            .bd
            .queue_edit(bd_edit::plan_move(&d, &[(g, [176., 96., 216., 136.])]).unwrap());
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.error.is_none(), "valid edit clears error");
    }

    #[test]
    fn bd_b2_command_window_add_block_refreshes_open_view() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 80 120]); \
             open_system('m');",
        );
        // Perform a tool edit first, then add_block from the Command Window.
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let c = d.block_index("C").unwrap();
        app.toolkits
            .bd
            .queue_edit(bd_edit::plan_move(&d, &[(c, [64., 80., 104., 120.])]).unwrap());
        pump(&mut app, &ctx);

        command(
            &mut app,
            &ctx,
            "add_block('simulink/Math Operations/Gain','m/FromCmd','Position',[240 80 280 120]);",
        );
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert!(
            d.block_index("FromCmd").is_some(),
            "Command Window add_block refreshes the open view"
        );
        assert_eq!(
            d.blocks[d.block_index("C").unwrap()].position,
            [64., 80., 104., 120.]
        );
    }

    #[test]
    fn bd_b2_dirty_tab_title_follows_edits_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let dir_s = dir.path().to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!("cd('{dir_s}'); new_system('m'); open_system('m');"),
        );
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram"
        );

        // Editing marks the model dirty -> tab title gets '*'.
        command(
            &mut app,
            &ctx,
            "add_block('simulink/Math Operations/Gain','m/G','Position',[80 80 120 120]);",
        );
        assert!(app.toolkits.bd.is_dirty());
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram *"
        );

        // First Ctrl+S on an unsaved model opens the Save As picker (item 2) -> clears Dirty and removes '*'.
        bd_view::BdView::set_test_save_as_choice(Some(dir.path().join("m.mrsim")));
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        finish(&mut app);
        pump(&mut app, &ctx);
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram"
        );
        assert!(dir.path().join("m.mrsim").exists());
    }

    #[test]
    fn bd_c_workspace_ctrl_f_and_panel_width_session_persistence() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(&mut app, &ctx, "new_system('m'); open_system('m');");
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert!(app.toolkits.bd.library.open);

        // Close the library panel, then press Ctrl+F -> stays on Block Diagram
        // (does not jump to Script Editor), reopens library, focuses search.
        app.toolkits.bd.library.open = false;
        frame(&mut app, &ctx);
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        frame(&mut app, &ctx);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram),
            "Ctrl+F in Block Diagram must not leave the tool"
        );
        assert!(app.toolkits.bd.library.open);
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new(bd_library::SEARCH_ID))));

        // Drag the library panel's right resize border to widen it, then verify
        // width persists through Session snapshot -> JSON -> restore_session.
        let panel_rect = app
            .toolkits
            .bd
            .library
            .panel_rect
            .expect("library panel rect");
        let start_w = panel_rect.width();
        let edge = egui::pos2(panel_rect.right(), panel_rect.center().y);
        let dragged_to = egui::pos2(panel_rect.right() + 64., panel_rect.center().y);
        let ptr = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(edge)]);
        frame_events(&mut app, &ctx, vec![ptr(edge, true)]);
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(dragged_to)]);
        frame_events(&mut app, &ctx, vec![ptr(dragged_to, false)]);
        frame(&mut app, &ctx);

        let resized = app
            .toolkits
            .bd
            .library
            .width
            .expect("dragging resize handle must record width");
        assert!(
            resized > start_w + 30.,
            "resized width {resized} should exceed initial {start_w}"
        );

        let saved = app.snapshot();
        assert_eq!(saved.layout.bd_library_width, Some(resized));
        let json = serde_json::to_string(&saved).expect("session serializes");
        let mut loaded: matrust::session::Session =
            serde_json::from_str(&json).expect("session deserializes");
        loaded.validate().expect("session validates");
        assert_eq!(loaded.layout.bd_library_width, Some(resized));

        let mut restored = Workspace::with_context(ctx.clone(), true);
        restored.restore_session(loaded);
        assert_eq!(restored.toolkits.bd.library.width, Some(resized));
    }

    #[test]
    fn bd_e_workspace_run_toolbar_updates_live_scope_and_out() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','2','Frequency','1','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_block('simulink/Sinks/Out1','m/Out','Position',[220 180 280 220]);
             add_line('m','Sine/1','Scope/1');
             add_line('m','Sine/1','Out/1');
             set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1','SaveFormat','Array');
             open_system('m');",
        );
        // Open Scope window directly via BdScopes (double-click is covered in bd_scope tests).
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let scope_idx = d.block_index("Scope").unwrap();
        let scope_h = d.blocks[scope_idx].handle.to_bits();
        assert!(app.toolkits.bd.scopes.open(&d, scope_idx));
        frame(&mut app, &ctx);

        // Press Ctrl+T to run via Job::BlockDiagramRun on the real Worker.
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
        finish(&mut app);
        for _ in 0..3 {
            frame(&mut app, &ctx);
            finish(&mut app);
        }

        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
        assert!((app.toolkits.bd.run.sim_time() - 1.0).abs() < 1e-12);
        assert!(
            app.variables.contains_key("out"),
            "SimulationCommand start populates workspace 'out'"
        );
        let win = app.toolkits.bd.scopes.window_for(scope_h).unwrap();
        assert_eq!(win.last_series.len(), 1);
        let [t_end, y_end] = *win.last_series[0].points.last().unwrap();
        assert!((t_end - 1.0).abs() < 1e-12);
        assert!((y_end - 2.0 * 1.0_f64.sin()).abs() < 1e-12);
    }

    #[test]
    fn bd_e_workspace_pause_continue_stop_live_on_worker() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/Scope','Position',[220 80 280 120]);
             add_line('m','Clock/1','Scope/1');
             set_param('m','Solver','ode1','FixedStep','1e-3','StopTime','2000');
             open_system('m');",
        );

        // Start via Ctrl+T -> submits Job::BlockDiagramRun on the real worker.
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
        assert!(app.busy, "worker must be running the simulation");

        // Poll frames while worker is busy until Arc<Live> arrives and sim advances.
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(&mut app, &ctx);
            if app.toolkits.bd.run.status_text() == "running"
                && app.toolkits.bd.run.sim_time() > 0.0
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "running");
        assert!(app.busy, "worker is still busy while running");

        // Pause directly from UI thread while worker is busy.
        app.toolkits.bd.request_pause_or_continue();
        frame(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.run.status_text(), "paused");
        // Wait for the in-progress major step to reach wait_while_paused.
        let mut held = app.toolkits.bd.run.sim_time();
        let settle_until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < settle_until {
            std::thread::sleep(Duration::from_millis(30));
            let now = app.toolkits.bd.run.sim_time();
            if now == held {
                break;
            }
            held = now;
        }
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(
            app.toolkits.bd.run.sim_time(),
            held,
            "sim time must hold while paused on real worker"
        );

        // Continue directly from UI thread.
        app.toolkits.bd.request_pause_or_continue();
        let until = Instant::now() + Duration::from_secs(30);
        while app.toolkits.bd.run.sim_time() <= held && Instant::now() < until {
            frame(&mut app, &ctx);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(app.toolkits.bd.run.sim_time() > held);

        // Stop via Ctrl+Shift+T directly from UI thread.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            }],
        );
        finish(&mut app);
        frame(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
        assert!(app.toolkits.bd.error.is_none());
    }

    #[test]
    fn bd_e_workspace_run_error_in_status_and_command_window() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Scope','m/S','Position',[220 80 280 120]);
             add_line('m','C/1','S/1');
             set_param('m','StopTime','-1');
             open_system('m');",
        );

        // Run via Ctrl+T -> fails in compile; error shows in both tool status and console.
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
        finish(&mut app);
        frame(&mut app, &ctx);

        assert!(
            app.toolkits
                .bd
                .error
                .as_deref()
                .is_some_and(|e| e.contains("StopTime")),
            "error strip must show run error: {:?}",
            app.toolkits.bd.error
        );
        assert!(
            !app.toolkits.bd.status().contains("StopTime"),
            "status line must not repeat run error: {}",
            app.toolkits.bd.status()
        );
        // The Command Window has the message once, without the position of
        // the hidden command.
        assert!(
            !app.console
                .iter()
                .any(|line| line.contains("Line 1, column 1")),
            "{:?}",
            app.console
        );
        let lines = app.console.iter().filter(|l| l.contains("StopTime"));
        assert_eq!(lines.count(), 1, "{:?}", app.console);
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
    }

    #[test]
    fn bd_e_workspace_stop_time_edit_persists_across_run() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m');
             add_block('simulink/Sources/Clock','m/C','Position',[40 80 100 120]);
             add_block('simulink/Sinks/Display','m/D','Position',[220 80 280 120]);
             add_line('m','C/1','D/1');
             set_param('m','Solver','ode4','FixedStep','0.25','StopTime','1');
             open_system('m');",
        );
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let disp_idx = d.block_index("D").unwrap();
        let disp_h = d.blocks[disp_idx].handle.to_bits();
        assert!(app.toolkits.bd.scopes.open(&d, disp_idx));

        // Edit StopTime toolbar field to "2" and immediately trigger Ctrl+T.
        app.toolkits.bd.run.stop_time_text = "2".into();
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
        // Pump: first job commits set_param StopTime, second runs the simulation.
        for _ in 0..6 {
            finish(&mut app);
            frame(&mut app, &ctx);
        }

        assert_eq!(app.toolkits.bd.run.stop_time_text, "2");
        assert!((app.toolkits.bd.run.sim_time() - 2.0).abs() < 1e-12);
        let win = app.toolkits.bd.scopes.window_for(disp_h).unwrap();
        assert_eq!(win.last_display_values, vec![2.0]);
    }

    fn collect_painted_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_painted_texts(s, out);
                }
            }
            _ => {}
        }
    }

    fn click_menu_label(app: &mut Workspace, ctx: &egui::Context, label: &str) {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let mut pos = None;
        for _ in 0..4 {
            let out = frame(app, ctx);
            pos = out
                .shapes
                .iter()
                .rev()
                .find_map(|s| find(&s.shape, label).filter(|p| s.clip_rect.contains(*p)));
            if pos.is_some() {
                break;
            }
        }
        let pos = pos.unwrap_or_else(|| panic!("label '{label}' not visible"));
        for pressed in [true, false] {
            frame_events(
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

    fn eval_text(app: &mut Workspace, ctx: &egui::Context, expr: &str) -> String {
        command(app, ctx, &format!("h1_val = {expr};"));
        match app.variables.get("h1_val") {
            Some(matrust::Array::Character(c)) => c.to_string(),
            Some(matrust::Array::Str(s)) => s
                .data()
                .first()
                .and_then(|v| v.as_deref())
                .unwrap_or_default()
                .to_string(),
            other => panic!(
                "expected text from {expr}, got {other:?} (status: {}, console: {:?})",
                app.status,
                app.console.last()
            ),
        }
    }

    #[test]
    fn bd_h1_subsystem_and_params_round_trip() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let fixture = root.join("tests/fixtures/mrsim-old/all_blocks_v2.mrsim");
        let dir = tempfile::tempdir().unwrap();
        let saved_path = dir.path().join("roundtrip_sub.mrsim");
        let saved_str = saved_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // Open old .mrsim containing SosFilter (Subsystem) + all parameterized blocks.
        app.open_path(fixture);
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        let model = app.toolkits.bd.model.clone().expect("opened legacy model");
        let d_before = app.toolkits.bd.diagram.clone().expect("diagram loaded");
        assert!(d_before.block_in("Biquads", "Section1").is_some());
        assert!(d_before.block_in("Biquads", "Section2").is_some());
        assert!(d_before.block_in("Biquads", "In1").is_some());
        assert!(d_before.block_in("Biquads", "Out1").is_some());

        let checks = [
            ("Const", "Value"),
            ("Wave", "Amplitude"),
            ("Wave", "Frequency"),
            ("Wave", "Phase"),
            ("Pulse", "Time"),
            ("Pulse", "Before"),
            ("Pulse", "After"),
            ("Scaled", "Gain"),
            ("Combined", "Inputs"),
            ("Ratio", "Inputs"),
            ("Select", "Criteria"),
            ("Select", "Threshold"),
            ("Shifted", "Bias"),
            ("Clamped", "LowerLimit"),
            ("Clamped", "UpperLimit"),
            ("Delayed", "InitialCondition"),
            ("Accum", "InitialCondition"),
            ("Accum", "gainval"),
            ("Iir", "Numerator"),
            ("Iir", "Denominator"),
            ("Biquads/Section1", "Numerator"),
            ("Biquads/Section1", "Denominator"),
            ("Biquads/Section2", "Numerator"),
            ("Biquads/Section2", "Denominator"),
        ];
        let before_params: Vec<String> = checks
            .iter()
            .map(|(blk, param)| {
                eval_text(
                    &mut app,
                    &ctx,
                    &format!("get_param('{model}/{blk}','{param}')"),
                )
            })
            .collect();

        // Save in the new format, close, and reopen through the desktop open path.
        command(
            &mut app,
            &ctx,
            &format!("save_system('{model}','{saved_str}'); close_system('roundtrip_sub',0);"),
        );
        let saved_json = std::fs::read_to_string(&saved_path).unwrap();
        assert_eq!(
            bd_convert::detect_mrsim_format(&saved_json).unwrap(),
            bd_convert::MrsimFormat::BlocksimV2
        );

        app.open_path(saved_path);
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("roundtrip_sub"));
        let d_after = app.toolkits.bd.diagram.clone().unwrap();
        assert_eq!(d_after.blocks.len(), d_before.blocks.len());
        assert_eq!(d_after.lines.len(), d_before.lines.len());
        assert!(app.toolkits.bd.active_warnings().is_empty());

        for ((blk, param), expected) in checks.iter().zip(&before_params) {
            let actual = eval_text(
                &mut app,
                &ctx,
                &format!("get_param('roundtrip_sub/{blk}','{param}')"),
            );
            assert_eq!(
                &actual, expected,
                "param {blk}.{param} changed across round-trip"
            );
        }
        // Reopened model with subsystem still runs cleanly with `sim`.
        command(&mut app, &ctx, "sim_out = sim('roundtrip_sub');");
        assert!(app.variables.contains_key("sim_out"));
    }

    #[test]
    fn bd_h1_dropped_content_warning_shown() {
        let dir = tempfile::tempdir().unwrap();
        let bad_path = dir.path().join("legacy_with_unmappable.mrsim");
        let legacy_json = r#"{
            "version": 1,
            "sample_time": 0.01,
            "steps": 20,
            "custom_meta": "unsupported-top-level",
            "nodes": [
                {
                    "name": "Src",
                    "block": { "type": "Constant", "value": 4.0 },
                    "inputs": []
                },
                {
                    "name": "Mystery",
                    "block": { "type": "WarpDrive", "factor": 99.0 },
                    "inputs": [0]
                },
                {
                    "name": "Scaled",
                    "block": { "type": "Gain", "gain": 2.0, "extra_knob": 7 },
                    "inputs": [0]
                },
                {
                    "name": "Out",
                    "block": { "type": "Scope" },
                    "inputs": [1]
                }
            ]
        }"#;
        std::fs::write(&bad_path, legacy_json).unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        app.open_path(bad_path);
        pump(&mut app, &ctx);

        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        let d = app
            .toolkits
            .bd
            .diagram
            .as_ref()
            .expect("diagram opened despite unmappable content");
        assert!(d.block_index("Src").is_some());
        assert!(d.block_index("Scaled").is_some());
        assert!(d.block_index("Out").is_some());
        assert!(d.block_index("Mystery").is_none());

        let warnings = app.toolkits.bd.active_warnings();
        assert!(!warnings.is_empty(), "warnings must never be silent");
        let joined = warnings.join("\n");
        assert!(
            joined.contains("WarpDrive"),
            "must list dropped block type: {joined}"
        );
        assert!(
            joined.contains("custom_meta"),
            "must list dropped top-level field: {joined}"
        );
        assert!(
            joined.contains("extra_knob"),
            "must list dropped block param: {joined}"
        );
        assert!(
            joined.contains("Mystery"),
            "must list dropped connection: {joined}"
        );

        // Warning strip must be visibly painted in the Block Diagram UI.
        let out = frame(&mut app, &ctx);
        let mut texts = Vec::new();
        for s in &out.shapes {
            collect_painted_texts(&s.shape, &mut texts);
        }
        assert!(
            texts.iter().any(|t| t.contains("Import warning")),
            "visible warning header missing from painted UI: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("WarpDrive")),
            "dropped block warning missing from painted UI: {texts:?}"
        );

        // Dismiss clears the warning strip cleanly.
        app.toolkits.bd.dismiss_warnings();
        assert!(app.toolkits.bd.active_warnings().is_empty());
    }

    #[test]
    fn bd_h1_menu_new_and_open_land_in_block_diagram() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let old_mrsim = root.join("tests/fixtures/mrsim-old/default_v1.mrsim");
        let slx_path = root.join("tests/fixtures/slx/slx-inherited-rate-admission-1526/chain.slx");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // 1. Menu > File > New model creates a fresh blocksim model in Block Diagram.
        click_menu_label(&mut app, &ctx, "Menu");
        click_menu_label(&mut app, &ctx, "File");
        click_menu_label(&mut app, &ctx, "New model");
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("untitled"));
        assert!(app.toolkits.bd.diagram.as_ref().unwrap().blocks.is_empty());

        // 2. File > Open path (queued/open_path) of legacy .mrsim opens in Block Diagram.
        app.open_path(old_mrsim.clone());
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("default_v1"));
        assert_eq!(app.toolkits.bd.diagram.as_ref().unwrap().blocks.len(), 5);
        assert!(
            app.recent
                .iter()
                .any(|p| matrust::document::same_path(p, &old_mrsim))
        );

        // 3. Drag-drop of .slx opens writable in Block Diagram.
        let _ = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 800.),
                )),
                dropped_files: vec![crate::ui_tests::dropped_file(slx_path.clone())],
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("chain"));
        assert_eq!(app.status, "Opened SLX model 'chain'");
        assert!(!app.toolkits.bd.is_dirty());
        assert!(
            app.toolkits
                .bd
                .diagram
                .as_ref()
                .unwrap()
                .file
                .as_deref()
                .is_some_and(|p| matrust::document::same_path(p, &slx_path))
        );

        // 4. Recent files menu opens the previously opened .mrsim in Block Diagram.
        app.toolkits.close_tool(toolkits::Tool::BlockDiagram);
        assert!(!app.toolkits.bd.open);
        click_menu_label(&mut app, &ctx, "Menu");
        click_menu_label(&mut app, &ctx, "File");
        click_menu_label(&mut app, &ctx, "Recent");
        let recent_label = crate::path_label::display(
            app.recent
                .iter()
                .find(|p| matrust::document::same_path(p, &old_mrsim))
                .expect("old_mrsim in recent"),
        )
        .to_string();
        click_menu_label(&mut app, &ctx, &recent_label);
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("default_v1"));
    }

    #[test]
    fn bd_h1_old_format_save_writes_new_format_and_save_as_keeps_copy() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = tempfile::tempdir().unwrap();

        // Copy an old-format v2 .mrsim and test Save As keeps original copy untouched.
        let legacy_src = dir.path().join("legacy_keep.mrsim");
        std::fs::copy(
            root.join("tests/fixtures/mrsim-old/positioned_v2.mrsim"),
            &legacy_src,
        )
        .unwrap();
        let original_bytes = std::fs::read(&legacy_src).unwrap();
        assert_eq!(
            bd_convert::detect_mrsim_format(std::str::from_utf8(&original_bytes).unwrap()).unwrap(),
            bd_convert::MrsimFormat::LegacyModel { version: 2 }
        );

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        app.open_path(legacy_src.clone());
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("legacy_keep"));
        assert!(app.status.contains("Save writes the new format"));

        let save_as_copy = dir.path().join("saved_copy.mrsim");
        bd_view::BdView::set_test_save_as_choice(Some(save_as_copy.clone()));
        assert!(app.bd_handle_save_shortcut(true));
        pump(&mut app, &ctx);

        // Save As wrote the new format and preserved the original old-format file byte-for-byte.
        assert_eq!(std::fs::read(&legacy_src).unwrap(), original_bytes);
        let copy_text = std::fs::read_to_string(&save_as_copy).unwrap();
        assert_eq!(
            bd_convert::detect_mrsim_format(&copy_text).unwrap(),
            bd_convert::MrsimFormat::BlocksimV2
        );
        let mut h = matrust::blocksim::diagram::Handles::default();
        let parsed = matrust::blocksim::file::from_json(&copy_text, &mut h).unwrap();
        assert_eq!(parsed.blocks.len(), 5);

        // Now open another old-format file and invoke Save (Ctrl+S): writes new format in place.
        let overwrite_path = dir.path().join("legacy_overwrite.mrsim");
        std::fs::copy(
            root.join("tests/fixtures/mrsim-old/positioned_v2.mrsim"),
            &overwrite_path,
        )
        .unwrap();
        app.open_path(overwrite_path.clone());
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("legacy_overwrite"));
        assert!(app.bd_handle_save_shortcut(false));
        pump(&mut app, &ctx);

        let rewritten = std::fs::read_to_string(&overwrite_path).unwrap();
        assert_eq!(
            bd_convert::detect_mrsim_format(&rewritten).unwrap(),
            bd_convert::MrsimFormat::BlocksimV2
        );
        assert!(matrust::blocksim::file::from_json(&rewritten, &mut h).is_ok());

        // SLX opens writable, and Save As preserves original .slx while writing .mrsim.
        let slx_copy = dir.path().join("source_chain.slx");
        std::fs::copy(
            root.join("tests/fixtures/slx/slx-inherited-rate-admission-1526/chain.slx"),
            &slx_copy,
        )
        .unwrap();
        let slx_bytes = std::fs::read(&slx_copy).unwrap();
        app.open_path(slx_copy.clone());
        pump(&mut app, &ctx);
        assert_eq!(app.status, "Opened SLX model 'source_chain'");
        assert!(!app.toolkits.bd.is_dirty());
        assert!(
            app.toolkits
                .bd
                .diagram
                .as_ref()
                .unwrap()
                .file
                .as_deref()
                .is_some_and(|p| matrust::document::same_path(p, &slx_copy))
        );

        let slx_out = dir.path().join("from_slx.mrsim");
        bd_view::BdView::set_test_save_as_choice(Some(slx_out.clone()));
        assert!(app.bd_handle_save_shortcut(true));
        pump(&mut app, &ctx);
        assert_eq!(std::fs::read(&slx_copy).unwrap(), slx_bytes);
        let slx_saved = std::fs::read_to_string(&slx_out).unwrap();
        assert_eq!(
            bd_convert::detect_mrsim_format(&slx_saved).unwrap(),
            bd_convert::MrsimFormat::BlocksimV2
        );
    }

    #[test]
    fn bd_h1_new_format_mrsim_loads_through_blocksim_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("modern_model.mrsim");
        let file_str = file_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('modern_model');
                 add_block('simulink/Sources/Constant','modern_model/C','Value','K_ws');
                 add_block('simulink/Sinks/Scope','modern_model/S');
                 add_line('modern_model','C/1','S/1');
                 set_param('modern_model','StopTime','2.5');
                 w = get_param('modern_model','ModelWorkspace');
                 w.assignin('K_ws', 7.5);
                 save_system('modern_model','{file_str}');
                 close_system('modern_model',0);"
            ),
        );

        app.open_path(file_path);
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.open);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("modern_model"));
        assert!(app.toolkits.bd.active_warnings().is_empty());
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(d.config.get("StopTime").map(String::as_str), Some("2.5"));
        assert!(d.workspace.contains_key("K_ws"));
        assert!(!d.dirty);
    }

    #[test]
    fn bd_h1_existing_shortcuts_and_panels_preserved() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let fixture = root.join("tests/fixtures/mrsim-old/positioned_v2.mrsim");
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        app.open_path(fixture);
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        // Ctrl+T runs the converted legacy model cleanly.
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
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.error.is_none());
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
        assert!(app.toolkits.bd.run.sim_time() > 0.9);
    }

    const DEMO1_SCRIPT: &str = include_str!("../../examples/blocksim/demo1_bouncing_ball.m");
    const DEMO2_SCRIPT: &str = include_str!("../../examples/blocksim/demo2_mass_spring_damper.m");
    const DEMO3_SCRIPT: &str = include_str!("../../examples/blocksim/demo3_pid_loop.m");
    const DEMO4_SCRIPT: &str = include_str!("../../examples/blocksim/demo4_van_der_pol.m");
    const DEMO5_SCRIPT: &str = "
m = 'demo5_filter_chain';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Sine Wave', [m '/Sine'], 'Amplitude', '1.5', ...
    'Bias', '0.5', 'Frequency', '3*pi', 'Phase', '0.3', 'SampleTime', '0.01');
add_block('simulink/Discrete/Discrete Transfer Fcn', [m '/Fast filter'], ...
    'Numerator', '[0.1 0.05]', 'Denominator', '[1 -1.2 0.5]', 'SampleTime', '0.01');
add_block('simulink/Signal Attributes/Rate Transition', [m '/RT'], ...
    'OutPortSampleTime', '0.05');
add_block('simulink/Discrete/Discrete Filter', [m '/Slow filter'], ...
    'Numerator', '[0.4 0.3]', 'Denominator', '[1 -0.3]', 'SampleTime', '0.05');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/fast']);
add_line(m, 'Sine/1', 'Fast filter/1');
add_line(m, 'Fast filter/1', 'RT/1');
add_line(m, 'RT/1', 'Slow filter/1');
add_line(m, 'Slow filter/1', 'y/1');
add_line(m, 'Fast filter/1', 'fast/1');
set_param(m, 'StopTime', '2', 'SaveFormat', 'Array');
out = sim(m);
";
    const DEMO6_SCRIPT: &str = "
variant = 'held';
m = 'demo6_enabled_subsystem';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Constant', [m '/Rate'], 'Value', '2');
add_block('simulink/Sources/Pulse Generator', [m '/Enable'], 'Period', '2', ...
    'PulseWidth', '50', 'PhaseDelay', '0.5');
add_block('simulink/Ports & Subsystems/Enabled Subsystem', [m '/Sub']);
delete_line([m '/Sub'], 'In1/1', 'Out1/1');
add_block('simulink/Continuous/Integrator', [m '/Sub/Integrator'], ...
    'InitialCondition', '1');
add_line([m '/Sub'], 'In1/1', 'Integrator/1');
add_line([m '/Sub'], 'Integrator/1', 'Out1/1');
set_param([m '/Sub/Enable'], 'StatesWhenEnabling', variant);
set_param([m '/Sub/Out1'], 'OutputWhenDisabled', variant, 'InitialOutput', '-1');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/enable']);
add_line(m, 'Rate/1', 'Sub/1');
add_line(m, 'Enable/1', 'Sub/Enable');
add_line(m, 'Sub/1', 'y/1');
add_line(m, 'Enable/1', 'enable/1');
set_param(m, 'Solver', 'ode45', 'StopTime', '6', 'SaveFormat', 'Array');
out = sim(m);
";

    fn find_button_pos(out: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, label)),
                _ => None,
            }
        }
        out.shapes.iter().find_map(|s| walk(&s.shape, label))
    }

    /// Runs `script` headlessly for reference `out.tout(end)` and `out.yout(end, :)`,
    /// then opens the same model in the desktop Block Diagram tool with a live
    /// Scope wired to `scope_sources`, clicks the toolbar Run button, polls with
    /// a deadline until stopped, and checks every final Scope channel against the
    /// headless `sim` values to 1e-9 relative tolerance.
    fn run_demo_in_tool_and_match_headless(script: &str, model_name: &str, scope_sources: &[&str]) {
        // 1. Headless reference via `sim(m)`.
        let mut headless = matrust::Engine::default();
        headless
            .execute(script)
            .unwrap_or_else(|err| panic!("headless {model_name}: {err}"));
        headless
            .execute("t_end__ = double(out.tout(end)); y_end__ = double(out.yout(end, :));")
            .unwrap();
        let ref_t = match headless.array("t_end__").unwrap() {
            matrust::Array::Numeric(m) => m.data()[0],
            other => panic!("t_end__ not numeric: {other:?}"),
        };
        let ref_y = match headless.array("y_end__").unwrap() {
            matrust::Array::Numeric(m) => m.data().to_vec(),
            other => panic!("y_end__ not numeric: {other:?}"),
        };
        assert_eq!(
            ref_y.len(),
            scope_sources.len(),
            "{model_name}: expected {} outputs, got {}",
            scope_sources.len(),
            ref_y.len()
        );

        // 2. Build the same model in the desktop workspace, wire a live Scope,
        //    and open it in the Block Diagram tool.
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        let mut setup = String::from(script);
        setup.push_str(&format!(
            "\nclear out;\n\
             add_block('simulink/Sinks/Scope', '{model_name}/LiveScope', \
             'NumInputPorts', '{}', 'Position', [580 80 620 140]);\n",
            scope_sources.len()
        ));
        for (k, src) in scope_sources.iter().enumerate() {
            setup.push_str(&format!(
                "add_line('{model_name}', '{src}', 'LiveScope/{}');\n",
                k + 1
            ));
        }
        setup.push_str(&format!("open_system('{model_name}');\n"));
        command(&mut app, &ctx, &setup);

        assert!(app.toolkits.bd.open, "{model_name}: Block Diagram tab open");
        assert_eq!(
            app.toolkits.bd.model.as_deref(),
            Some(model_name),
            "{model_name}: active model"
        );
        let d = app
            .toolkits
            .bd
            .diagram
            .clone()
            .expect("diagram snapshot loaded");
        let scope_idx = d.block_index("LiveScope").expect("LiveScope block");
        let scope_h = d.blocks[scope_idx].handle.to_bits();
        assert!(app.toolkits.bd.scopes.open(&d, scope_idx));

        // 3. Render the toolbar and click its "Run" button.
        let out = frame(&mut app, &ctx);
        let run_pos =
            find_button_pos(&out, "Run").expect("Block Diagram toolbar Run button rendered");
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(run_pos)]);
        frame_events(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos: run_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: run_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );

        // 4. Poll with a deadline until the run completes and the live Scope updates.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut saw_run_work = app.busy || app.toolkits.bd.run.is_running();
        while Instant::now() < deadline {
            app.receive();
            frame(&mut app, &ctx);
            if app.busy || app.toolkits.bd.run.is_running() {
                saw_run_work = true;
            }
            if !app.busy
                && !app.toolkits.bd.run.is_running()
                && !app.toolkits.bd.asking
                && app.variables.contains_key("out")
            {
                break;
            }
            std::thread::yield_now();
        }
        assert!(saw_run_work, "{model_name}: toolbar Run started simulation");
        assert!(
            !app.busy && !app.toolkits.bd.run.is_running(),
            "{model_name}: simulation timed out (status={})",
            app.status
        );
        frame(&mut app, &ctx);

        assert!(
            app.toolkits.bd.error.is_none(),
            "{model_name}: unexpected run error: {:?}",
            app.toolkits.bd.error
        );
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");

        // 5. Compare final live Scope time & values against headless `sim` to 1e-9 relative.
        let win = app
            .toolkits
            .bd
            .scopes
            .window_for(scope_h)
            .expect("live Scope window");
        assert_eq!(
            win.last_series.len(),
            scope_sources.len(),
            "{model_name}: scope series count"
        );
        for (k, &want_y) in ref_y.iter().enumerate() {
            let pts = &win.last_series[k].points;
            assert!(
                pts.len() >= 2,
                "{model_name} ch {k}: expected trace samples, got {}",
                pts.len()
            );
            let [got_t, got_y] = *pts.last().unwrap();
            let tol_t = 1e-9 * ref_t.abs().max(1.0);
            let tol_y = 1e-9 * want_y.abs().max(1.0);
            assert!(
                (got_t - ref_t).abs() <= tol_t,
                "{model_name} ch {k}: final t={got_t}, headless={ref_t}"
            );
            assert!(
                (got_y - want_y).abs() <= tol_y,
                "{model_name} ch {k}: final y={got_y}, headless={want_y}"
            );
        }
    }

    #[test]
    fn bd_h2_demo_1_bouncing_ball() {
        run_demo_in_tool_and_match_headless(
            DEMO1_SCRIPT,
            "demo1_bouncing_ball",
            &["Position/1", "Velocity/1"],
        );
    }

    #[test]
    fn bd_h2_demo_2_mass_spring_damper() {
        run_demo_in_tool_and_match_headless(
            DEMO2_SCRIPT,
            "demo2_mass_spring_damper",
            &["Displacement/1", "Velocity/1"],
        );
    }

    #[test]
    fn bd_h2_demo_3_pid_loop() {
        run_demo_in_tool_and_match_headless(DEMO3_SCRIPT, "demo3_pid_loop", &["Plant/1", "PID/1"]);
    }

    #[test]
    fn bd_h2_demo_4_van_der_pol() {
        run_demo_in_tool_and_match_headless(DEMO4_SCRIPT, "demo4_van_der_pol", &["X1/1", "X2/1"]);
    }

    #[test]
    fn bd_h2_demo_5_discrete_filter_chain() {
        run_demo_in_tool_and_match_headless(
            DEMO5_SCRIPT,
            "demo5_filter_chain",
            &["Slow filter/1", "Fast filter/1"],
        );
    }

    #[test]
    fn bd_h2_demo_6_enabled_subsystem() {
        run_demo_in_tool_and_match_headless(
            DEMO6_SCRIPT,
            "demo6_enabled_subsystem",
            &["Sub/1", "Enable/1"],
        );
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

    fn find_text_center(out: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        out.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                Some(t.galley.rect.translate(t.pos.to_vec2()).center())
            }
            _ => None,
        })
    }

    fn click_text_button(
        app: &mut Workspace,
        ctx: &egui::Context,
        label: &str,
    ) -> egui::FullOutput {
        let out = frame(app, ctx);
        let pos = find_text_center(&out, label)
            .unwrap_or_else(|| panic!("button {label:?} not found in {:?}", rendered_texts(&out)));
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(app, ctx, vec![egui::Event::PointerMoved(pos), btn(true)]);
        frame_events(app, ctx, vec![egui::Event::PointerMoved(pos), btn(false)])
    }

    fn send_root_close(app: &mut Workspace, ctx: &egui::Context) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280., 800.),
            )),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        crate::headless::run(ctx, input, |ui| app.ui(ui))
    }

    #[test]
    fn bd_fx4_quit_with_unsaved_model_waits_for_a_decision() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('plant'); add_block('simulink/Sources/Constant','plant/C'); open_system('plant');",
        );
        assert!(app.has_dirty_block_models());

        let output = send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);
        assert!(!app.allow_close);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::CancelClose)),
            "closing with an unsaved model must send CancelClose"
        );
        let modal_out = frame(&mut app, &ctx);
        let texts = rendered_texts(&modal_out);
        assert!(
            texts.iter().any(|t| t == "Model: plant"),
            "modal must list the dirty model: {texts:?}"
        );

        // Cancel keeps the app open and the model dirty.
        click_text_button(&mut app, &ctx, "Cancel");
        assert!(!app.pending_quit);
        assert!(!app.allow_close);
        assert!(app.has_dirty_block_models());
    }

    #[test]
    fn bd_fx4_quit_lists_every_dirty_model() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        // Dirty script + two dirty models (only alpha shown in Block Diagram; beta hidden) + one clean model.
        app.documents[0].text = "x = 42;\n".into();
        app.documents[0].changed();
        command(
            &mut app,
            &ctx,
            "new_system('alpha'); add_block('simulink/Sources/Constant','alpha/C'); \
             new_system('beta'); add_block('simulink/Math Operations/Gain','beta/G'); \
             new_system('clean_one'); \
             open_system('alpha');",
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("alpha"));
        let dirty_names: Vec<&str> = app
            .toolkits
            .bd
            .dirty_models
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(dirty_names, vec!["alpha", "beta"]);

        let output = send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::CancelClose))
        );
        let modal_out = frame(&mut app, &ctx);
        let texts = rendered_texts(&modal_out);
        assert!(
            texts.iter().any(|t| t.starts_with("Script:")),
            "unsaved script listed alongside models: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Model: alpha"),
            "shown dirty model listed: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Model: beta"),
            "non-shown dirty model listed: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Model: clean_one"),
            "clean model must not be listed: {texts:?}"
        );
    }

    #[test]
    fn bd_fx4_quit_save_saves_existing_and_untitled_and_cancel_save_as_keeps_open() {
        let dir = tempfile::tempdir().unwrap();
        let saved_a = dir.path().join("saved_a.mrsim");
        let saved_a_str = saved_a.to_string_lossy().replace('\\', "/");
        let saved_b = dir.path().join("saved_b.mrsim");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        // saved_a already has a disk path; untitled_b has no file path (Save As required).
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('saved_a'); save_system('saved_a','{saved_a_str}'); \
                 add_block('simulink/Sources/Constant','saved_a/C','Value','7'); \
                 new_system('untitled_b'); add_block('simulink/Math Operations/Gain','untitled_b/G','Gain','3'); \
                 open_system('saved_a');"
            ),
        );
        assert_eq!(app.toolkits.bd.dirty_models.len(), 2);
        assert!(app.toolkits.bd.dirty_models[0].file.is_some());
        assert!(app.toolkits.bd.dirty_models[1].file.is_none());

        send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);

        // First Save click: saved_a saves directly via save_system, then untitled_b asks Save As -> Cancel keeps app open.
        bd_view::BdView::set_test_save_as_choice(None);
        click_text_button(&mut app, &ctx, "Save");
        finish(&mut app);
        pump(&mut app, &ctx);
        assert!(
            !app.allow_close,
            "cancelling Save As for untitled model must keep the app open"
        );
        assert!(app.pending_quit);
        assert_eq!(
            app.toolkits
                .bd
                .dirty_models
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            vec!["untitled_b"],
            "saved_a was already saved; only untitled_b remains dirty"
        );
        let saved_a_contents = std::fs::read_to_string(&saved_a).unwrap();
        assert!(
            saved_a_contents.contains("\"C\"") && saved_a_contents.contains("\"7\""),
            "saved_a must have persisted the new block: {saved_a_contents}"
        );
        assert!(!saved_b.exists());

        // Second Save click: supply Save As path for untitled_b -> saves and closes the app.
        bd_view::BdView::push_test_save_as_choice(Some(saved_b.clone()));
        click_text_button(&mut app, &ctx, "Save");
        finish(&mut app);
        let mut closed_cmd = false;
        for _ in 0..4 {
            let out = frame(&mut app, &ctx);
            finish(&mut app);
            if out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Close))
            {
                closed_cmd = true;
                break;
            }
        }
        assert!(
            app.allow_close,
            "app must close after every dirty model is saved"
        );
        assert!(closed_cmd, "Close viewport command must be emitted");
        assert!(
            saved_b.exists(),
            "untitled_b must be written to chosen Save As path"
        );
        assert!(app.toolkits.bd.dirty_models.is_empty());
    }

    #[test]
    fn bd_fx4_quit_discard_closes_without_saving() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("keep_old.mrsim");
        let file_str = file.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('keep_old'); save_system('keep_old','{file_str}'); \
                 add_block('simulink/Sources/Constant','keep_old/UnsavedBlock');"
            ),
        );
        // Note: Block Diagram tab was never even opened, yet worker reported keep_old dirty.
        assert!(!app.toolkits.bd.open);
        assert!(app.has_dirty_block_models());

        let before = std::fs::read_to_string(&file).unwrap();
        send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);

        let out = click_text_button(&mut app, &ctx, "Discard changes");
        assert!(app.allow_close);
        assert!(!app.pending_quit);
        assert!(
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Close))
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            before,
            "Discard must not overwrite the file on disk"
        );
    }

    #[test]
    fn bd_fx4_close_dirty_model_from_tool_asks_save_discard_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let save_path = dir.path().join("closed_saved.mrsim");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m1'); add_block('simulink/Sources/Constant','m1/C'); \
             new_system('m2'); add_block('simulink/Math Operations/Gain','m2/G'); \
             open_system('m1');",
        );

        // Request closing dirty model m1 via toolbar Close button -> opens unsaved modal.
        click_text_button(&mut app, &ctx, "Close");
        let modal_out = frame(&mut app, &ctx);
        assert_eq!(
            app.bd_close.pending.as_ref().map(|p| p.model.as_str()),
            Some("m1")
        );
        let texts = rendered_texts(&modal_out);
        assert!(texts.iter().any(|t| t == "Model: m1"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "Model: m2"), "{texts:?}");

        // Cancel keeps m1 open and dirty.
        click_text_button(&mut app, &ctx, "Cancel");
        assert!(app.bd_close.pending.is_none());
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m1"));
        assert!(app.toolkits.bd.is_dirty());

        // Close again and choose Save (untitled -> Save As -> Cancel keeps m1 open, then path saves & unloads).
        click_text_button(&mut app, &ctx, "Close");
        frame(&mut app, &ctx);
        bd_view::BdView::set_test_save_as_choice(None);
        click_text_button(&mut app, &ctx, "Save");
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m1"));
        assert!(!save_path.exists());

        bd_view::BdView::set_test_save_as_choice(Some(save_path.clone()));
        click_text_button(&mut app, &ctx, "Save");
        pump(&mut app, &ctx);
        assert!(save_path.exists(), "Save before close must write the file");
        assert!(
            !app.toolkits.bd.models.contains(&"m1".to_string())
                && !app.toolkits.bd.models.contains(&"closed_saved".to_string()),
            "model must be closed after saving: {:?}",
            app.toolkits.bd.models
        );

        // Open m2, request Close, and choose Discard changes -> unloads m2 without saving.
        command(&mut app, &ctx, "open_system('m2');");
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("m2"));
        click_text_button(&mut app, &ctx, "Close");
        frame(&mut app, &ctx);
        click_text_button(&mut app, &ctx, "Discard changes");
        pump(&mut app, &ctx);
        assert!(
            !app.toolkits.bd.models.contains(&"m2".to_string()),
            "Discard must close_system('m2', 0)"
        );
        assert!(!app.has_dirty_block_models());
    }

    #[test]
    fn bd_fxr_a_1_legacy_session_recovery_preserves_unsaved_model() {
        let ctx = egui::Context::default();
        let app = Workspace::with_context(ctx.clone(), true);
        let mut legacy_session = app.snapshot();
        let mut custom = matrust::simulation::Model::default();
        custom.nodes.push(matrust::simulation::Node {
            name: "MyUnsavedConst".into(),
            block: matrust::simulation::Block::Constant { value: 42.5 },
            inputs: vec![],
        });
        legacy_session.model = custom.clone();
        legacy_session.model_path = None;
        legacy_session.model_baseline = None;
        legacy_session.block_diagram_model = None;
        let open: matrust::session::ToolTabList =
            [matrust::session::ToolTab::Model].into_iter().collect();
        legacy_session.layout.tools = Some(matrust::session::ToolTabs {
            open,
            selected: Some(matrust::session::ToolTab::Model),
        });

        let mut restored = Workspace::with_context(ctx.clone(), true);
        restored.restore_session(legacy_session);
        // Before worker conversion completes, a checkpoint must not overwrite the legacy payload.
        let pre_snap = restored.snapshot();
        assert!(
            pre_snap.model.same_storage(&custom),
            "checkpoint before conversion must preserve legacy unsaved model payload"
        );

        pump(&mut restored, &ctx);
        let d = restored
            .toolkits
            .bd
            .diagram
            .as_ref()
            .expect("legacy unsaved model must be converted into the Registry");
        let c = d
            .block_index("MyUnsavedConst")
            .expect("converted diagram must contain MyUnsavedConst");
        assert_eq!(d.blocks[c].param("Value"), Some("42.5"));
        assert!(
            restored.toolkits.bd.is_dirty(),
            "recovered unsaved legacy model must stay dirty"
        );
        assert!(restored.has_dirty_block_models());
    }

    #[test]
    fn bd_fxr_a_2_first_save_uses_picker_instead_of_overwriting_untitled() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("untitled.mrsim");
        let sentinel = "SENTINEL_UNOPENED_FILE";
        std::fs::write(&existing, sentinel).unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.change_folder(dir.path().to_path_buf());
        frame(&mut app, &ctx);
        let dir_str = dir.path().to_string_lossy().replace('\\', "/");
        command(&mut app, &ctx, &format!("cd('{dir_str}');"));

        app.bd_new_model();
        pump(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "add_block('simulink/Sources/Constant','untitled/C','Value','5');",
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("untitled"));
        assert!(app.toolkits.bd.is_dirty());

        // Cancel Save As picker on first Ctrl+S -> must NOT overwrite untitled.mrsim.
        bd_view::BdView::set_test_save_as_choice(None);
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        pump(&mut app, &ctx);
        assert_eq!(
            std::fs::read_to_string(&existing).unwrap(),
            sentinel,
            "first Ctrl+S on untitled model must not overwrite unopened untitled.mrsim"
        );
        assert!(
            app.toolkits.bd.is_dirty(),
            "cancelling first Save picker must leave model dirty"
        );

        // Choosing a new file in the picker saves there without touching untitled.mrsim.
        let chosen = dir.path().join("chosen_model.mrsim");
        bd_view::BdView::set_test_save_as_choice(Some(chosen.clone()));
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        pump(&mut app, &ctx);
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), sentinel);
        assert!(chosen.is_file(), "Save As choice must be written");
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("chosen_model"));
    }

    #[test]
    fn bd_fxr_a_3_existing_model_save_detects_disk_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared_m.mrsim");
        let path_str = path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('shared_m'); \
                 add_block('simulink/Sources/Constant','shared_m/C','Value','1'); \
                 save_system('shared_m','{path_str}'); \
                 open_system('shared_m');"
            ),
        );
        assert!(!app.toolkits.bd.is_dirty());

        // Local edit in instance 1.
        command(&mut app, &ctx, "set_param('shared_m/C','Value','2');");
        assert!(app.toolkits.bd.is_dirty());

        // Another instance writes a newer revision to the same file on disk.
        let disk_before = std::fs::read_to_string(&path).unwrap();
        let disk_external = disk_before.replace("[\"Value\", \"1\"]", "[\"Value\", \"99\"]");
        assert_ne!(disk_before, disk_external);
        std::fs::write(&path, &disk_external).unwrap();

        // Ctrl+S must detect the disk conflict and NOT silently overwrite the newer file.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        pump(&mut app, &ctx);
        let disk_after = std::fs::read_to_string(&path).unwrap();
        assert!(
            disk_after.contains("[\"Value\", \"99\"]"),
            "Save must not silently overwrite a newer disk revision: {disk_after}"
        );
        assert!(
            app.toolkits.bd.is_dirty(),
            "model must remain dirty when Save hits a disk conflict"
        );
    }

    #[test]
    fn bd_fxr_a_4_close_rechecks_dirty_after_queued_edit_and_paused_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run_clean.mrsim");
        let path_str = path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('run_clean'); \
                 add_block('simulink/Sources/Clock','run_clean/Clock','Position',[40 80 100 120]); \
                 add_block('simulink/Sinks/Scope','run_clean/Scope','Position',[220 80 280 120]); \
                 add_line('run_clean','Clock/1','Scope/1'); \
                 set_param('run_clean','Solver','ode1','FixedStep','1e-3','StopTime','2000'); \
                 save_system('run_clean','{path_str}'); \
                 open_system('run_clean');"
            ),
        );
        assert!(!app.toolkits.bd.is_dirty());

        // Run and pause the clean saved model.
        assert!(app.toolkits.bd.request_run());
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(&mut app, &ctx);
            if app.toolkits.bd.run.status_text() == "running"
                && app.toolkits.bd.run.sim_time() > 0.0
            {
                break;
            }
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "running");
        app.toolkits.bd.request_pause_or_continue();
        let until = Instant::now() + Duration::from_secs(10);
        while app.toolkits.bd.run.status_text() != "paused" && Instant::now() < until {
            frame(&mut app, &ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "paused");
        assert!(app.busy);

        // Queue a move edit while paused, then click Close (sees stale clean snapshot).
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let scope_idx = d.block_index("Scope").unwrap();
        app.toolkits
            .bd
            .queue_edit(bd_edit::plan_move(&d, &[(scope_idx, [256., 96., 316., 136.])]).unwrap());
        app.bd_request_close_model();

        // Stop the run; worker commits the queued move and must ask before closing, not discard it.
        app.toolkits.bd.request_stop();
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(&mut app, &ctx);
            finish(&mut app);
            if !app.busy
                && app.toolkits.bd.diagram.as_ref().is_some_and(|d| d.dirty)
                && app.bd_close.pending.is_some()
            {
                break;
            }
            if !app.busy && !app.toolkits.bd.models.contains(&"run_clean".to_string()) {
                break;
            }
        }
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.models.contains(&"run_clean".to_string()),
            "Close must not silently discard a queued edit made while paused"
        );
        assert_eq!(
            app.bd_close.pending.as_ref().map(|p| p.model.as_str()),
            Some("run_clean"),
            "Close must prompt for unsaved changes after rechecking dirty state on the worker"
        );
        let d_after = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d_after.blocks[d_after.block_index("Scope").unwrap()].position,
            [256., 96., 316., 136.]
        );
    }

    #[test]
    fn bd_fxr_a_5_failed_save_as_preserves_model_name_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let orig_path = dir.path().join("orig_m.mrsim");
        let orig_str = orig_path.to_string_lossy().replace('\\', "/");
        let missing_dir = dir.path().join("does_not_exist");
        let bad_target = missing_dir.join("renamed_m.mrsim");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('orig_m'); \
                 add_block('simulink/Sources/Constant','orig_m/C','Value','1'); \
                 save_system('orig_m','{orig_str}'); \
                 set_param('orig_m/C','Value','2'); \
                 open_system('orig_m');"
            ),
        );
        assert!(app.toolkits.bd.is_dirty());

        // Attempt Save As to a failing path under a new basename.
        assert!(app.toolkits.bd.request_save_as(Some(bad_target)));
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.error.is_some(),
            "Save As to missing directory must report an error"
        );

        // Refresh snapshot from engine: model must still be named 'orig_m' with original path.
        app.toolkits.bd.refresh();
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.bd.models,
            vec!["orig_m".to_string()],
            "failed Save As must not rename the in-memory model"
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("orig_m"));
        assert_eq!(
            app.toolkits
                .bd
                .diagram
                .as_ref()
                .and_then(|d| d.file.as_deref()),
            Some(orig_path.as_path())
        );

        // Subsequent Save to original path must succeed.
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.error.is_none(),
            "subsequent Save after failed Save As must succeed: {:?}",
            app.toolkits.bd.error
        );
        assert!(!app.toolkits.bd.is_dirty());
        assert!(
            std::fs::read_to_string(&orig_path)
                .unwrap()
                .contains("[\"Value\", \"2\"]")
        );
    }

    #[test]
    fn bd_fxr_a_1_legacy_session_recovery_preserves_path_and_dirty_state() {
        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("legacy_plant.mrsim");
        let base = matrust::simulation::Model::default();
        std::fs::write(&legacy_path, serde_json::to_string_pretty(&base).unwrap()).unwrap();
        let mut edited = base.clone();
        edited.nodes.push(matrust::simulation::Node {
            name: "RecoveredGain".into(),
            block: matrust::simulation::Block::Gain { gain: 7.5 },
            inputs: vec![0],
        });

        let ctx = egui::Context::default();
        let app = Workspace::with_context(ctx.clone(), true);
        let mut legacy_session = app.snapshot();
        legacy_session.model = edited;
        legacy_session.model_path = Some(legacy_path.clone());
        legacy_session.model_baseline = Some(base);
        legacy_session.block_diagram_model = None;

        let mut restored = Workspace::with_context(ctx.clone(), true);
        restored.restore_session(legacy_session);
        pump(&mut restored, &ctx);

        let d = restored
            .toolkits
            .bd
            .diagram
            .as_ref()
            .expect("path-backed legacy model must be restored");
        assert_eq!(d.name, "legacy_plant");
        assert_eq!(d.file.as_deref(), Some(legacy_path.as_path()));
        assert!(d.dirty, "edited legacy model must preserve dirty state");
        let g = d
            .block_index("RecoveredGain")
            .expect("edited block must survive migration");
        assert_eq!(d.blocks[g].param("Gain"), Some("7.5"));
    }

    #[test]
    fn bd_fxr_a_3_conflict_reload_overwrite_save_as_and_quit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conflict_m.mrsim");
        let path_str = path.to_string_lossy().replace('\\', "/");
        let save_as_path = dir.path().join("conflict_copy.mrsim");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('conflict_m'); \
                 add_block('simulink/Sources/Constant','conflict_m/C','Value','1'); \
                 save_system('conflict_m','{path_str}'); \
                 open_system('conflict_m');"
            ),
        );

        let write_external = |from: &str, to: &str| {
            let text = std::fs::read_to_string(&path).unwrap();
            let updated = text.replace(from, to);
            assert_ne!(text, updated);
            std::fs::write(&path, updated).unwrap();
        };

        // 1. Cancel keeps model dirty and preserves disk file.
        command(&mut app, &ctx, "set_param('conflict_m/C','Value','2');");
        write_external("[\"Value\", \"1\"]", "[\"Value\", \"50\"]");
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());
        click_text_button(&mut app, &ctx, "Cancel");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(app.toolkits.bd.is_dirty());
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[\"Value\", \"50\"]")
        );

        // 2. Reload replaces local edits with newer disk revision.
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());
        click_text_button(&mut app, &ctx, "Reload");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(!app.toolkits.bd.is_dirty());
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("C").unwrap()].param("Value"),
            Some("50")
        );

        // 3. Overwrite replaces the newer disk revision when explicitly chosen.
        command(&mut app, &ctx, "set_param('conflict_m/C','Value','3');");
        write_external("[\"Value\", \"50\"]", "[\"Value\", \"60\"]");
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());
        click_text_button(&mut app, &ctx, "Overwrite");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(!app.toolkits.bd.is_dirty());
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[\"Value\", \"3\"]")
        );

        // 4. Quit Save hits disk conflict -> opens conflict modal, keeps app open, Save As writes copy.
        command(&mut app, &ctx, "set_param('conflict_m/C','Value','4');");
        write_external("[\"Value\", \"3\"]", "[\"Value\", \"70\"]");
        send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);
        click_text_button(&mut app, &ctx, "Save");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());
        assert!(!app.allow_close);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[\"Value\", \"70\"]")
        );

        bd_view::BdView::set_test_save_as_choice(Some(save_as_path.clone()));
        click_text_button(&mut app, &ctx, "Save As");
        pump(&mut app, &ctx);
        assert!(save_as_path.is_file());
        assert!(
            std::fs::read_to_string(&save_as_path)
                .unwrap()
                .contains("[\"Value\", \"4\"]")
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[\"Value\", \"70\"]"),
            "Save As on conflict must preserve the original disk file"
        );
    }

    #[test]
    fn bd_fxr_a_17_switching_models_preserves_paused_run_controls() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('run_a'); \
             add_block('simulink/Sources/Clock','run_a/Clock','Position',[40 80 100 120]); \
             add_block('simulink/Sinks/Scope','run_a/Scope','Position',[220 80 280 120]); \
             add_line('run_a','Clock/1','Scope/1'); \
             set_param('run_a','Solver','ode1','FixedStep','1e-3','StopTime','2000'); \
             new_system('other_b'); \
             add_block('simulink/Sources/Constant','other_b/C'); \
             open_system('run_a');",
        );

        // Start and pause run_a.
        assert!(app.toolkits.bd.request_run());
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(&mut app, &ctx);
            if app.toolkits.bd.run.status_text() == "running"
                && app.toolkits.bd.run.sim_time() > 0.0
            {
                break;
            }
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "running");
        app.toolkits.bd.request_pause_or_continue();
        let until = Instant::now() + Duration::from_secs(10);
        while app.toolkits.bd.run.status_text() != "paused" && Instant::now() < until {
            frame(&mut app, &ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "paused");

        // Switch to other_b, then switch back to run_a.
        app.toolkits.bd.show_model("other_b");
        let b_out = frame(&mut app, &ctx);
        let b_texts = rendered_texts(&b_out);
        assert!(
            b_texts
                .iter()
                .any(|t| t.contains("run_a") && t.contains("paused")),
            "banner must keep paused run_a visible while viewing other_b: {b_texts:?}"
        );

        app.toolkits.bd.show_model("run_a");
        frame(&mut app, &ctx);
        assert!(
            app.toolkits.bd.run.live().is_some(),
            "switching back to run_a must reacquire its Live handle"
        );
        assert_eq!(app.toolkits.bd.run.status_text(), "paused");

        // Graceful Stop works via the restored Live handle.
        app.toolkits.bd.request_stop();
        let until = Instant::now() + Duration::from_secs(30);
        while app.busy && Instant::now() < until {
            frame(&mut app, &ctx);
            std::thread::yield_now();
        }
        pump(&mut app, &ctx);
        assert!(!app.busy);
        assert_eq!(app.toolkits.bd.run.status_text(), "stopped");
    }

    #[test]
    fn bd_fxr_a_23_file_menu_and_ctrl_w_target_active_block_diagram() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.documents[0].text = "x = 1;\n".into();
        app.documents[0].changed();
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('menu_m'); add_block('simulink/Sources/Constant','menu_m/C'); open_system('menu_m');",
        );
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert!(app.toolkits.bd.is_dirty());

        // File menu must offer Save model / Save model as… and Close model when Block Diagram is active.
        click_text_button(&mut app, &ctx, "Menu");
        click_text_button(&mut app, &ctx, "File");
        let menu_out = frame(&mut app, &ctx);
        let menu_texts = rendered_texts(&menu_out);
        assert!(
            menu_texts.iter().any(|t| t == "Save model"),
            "File menu must offer Save model when Block Diagram is active: {menu_texts:?}"
        );
        assert!(
            menu_texts.iter().any(|t| t == "Save model as…"),
            "File menu must offer Save model as… when Block Diagram is active: {menu_texts:?}"
        );
        assert!(
            menu_texts.iter().any(|t| t == "Close model"),
            "File menu must offer Close model when Block Diagram is active: {menu_texts:?}"
        );

        // Close the File menu popup before sending Ctrl+W.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame(&mut app, &ctx);

        // Press Ctrl+W -> must target menu_m (opening its close prompt), NOT the open script.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        frame(&mut app, &ctx);
        assert!(
            app.pending_close.is_none(),
            "Ctrl+W in Block Diagram must not target the editor script"
        );
        assert_eq!(app.documents.len(), 1);
        assert_eq!(
            app.bd_close.pending.as_ref().map(|p| p.model.as_str()),
            Some("menu_m"),
            "Ctrl+W must target the visible Block Diagram model"
        );
    }

    #[test]
    fn bd_fxr_a_24_saved_model_reopens_on_session_restart() {
        let dir = tempfile::tempdir().unwrap();
        let save_path = dir.path().join("reopen_m.mrsim");
        let save_str = save_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('reopen_m'); \
                 add_block('simulink/Sources/Constant','reopen_m/SavedConst','Value','11'); \
                 save_system('reopen_m','{save_str}'); \
                 open_system('reopen_m');"
            ),
        );

        let saved = app.snapshot();
        let json = serde_json::to_string(&saved).expect("session serializes");
        let mut loaded: matrust::session::Session =
            serde_json::from_str(&json).expect("session deserializes");
        loaded.validate().expect("session validates");
        assert_eq!(loaded.block_diagram_model.as_deref(), Some("reopen_m"));
        assert_eq!(loaded.model_path.as_deref(), Some(save_path.as_path()));

        // Fresh Workspace starts with an empty Registry; restoring must reload the saved file.
        let mut restored = Workspace::with_context(ctx.clone(), true);
        restored.restore_session(loaded);
        pump(&mut restored, &ctx);

        assert!(restored.toolkits.bd.open);
        assert_eq!(restored.toolkits.bd.model.as_deref(), Some("reopen_m"));
        let d = restored
            .toolkits
            .bd
            .diagram
            .as_ref()
            .expect("saved model must reload from disk into the fresh Registry");
        let idx = d
            .block_index("SavedConst")
            .expect("reloaded diagram must contain SavedConst");
        assert_eq!(d.blocks[idx].param("Value"), Some("11"));
        assert_eq!(d.file.as_deref(), Some(save_path.as_path()));
    }

    #[test]
    fn bd_fxr_a_25_late_model_open_does_not_steal_tab_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("late_open.mrsim");
        let path_str = path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            &format!(
                "new_system('late_open'); \
                 add_block('simulink/Sources/Constant','late_open/C'); \
                 save_system('late_open','{path_str}'); \
                 close_system('late_open', 0);"
            ),
        );
        app.toolkits.open_tool(toolkits::Tool::Designer);
        app.select_tool_tab(toolkits::Tool::Designer);
        frame(&mut app, &ctx);

        // Start opening the model asynchronously, then switch to the script document before reply.
        app.bd_open_file(path, true);
        assert!(app.busy);
        app.toolkits.deselect_tool();
        app.document_save.activate(document_save::Pane::Script);

        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.open,
            "Block Diagram tab still opens in the background"
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("late_open"));
        assert!(app.toolkits.bd.diagram.is_some());
        assert_eq!(
            app.toolkits.selected_tool(),
            None,
            "late model-open reply must not steal tab selection after user switched away"
        );
    }

    #[test]
    fn bd_u1_m1_unsaved_close_modal_shows_in_bd_window_not_main() {
        use std::{cell::RefCell, rc::Rc};

        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let apps_texts: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let apps_texts_cb = apps_texts.clone();
        let next_apps_click: Rc<RefCell<Option<egui::Pos2>>> = Rc::new(RefCell::new(None));
        let next_apps_click_cb = next_apps_click.clone();
        let apps_discard_pos: Rc<RefCell<Option<egui::Pos2>>> = Rc::new(RefCell::new(None));
        let apps_discard_pos_cb = apps_discard_pos.clone();

        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let mut events = Vec::new();
            if let Some(pos) = next_apps_click_cb.borrow_mut().take() {
                events.push(egui::Event::PointerMoved(pos));
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut input = egui::RawInput {
                viewport_id: viewport.ids.this,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960., 700.),
                )),
                events,
                ..Default::default()
            };
            input.viewports.entry(viewport.ids.this).or_default().parent =
                Some(egui::ViewportId::ROOT);
            let out = crate::headless::run(ctx, input, |ui| (viewport.viewport_ui_cb)(ui));
            if viewport.ids.this == app_window::apps_viewport() {
                let mut texts = Vec::new();
                let mut discard_pos = None;
                for s in &out.shapes {
                    if let egui::Shape::Text(t) = &s.shape {
                        let txt = t.galley.text().to_string();
                        if txt == "Discard changes" {
                            discard_pos = Some(t.visual_bounding_rect().center());
                        }
                        texts.push(txt);
                    }
                }
                *apps_texts_cb.borrow_mut() = texts;
                *apps_discard_pos_cb.borrow_mut() = discard_pos;
            }
        });

        let mut app = Workspace::with_context(ctx.clone(), true);
        app.layout.window_layout = Some(matrust::session::WindowLayout::Separate);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('dirty_sep'); \
             add_block('simulink/Sources/Constant','dirty_sep/C','Position',[40 80 100 120]); \
             open_system('dirty_sep');",
        );
        assert!(app.toolkits.bd.is_dirty());
        assert!(app.bd_modal_in_apps_window());

        // Trigger Close from Block Diagram toolbar -> unsaved modal must appear
        // inside the Block Diagram (Apps) window, NOT in the main (ROOT) window.
        app.toolkits.bd.request_close_model();
        let root_out = frame(&mut app, &ctx);
        let root_out = if app.bd_close.pending.is_some() {
            frame(&mut app, &ctx)
        } else {
            root_out
        };
        assert_eq!(
            app.bd_close.pending.as_ref().map(|p| p.model.as_str()),
            Some("dirty_sep")
        );
        let root_texts: Vec<String> = root_out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        let bd_texts = apps_texts.borrow().clone();
        assert!(
            bd_texts.iter().any(|t| t == "Unsaved work")
                && bd_texts
                    .iter()
                    .any(|t| t.contains("Save changes before closing?"))
                && bd_texts.iter().any(|t| t == "Discard changes"),
            "Unsaved work modal must render inside the Block Diagram window: {bd_texts:?}"
        );
        assert!(
            !root_texts.iter().any(|t| t == "Unsaved work"),
            "Unsaved work modal must NOT render in the hidden main window: {root_texts:?}"
        );

        // Clicking Discard changes inside the Block Diagram window closes the model.
        let discard_pos = (*apps_discard_pos.borrow()).expect("Discard changes button rect");
        *next_apps_click.borrow_mut() = Some(discard_pos);
        frame(&mut app, &ctx);
        pump(&mut app, &ctx);
        assert!(app.bd_close.pending.is_none());
        assert!(
            !app.toolkits.bd.models.iter().any(|m| m == "dirty_sep"),
            "dirty_sep should close after Discard changes in BD window: {:?}",
            app.toolkits.bd.models
        );
    }

    #[test]
    fn bd_u2_s11_empty_state_has_new_model_and_six_examples() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.bd_open_tab();
        let out = frame(&mut app, &ctx);
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t == "New model"),
            "empty state must show 'New model' button: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Examples"),
            "empty state must show 'Examples' menu: {texts:?}"
        );
        assert_eq!(bd_view::DEMO_EXAMPLES.len(), 6);

        // Triggering "New model" creates an untitled empty model and shows the Library drag hint.
        app.bd_new_model();
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.model.is_some(),
            "New model must open a fresh model"
        );
        let out_new = frame(&mut app, &ctx);
        let new_texts: Vec<String> = out_new
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            new_texts
                .iter()
                .any(|t| t.contains("Drag a block from the Library")),
            "empty canvas must mention dragging from the Library: {new_texts:?}"
        );

        // Every one of the 6 examples builds and opens cleanly on the worker.
        for (idx, ex) in bd_view::DEMO_EXAMPLES.iter().enumerate() {
            app.bd_open_example(idx);
            pump(&mut app, &ctx);
            assert_eq!(
                app.toolkits.bd.model.as_deref(),
                Some(ex.model),
                "example #{idx} ({}) must open model '{}'",
                ex.title,
                ex.model
            );
            let d = app
                .toolkits
                .bd
                .diagram
                .as_ref()
                .expect("example diagram loaded");
            assert!(
                !d.blocks.is_empty(),
                "example '{}' must contain blocks",
                ex.title
            );
        }
    }

    #[test]
    fn bd_u2_s14_run_does_not_grey_main_window_and_paused_shows_in_main_status() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m_s14'); \
             add_block('simulink/Sources/Clock','m_s14/Clock','Position',[40 80 100 120]); \
             add_block('simulink/Sinks/Scope','m_s14/Scope','Position',[220 80 280 120]); \
             add_line('m_s14','Clock/1','Scope/1'); \
             set_param('m_s14','Solver','ode1','FixedStep','1e-3','StopTime','2000'); \
             open_system('m_s14');",
        );

        assert!(app.toolkits.bd.request_run());
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(&mut app, &ctx);
            if app.toolkits.bd.run.status_text() == "running"
                && app.toolkits.bd.run.sim_time() > 0.0
            {
                break;
            }
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "running");
        assert!(app.busy);
        assert!(app.bd_run_active());
        assert!(
            !app.main_busy(),
            "Block Diagram run must not mark main window UI busy/greyed out"
        );
        assert!(
            toolstrip::Action::NewScript.enabled(&app),
            "main toolbar actions must stay enabled during a Block Diagram run"
        );

        // Pause the simulation -> main status must say "Paused".
        app.toolkits.bd.request_pause_or_continue();
        let until = Instant::now() + Duration::from_secs(10);
        while app.toolkits.bd.run.status_text() != "paused" && Instant::now() < until {
            frame(&mut app, &ctx);
            std::thread::yield_now();
        }
        assert_eq!(app.toolkits.bd.run.status_text(), "paused");
        let paused_out = frame(&mut app, &ctx);
        assert!(app.bd_run_paused());
        assert_eq!(app.status, "Paused");
        let paused_texts: Vec<String> = paused_out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            paused_texts.iter().any(|t| t == "Paused"),
            "main status bar must display 'Paused' while BD simulation is paused: {paused_texts:?}"
        );

        // Stop cleanly so worker finishes before test drops.
        app.toolkits.bd.request_stop();
        let until = Instant::now() + Duration::from_secs(30);
        while app.busy && Instant::now() < until {
            frame(&mut app, &ctx);
            finish(&mut app);
            std::thread::yield_now();
        }
        assert!(!app.busy);
    }

    fn assert_slx_opc_valid(path: &std::path::Path) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let script = root.join("tool/slx-opc-check.py");
        let python = if cfg!(windows) { "python" } else { "python3" };
        let output = std::process::Command::new(python)
            .arg(&script)
            .arg(path)
            .output()
            .unwrap_or_else(|e| panic!("failed to run {}: {e}", script.display()));
        assert!(
            output.status.success(),
            "slx-opc-check.py failed for {}:\nstdout: {}\nstderr: {}",
            path.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn engine_numeric(engine: &matrust::Engine, name: &str) -> Vec<f64> {
        match engine.array(name) {
            Some(matrust::Array::Numeric(m)) => m.data().to_vec(),
            other => panic!("expected numeric '{name}', got {other:?}"),
        }
    }

    fn engine_param_text(engine: &mut matrust::Engine, block: &str, param: &str) -> String {
        engine
            .execute(&format!(
                "v__ = get_param({}, {});",
                bd_edit::matlab_char(block),
                bd_edit::matlab_char(param)
            ))
            .unwrap();
        match engine.array("v__") {
            Some(matrust::Array::Character(c)) => c.to_string().trim_matches('\'').to_string(),
            other => panic!("expected char param '{param}' on '{block}', got {other:?}"),
        }
    }

    fn set_param_edit(
        model: &str,
        block: &str,
        param: &str,
        old: &str,
        new: &str,
    ) -> bd_edit::EditPlan {
        let target = format!("{model}/{block}");
        bd_edit::EditPlan {
            model: model.to_string(),
            forward: vec![format!(
                "set_param({}, {}, {});",
                bd_edit::matlab_char(&target),
                bd_edit::matlab_char(param),
                bd_edit::matlab_char(new),
            )],
            undo: vec![format!(
                "set_param({}, {}, {});",
                bd_edit::matlab_char(&target),
                bd_edit::matlab_char(param),
                bd_edit::matlab_char(old),
            )],
            label: "Block Parameters".into(),
            is_save: false,
            select_added: None,
        }
    }

    fn run_bd_live_to_completion(app: &mut Workspace, ctx: &egui::Context) {
        assert!(app.toolkits.bd.request_run(), "request_run must start");
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            frame(app, ctx);
            finish(app);
            if !app.busy && !app.toolkits.bd.has_active_run() {
                break;
            }
            std::thread::yield_now();
        }
        assert!(!app.busy, "simulation should complete: {}", app.status);
        assert!(
            !app.toolkits.bd.has_active_run(),
            "active run should finish cleanly"
        );
        assert!(
            app.toolkits.bd.error.is_none(),
            "unexpected run error: {:?}",
            app.toolkits.bd.error
        );
    }

    #[test]
    fn bd_s4j_save_as_picker_offers_slx_and_mrsim_filters() {
        let (untitled_filters, untitled_ext) = bd_view::save_as_filters_for(None);
        assert_eq!(untitled_ext, "mrsim");
        assert_eq!(
            untitled_filters,
            &[
                ("Models (.mrsim, .slx)", &["mrsim", "slx"][..]),
                ("MatRust Model (.mrsim)", &["mrsim"][..]),
                ("Simulink Model (.slx)", &["slx"][..]),
            ]
        );

        let (mrsim_filters, mrsim_ext) =
            bd_view::save_as_filters_for(Some(std::path::Path::new("dir/plant.mrsim")));
        assert_eq!(mrsim_ext, "mrsim");
        assert_eq!(mrsim_filters, untitled_filters);

        let (slx_filters, slx_ext) =
            bd_view::save_as_filters_for(Some(std::path::Path::new("dir/plant.slx")));
        assert_eq!(slx_ext, "slx");
        assert_eq!(
            slx_filters,
            &[
                ("Models (.slx, .mrsim)", &["slx", "mrsim"][..]),
                ("Simulink Model (.slx)", &["slx"][..]),
                ("MatRust Model (.mrsim)", &["mrsim"][..]),
            ]
        );

        let (_, upper_ext) =
            bd_view::save_as_filters_for(Some(std::path::Path::new("dir/PLANT.SLX")));
        assert_eq!(upper_ext, "slx");

        let model_filters = open_files::PickerKind::Model.filters();
        assert_eq!(
            model_filters,
            &[
                ("Block Diagram Models", &["slx", "mrsim", "mdl"][..]),
                ("Simulink Models", &["slx", "mdl"][..]),
                ("MatRust Models", &["mrsim"][..]),
            ]
        );
        let supported = open_files::PickerKind::Supported.filters()[0].1;
        assert!(supported.contains(&"mrsim"));
        assert!(supported.contains(&"slx"));
        assert!(supported.contains(&"mdl"));
    }

    #[test]
    fn bd_s4j_toolbar_open_button_queues_model_picker() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m_open_btn'); \
             add_block('simulink/Sources/Constant','m_open_btn/C','Position',[40 80 100 120]); \
             open_system('m_open_btn');",
        );
        app.root_open.picker = Some(|_, _| None);
        frame(&mut app, &ctx);

        click_text_button(&mut app, &ctx, "Open\u{2026}");
        assert_eq!(
            app.root_open.calls,
            vec![open_files::PickerKind::Model],
            "clicking Open… in Block Diagram toolbar must queue PickerKind::Model"
        );
    }

    #[test]
    fn bd_s4j_save_as_slx_from_desktop_passes_opc_check_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("plant.slx");
        let slx_str = slx_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        // Continuous integrator model: dx/dt = 2*3 = 6, x(0) = 0 -> x(t) = 6*t on [0, 2].
        command(
            &mut app,
            &ctx,
            "new_system('cont_src'); \
             add_block('simulink/Sources/Constant','cont_src/C','Value','2','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','cont_src/G','Gain','3','Position',[140 80 180 120]); \
             add_block('simulink/Continuous/Integrator','cont_src/I','Position',[240 80 280 120]); \
             add_block('simulink/Sinks/Scope','cont_src/S','Position',[340 80 380 120]); \
             add_block('simulink/Sinks/Out1','cont_src/Out1','Position',[340 160 380 180]); \
             add_line('cont_src','C/1','G/1'); \
             add_line('cont_src','G/1','I/1'); \
             add_line('cont_src','I/1','S/1'); \
             add_line('cont_src','I/1','Out1/1'); \
             set_param('cont_src','Solver','ode45','StopTime','2','SaveFormat','Array'); \
             open_system('cont_src');",
        );

        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);
        assert!(slx_path.is_file(), "Save As must create plant.slx");
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("plant"));
        assert_slx_opc_valid(&slx_path);

        // Close and reopen via bd_open_file, then run live in desktop.
        command(&mut app, &ctx, "close_system('plant', 0);");
        assert!(app.toolkits.bd.diagram.is_none());
        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("plant"));
        assert_eq!(app.status, "Opened SLX model 'plant'");
        assert!(!app.toolkits.bd.is_dirty());
        let d = app.toolkits.bd.diagram.as_ref().expect("reopened SLX");
        assert!(
            d.file
                .as_deref()
                .is_some_and(|p| matrust::document::same_path(p, &slx_path))
        );

        run_bd_live_to_completion(&mut app, &ctx);
        let live_traces = app
            .toolkits
            .bd
            .run
            .visible_live()
            .expect("live traces after desktop run")
            .snapshot();
        let scope = live_traces
            .iter()
            .find(|t| t.kind == "Scope" && t.name == "plant/S")
            .expect("plant/S live scope trace");
        assert!(!scope.values.is_empty());

        // Compare against headless `sim` on the saved `.slx` file.
        let mut engine = matrust::Engine::default();
        engine
            .execute(&format!(
                "load_system('{slx_str}'); out = sim('plant'); y_ref = double(out.yout);"
            ))
            .unwrap();
        let y_ref = engine_numeric(&engine, "y_ref");
        assert_eq!(scope.values.len(), y_ref.len());
        for (k, (&got, &want)) in scope.values.iter().zip(&y_ref).enumerate() {
            assert!(
                (got - want).abs() <= 1e-9 * (1.0 + want.abs()),
                "sample {k}: desktop {got} vs headless {want}"
            );
        }
        assert!(
            (scope.values.back().copied().unwrap() - 12.0).abs() <= 1e-6,
            "analytic x(2) = 6*2 = 12, got {:?}",
            scope.values.back()
        );
    }

    #[test]
    fn bd_s4j_edit_slx_and_ctrl_s_saves_back_to_slx() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("plant_edit.slx");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('plant_edit'); \
             add_block('simulink/Sources/Constant','plant_edit/C','Value','2','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','plant_edit/G','Gain','3','Position',[140 80 180 120]); \
             add_block('simulink/Sinks/Scope','plant_edit/S','Position',[240 80 280 120]); \
             add_line('plant_edit','C/1','G/1'); \
             add_line('plant_edit','G/1','S/1'); \
             open_system('plant_edit');",
        );
        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);
        command(&mut app, &ctx, "close_system('plant_edit', 0);");

        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram"
        );

        // Edit Gain via desktop edit job -> dirty '*' appears.
        app.toolkits
            .bd
            .queue_edit(set_param_edit("plant_edit", "G", "Gain", "3", "7"));
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.is_dirty());
        assert!(
            app.toolkits
                .tab_label(toolkits::Tool::BlockDiagram)
                .ends_with('*'),
            "dirty SLX model must show '*' on tab label"
        );

        // Press Ctrl+S -> saves back to plant_edit.slx cleanly.
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        pump(&mut app, &ctx);
        assert!(!app.toolkits.bd.is_dirty());
        assert_eq!(
            app.toolkits.tab_label(toolkits::Tool::BlockDiagram),
            "Block Diagram"
        );
        assert_slx_opc_valid(&slx_path);

        // Reopen and verify updated Gain persisted in .slx.
        command(&mut app, &ctx, "close_system('plant_edit', 0);");
        app.bd_open_file(slx_path, true);
        pump(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("G").unwrap()].param("Gain"),
            Some("7")
        );
    }

    #[test]
    fn bd_s4j_slx_external_edit_conflict_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("conflict_slx.slx");
        let slx_str = slx_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('conflict_slx'); \
             add_block('simulink/Sources/Constant','conflict_slx/C','Value','1','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','conflict_slx/G','Gain','3','Position',[140 80 180 120]); \
             add_line('conflict_slx','C/1','G/1'); \
             open_system('conflict_slx');",
        );
        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);
        command(&mut app, &ctx, "close_system('conflict_slx', 0);");

        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert!(!app.toolkits.bd.is_dirty());

        // Externally modify conflict_slx.slx on disk (Gain = 11).
        let mut ext = matrust::Engine::default();
        ext.execute(&format!(
            "load_system('{slx_str}'); set_param('conflict_slx/G','Gain','11'); save_system('conflict_slx','{slx_str}');"
        ))
        .unwrap();

        // Edit locally (Gain = 5) and press Ctrl+S -> conflict modal appears.
        app.toolkits
            .bd
            .queue_edit(set_param_edit("conflict_slx", "G", "Gain", "3", "5"));
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.is_dirty());
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        pump(&mut app, &ctx);
        assert!(
            app.bd_close.conflict.is_some(),
            "external .slx change must open conflict modal"
        );

        // Click Reload -> reloads binary .slx cleanly without UTF-8 errors.
        click_text_button(&mut app, &ctx, "Reload");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(
            app.toolkits.bd.error.is_none(),
            "SLX reload must not fail: {:?}",
            app.toolkits.bd.error
        );
        assert!(!app.toolkits.bd.is_dirty());
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("G").unwrap()].param("Gain"),
            Some("11"),
            "Reload must load external .slx parameter value"
        );
    }

    #[test]
    fn bd_s4j_slx_external_edit_conflict_overwrite_and_save_as() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("conflict_ow.slx");
        let slx_str = slx_path.to_string_lossy().replace('\\', "/");
        let copy_slx = dir.path().join("conflict_copy.slx");
        let copy_str = copy_slx.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('conflict_ow'); \
             add_block('simulink/Sources/Constant','conflict_ow/C','Value','1'); \
             add_block('simulink/Math Operations/Gain','conflict_ow/G','Gain','3'); \
             add_line('conflict_ow','C/1','G/1'); \
             open_system('conflict_ow');",
        );
        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);

        // Part 1: External edit (Gain = 11) + local edit (Gain = 5) -> Save As copy.slx preserves external file.
        let mut ext = matrust::Engine::default();
        ext.execute(&format!(
            "load_system('{slx_str}'); set_param('conflict_ow/G','Gain','11'); save_system('conflict_ow','{slx_str}');"
        ))
        .unwrap();
        app.toolkits
            .bd
            .queue_edit(set_param_edit("conflict_ow", "G", "Gain", "3", "5"));
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());

        bd_view::BdView::set_test_save_as_choice(Some(copy_slx.clone()));
        click_text_button(&mut app, &ctx, "Save As");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(!app.toolkits.bd.is_dirty());
        assert!(copy_slx.is_file());
        assert_slx_opc_valid(&copy_slx);

        let mut check = matrust::Engine::default();
        check
            .execute(&format!(
                "load_system('{slx_str}'); load_system('{copy_str}');"
            ))
            .unwrap();
        assert_eq!(engine_param_text(&mut check, "conflict_ow/G", "Gain"), "11");
        assert_eq!(
            engine_param_text(&mut check, "conflict_copy/G", "Gain"),
            "5"
        );

        // Part 2: Reopen original, external edit (Gain = 13) + local edit (Gain = 17) -> Overwrite writes local edit.
        command(&mut app, &ctx, "close_system('conflict_copy', 0);");
        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        let mut ext2 = matrust::Engine::default();
        ext2.execute(&format!(
            "load_system('{slx_str}'); set_param('conflict_ow/G','Gain','13'); save_system('conflict_ow','{slx_str}');"
        ))
        .unwrap();
        app.toolkits
            .bd
            .queue_edit(set_param_edit("conflict_ow", "G", "Gain", "11", "17"));
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.request_save());
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_some());

        click_text_button(&mut app, &ctx, "Overwrite");
        pump(&mut app, &ctx);
        assert!(app.bd_close.conflict.is_none());
        assert!(!app.toolkits.bd.is_dirty());
        assert_slx_opc_valid(&slx_path);

        let mut check2 = matrust::Engine::default();
        check2
            .execute(&format!("load_system('{slx_str}');"))
            .unwrap();
        assert_eq!(
            engine_param_text(&mut check2, "conflict_ow/G", "Gain"),
            "17"
        );
    }

    #[test]
    fn bd_s4j_open_slx_with_subsystem_and_navigate_inside() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("sub_demo.slx");
        let slx_str = slx_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // Build Demo 6 (Enabled Subsystem), Save As sub_demo.slx, close, and reopen from .slx.
        app.bd_open_example(5);
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.bd.model.as_deref(),
            Some("demo6_enabled_subsystem")
        );
        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);
        assert_slx_opc_valid(&slx_path);
        command(&mut app, &ctx, "close_system('sub_demo', 0);");

        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("sub_demo"));
        assert_eq!(app.toolkits.bd.crumbs(), vec!["sub_demo"]);

        // Double-click the Enabled Subsystem block on canvas to navigate inside via breadcrumb.
        frame(&mut app, &ctx);
        frame(&mut app, &ctx);
        let d = app.toolkits.bd.diagram.clone().unwrap();
        let sub_idx = d.block_index("Sub").expect("Sub block at root");
        let root_blocks = bd_canvas::system_blocks(&d, "");
        let canvas = app.toolkits.bd.canvas_rect.expect("canvas_rect");
        let sub_center = bd_canvas::shown_rect(&d, &root_blocks, sub_idx).center();
        let pos = app
            .toolkits
            .bd
            .camera
            .to_screen(canvas.min, [sub_center.x as f64, sub_center.y as f64]);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame_events(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame_events(&mut app, &ctx, vec![click(true), click(false)]);
        frame_events(&mut app, &ctx, vec![click(true), click(false)]);
        assert_eq!(app.toolkits.bd.crumbs(), vec!["sub_demo", "Sub"]);

        let inner_blocks = bd_canvas::system_blocks(&d, &app.toolkits.bd.parent());
        let inner_names: Vec<&str> = inner_blocks
            .iter()
            .map(|&i| d.blocks[i].name.as_str())
            .collect();
        assert!(
            inner_names.contains(&"In1")
                && inner_names.contains(&"Enable")
                && inner_names.contains(&"Integrator")
                && inner_names.contains(&"Out1"),
            "inner blocks must be visible inside Sub: {inner_names:?}"
        );

        // Live run in desktop matches headless `sim('sub_demo')`.
        run_bd_live_to_completion(&mut app, &ctx);
        command(&mut app, &ctx, "y_desktop = double(out.yout);");
        let desktop_y = match app.variables.get("y_desktop") {
            Some(matrust::Array::Numeric(m)) => m.data().to_vec(),
            other => panic!("expected numeric y_desktop, got {other:?}"),
        };
        let mut ref_engine = matrust::Engine::default();
        ref_engine
            .execute(&format!(
                "load_system('{slx_str}'); out = sim('sub_demo'); y_ref = double(out.yout);"
            ))
            .unwrap();
        let ref_y = engine_numeric(&ref_engine, "y_ref");
        assert_eq!(desktop_y.len(), ref_y.len());
        for (k, (&got, &want)) in desktop_y.iter().zip(&ref_y).enumerate() {
            assert!(
                (got - want).abs() <= 1e-9 * (1.0 + want.abs()),
                "sample {k}: desktop {got} vs headless {want}"
            );
        }
    }

    #[test]
    fn bd_s4j_open_mdl_via_open_path_and_drag_drop_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mdl_path = dir.path().join("plant_mdl.mdl");
        let mdl_src = r#"Model {
  Name "plant_mdl"
  StartTime "0.0"
  StopTime "1.0"
  SolverType "Fixed-step"
  Solver "FixedStepDiscrete"
  FixedStep "0.25"
  System {
    Name "plant_mdl"
    Block {
      BlockType Constant
      Name "C"
      Position [40, 80, 80, 120]
      Value "4"
    }
    Block {
      BlockType Gain
      Name "G"
      Position [140, 80, 180, 120]
      Gain "2.5"
    }
    Block {
      BlockType Scope
      Name "S"
      Position [240, 80, 280, 120]
    }
    Line {
      SrcBlock "C"
      SrcPort 1
      DstBlock "G"
      DstPort 1
    }
    Line {
      SrcBlock "G"
      SrcPort 1
      DstBlock "S"
      DstPort 1
    }
  }
}
"#;
        std::fs::write(&mdl_path, mdl_src).unwrap();
        let original_mdl_bytes = std::fs::read(&mdl_path).unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // 1. Open via open_path -> unsaved model with MDL_IMPORT_STATUS.
        app.open_path(mdl_path.clone());
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.open);
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::BlockDiagram)
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("plant_mdl"));
        assert!(app.toolkits.bd.is_dirty());
        assert_eq!(app.status, bd_convert::MDL_IMPORT_STATUS);
        let d = app.toolkits.bd.diagram.as_ref().expect("MDL loaded");
        assert!(d.file.is_none(), ".mdl must open as unsaved model");
        assert_eq!(d.blocks.len(), 3);

        // Save As .slx writes valid OPC SLX and preserves original .mdl untouched.
        let out_slx = dir.path().join("from_mdl.slx");
        assert!(app.toolkits.bd.request_save_as(Some(out_slx.clone())));
        pump(&mut app, &ctx);
        assert!(out_slx.is_file());
        assert!(!app.toolkits.bd.is_dirty());
        assert_slx_opc_valid(&out_slx);
        assert_eq!(
            std::fs::read(&mdl_path).unwrap(),
            original_mdl_bytes,
            "original .mdl must remain untouched"
        );

        // 2. Drag-drop of .mdl also opens as unsaved model with MDL_IMPORT_STATUS.
        command(&mut app, &ctx, "close_system('from_mdl', 0);");
        let _ = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 800.),
                )),
                dropped_files: vec![crate::ui_tests::dropped_file(mdl_path.clone())],
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("plant_mdl"));
        assert!(app.toolkits.bd.is_dirty());
        assert_eq!(app.status, bd_convert::MDL_IMPORT_STATUS);
        assert!(app.toolkits.bd.diagram.as_ref().unwrap().file.is_none());
    }

    #[test]
    fn bd_s4j_dirty_slx_prompts_on_quit_and_saves() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("quit_plant.slx");
        let slx_str = slx_path.to_string_lossy().replace('\\', "/");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('quit_plant'); \
             add_block('simulink/Sources/Constant','quit_plant/C','Value','1'); \
             add_block('simulink/Math Operations/Gain','quit_plant/G','Gain','3'); \
             add_line('quit_plant','C/1','G/1'); \
             open_system('quit_plant');",
        );
        assert!(app.toolkits.bd.request_save_as(Some(slx_path.clone())));
        pump(&mut app, &ctx);
        command(&mut app, &ctx, "close_system('quit_plant', 0);");

        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert!(!app.toolkits.bd.is_dirty());

        // Edit Gain -> dirty; request quit -> unsaved modal lists "Model: quit_plant".
        app.toolkits
            .bd
            .queue_edit(set_param_edit("quit_plant", "G", "Gain", "3", "9"));
        pump(&mut app, &ctx);
        assert!(app.toolkits.bd.is_dirty());

        send_root_close(&mut app, &ctx);
        assert!(app.pending_quit);
        let out = frame(&mut app, &ctx);
        let texts = rendered_texts(&out);
        assert!(
            texts.iter().any(|t| t == "Model: quit_plant"),
            "unsaved quit modal must list dirty SLX model: {texts:?}"
        );

        // Clicking Save saves back to quit_plant.slx and allows close.
        click_text_button(&mut app, &ctx, "Save");
        finish(&mut app);
        pump(&mut app, &ctx);
        assert!(
            app.allow_close,
            "choosing Save must save .slx and allow close"
        );
        assert!(!app.toolkits.bd.is_dirty());
        assert_slx_opc_valid(&slx_path);

        let mut verify = matrust::Engine::default();
        verify
            .execute(&format!("load_system('{slx_str}');"))
            .unwrap();
        assert_eq!(engine_param_text(&mut verify, "quit_plant/G", "Gain"), "9");
    }

    #[test]
    fn bd_s4j_corrupt_slx_and_mdl_show_error_without_corrupting_open_model() {
        let dir = tempfile::tempdir().unwrap();
        let bad_slx = dir.path().join("corrupt.slx");
        let bad_mdl = dir.path().join("corrupt.mdl");
        std::fs::write(&bad_slx, b"not a zip archive").unwrap();
        std::fs::write(&bad_mdl, b"Model { unclosed").unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('existing_m'); \
             add_block('simulink/Sources/Constant','existing_m/C','Value','42'); \
             add_block('simulink/Sinks/Scope','existing_m/S'); \
             add_line('existing_m','C/1','S/1'); \
             open_system('existing_m');",
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("existing_m"));

        // Opening corrupt .slx reports an SLX error and leaves existing_m intact.
        app.open_path(bad_slx);
        pump(&mut app, &ctx);
        assert!(
            app.status.contains("SLX"),
            "corrupt .slx should report SLX error, got: {}",
            app.status
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("existing_m"));
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(d.blocks.len(), 2);
        assert_eq!(
            d.blocks[d.block_index("C").unwrap()].param("Value"),
            Some("42")
        );

        // Opening corrupt .mdl reports an MDL error and leaves existing_m intact.
        app.open_path(bad_mdl);
        pump(&mut app, &ctx);
        assert!(
            app.status.contains("MDL"),
            "corrupt .mdl should report MDL error, got: {}",
            app.status
        );
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("existing_m"));
        let d = app.toolkits.bd.diagram.as_ref().unwrap();
        assert_eq!(d.blocks.len(), 2);
        assert_eq!(
            d.blocks[d.block_index("C").unwrap()].param("Value"),
            Some("42")
        );
    }

    /// A model with blocks that MatRust does not have says so in the Block
    /// Diagram window, and the model shown before stays.
    #[test]
    fn a_model_with_foreign_blocks_says_so_in_the_block_diagram_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shaft.mdl");
        std::fs::write(
            &path,
            r#"Model { Name "shaft" System { Name "shaft"
                Block { BlockType Constant Name "Torque" }
                Block { BlockType Reference Name "Shaft"
                    SourceBlock "fl_lib/Mechanical/Rotational Elements/Inertia"
                    SourceType "Inertia" } } }"#,
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('before'); add_block('simulink/Sources/Constant','before/C'); \
             open_system('before');",
        );
        app.open_path(path.clone());
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("before"));
        assert_eq!(app.toolkits.bd.diagram.as_ref().unwrap().blocks.len(), 1);

        let shown = app.toolkits.bd.error.clone().expect("a message");
        let shown_path = path.display().to_string();
        assert_eq!(shown.matches(&shown_path).count(), 1, "{shown}");
        assert!(
            shown.contains("'Shaft' (Inertia) comes from Simscape."),
            "{shown}"
        );
        assert!(shown.contains("Remove this block"), "{shown}");
        // The status line of the main window keeps to one line.
        assert!(!app.status.contains('\n'), "{}", app.status);
        assert!(
            app.console
                .iter()
                .any(|entry| *entry == format!("Error: {shown}")),
            "{:?}",
            app.console
        );
        let mut painted = Vec::new();
        for clipped in &frame(&mut app, &ctx).shapes {
            collect_painted_texts(&clipped.shape, &mut painted);
        }
        assert!(
            painted
                .iter()
                .any(|text| text.contains("comes from Simscape")),
            "{painted:?}"
        );
    }

    /// The status line names the file with its ending, and says that it was
    /// saved until the model is changed.
    #[test]
    fn the_status_line_names_the_saved_file() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('drive'); add_block('simulink/Sources/Constant','drive/C'); \
             open_system('drive');",
        );
        let before = app.toolkits.bd.status();
        assert!(before.starts_with("drive ·"), "{before}");
        bd_view::BdView::set_test_save_as_choice(Some(dir.path().join("drive.slx")));
        assert!(app.bd_handle_save_shortcut(true));
        pump(&mut app, &ctx);
        let saved = app.toolkits.bd.status();
        assert!(saved.starts_with("Saved drive.slx ·"), "{saved}");
        command(&mut app, &ctx, "set_param('drive/C','Value','3');");
        let changed = app.toolkits.bd.status();
        assert!(changed.starts_with("drive.slx ·"), "{changed}");
    }

    // Review item 13 — Simulink Model Callbacks reference: desktop file opening must run
    // PreLoadFcn / PostLoadFcn (initializing workspace variables such as Gain K), and
    // clean desktop close must run CloseFcn while preserving unsaved .mdl import handling
    // and dirty-close prompts. Analytic output: Constant(2) * Gain(K=5) = 10.
    #[test]
    fn bd_fxrc_13_desktop_open_and_clean_close_run_lifecycle_callbacks() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("cb_model.slx");
        let slx_str = slx_path.to_string_lossy().replace('\'', "''");

        // Build and save an .slx model whose PreLoadFcn defines K = 5 and logs callbacks.
        let mut prep = matrust::Engine::default();
        prep.execute(&format!(
            "new_system('cb_model'); \
             add_block('simulink/Sources/Constant','cb_model/C','Value','2'); \
             add_block('simulink/Math Operations/Gain','cb_model/G','Gain','K'); \
             add_block('simulink/Sinks/Out1','cb_model/Out1'); \
             add_line('cb_model','C/1','G/1'); \
             add_line('cb_model','G/1','Out1/1'); \
             set_param('cb_model','SaveFormat','Array','FixedStep','0.5','StopTime','1', \
                'PreLoadFcn','K = 5; cb_log{{end+1}} = ''preload'';', \
                'PostLoadFcn','cb_log{{end+1}} = ''postload'';', \
                'CloseFcn','cb_log{{end+1}} = ''close'';'); \
             save_system('cb_model','{slx_str}');"
        ))
        .unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(&mut app, &ctx, "clear K; cb_log = {};");

        // Open through desktop file picker path.
        app.bd_open_file(slx_path.clone(), true);
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("cb_model"));
        assert!(!app.toolkits.bd.is_dirty());

        // Run the opened model: succeeds only if PreLoadFcn initialized K = 5.
        assert!(app.toolkits.bd.request_run());
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.error.is_none(),
            "Run after desktop open failed (PreLoadFcn skipped?): {:?}",
            app.toolkits.bd.error
        );
        command(
            &mut app,
            &ctx,
            "run_ok__ = double(isequal(out.yout', [10 10 10]) && isequal(cb_log, {'preload', 'postload'}));",
        );
        let matrust::Array::Numeric(run_ok) = app.variables["run_ok__"].clone() else {
            panic!("expected numeric run_ok__");
        };
        assert_eq!(
            run_ok.data(),
            &[1.0],
            "expected PreLoadFcn/PostLoadFcn to run and y == 10"
        );

        // Clean close through desktop path must run CloseFcn.
        app.bd_request_close_model();
        pump(&mut app, &ctx);
        assert!(
            app.toolkits.bd.model.is_none(),
            "clean model should have closed"
        );
        command(
            &mut app,
            &ctx,
            "close_ok__ = double(isequal(cb_log, {'preload', 'postload', 'close'}));",
        );
        let matrust::Array::Numeric(close_ok) = app.variables["close_ok__"].clone() else {
            panic!("expected numeric close_ok__");
        };
        assert_eq!(
            close_ok.data(),
            &[1.0],
            "clean desktop close must invoke CloseFcn"
        );

        // Dirty model close check must return Dirty WITHOUT running CloseFcn.
        let mut e_dirty = matrust::Engine::default();
        e_dirty
            .execute(
                "dirty_cb_ran = false; \
                 new_system('dm'); \
                 set_param('dm','CloseFcn','dirty_cb_ran = true;');",
            )
            .unwrap();
        let mut versions = std::collections::BTreeMap::new();
        let outcome = perform_bd_close_if_clean(&mut e_dirty, "dm", &mut versions).unwrap();
        assert!(matches!(outcome, bd_view::BdCloseOutcome::Dirty { .. }));
        e_dirty.execute("ok__ = double(~dirty_cb_ran);").unwrap();
        let matrust::Array::Numeric(ok) = e_dirty.workspace().get("ok__").unwrap().clone() else {
            panic!("expected numeric ok__");
        };
        assert_eq!(ok.data(), &[1.0], "dirty close check must not run CloseFcn");

        // Also check .mdl import runs PreLoadFcn / PostLoadFcn while staying unsaved/dirty.
        let mdl_path = dir.path().join("mdl_cb.mdl");
        std::fs::write(
            &mdl_path,
            "Model {\n\
               Name \"mdl_cb\"\n\
               PreLoadFcn \"K_mdl = 7; mdl_log = {'pre'};\"\n\
               PostLoadFcn \"mdl_log{end+1} = 'post';\"\n\
               System {\n\
                 Name \"mdl_cb\"\n\
                 Block {\n\
                   BlockType Constant\n\
                   Name \"C\"\n\
                   Value \"K_mdl\"\n\
                 }\n\
               }\n\
             }\n",
        )
        .unwrap();
        command(&mut app, &ctx, "clear K_mdl mdl_log;");
        app.bd_open_file(mdl_path, true);
        pump(&mut app, &ctx);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("mdl_cb"));
        assert!(
            app.toolkits.bd.is_dirty(),
            ".mdl import must stay dirty/unsaved"
        );
        assert!(
            app.toolkits.bd.diagram.as_ref().unwrap().file.is_none(),
            ".mdl import must stay unsaved"
        );
        command(
            &mut app,
            &ctx,
            "mdl_ok__ = double(K_mdl == 7 && isequal(mdl_log, {'pre', 'post'}));",
        );
        let matrust::Array::Numeric(mdl_ok) = app.variables["mdl_ok__"].clone() else {
            panic!("expected numeric mdl_ok__");
        };
        assert_eq!(
            mdl_ok.data(),
            &[1.0],
            ".mdl desktop open must run load callbacks"
        );
    }

    // Review item 14 — cancelling an SLX/MDL open after worker adoption must unload the
    // adopted model by handle without running user CloseFcn, even if CloseFcn raises an error.
    #[test]
    fn bd_fxrc_14_cancelled_open_rolls_back_despite_throwing_closefcn() {
        let dir = tempfile::tempdir().unwrap();
        let slx_path = dir.path().join("bad_close.slx");
        let slx_str = slx_path.to_string_lossy().replace('\'', "''");

        let mut prep = matrust::Engine::default();
        prep.execute(&format!(
            "new_system('bad_close'); \
             add_block('simulink/Sources/Constant','bad_close/C'); \
             set_param('bad_close','CloseFcn','error(''refuse close'');'); \
             save_system('bad_close','{slx_str}');"
        ))
        .unwrap();

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);

        // Start open, let worker adopt and finish, then cancel BEFORE UI processes reply.
        app.bd_open_file(slx_path, true);
        let reply = app
            .worker
            .receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(reply.block_diagram_open.as_ref().unwrap().is_ok());
        app.stop_work();
        app.busy = false;
        assert!(app.bd_receive(
            reply.block_revision,
            reply.block_diagram,
            reply.block_diagram_edit,
            reply.block_diagram_save,
            reply.block_diagram_reload,
            reply.block_diagram_close,
            reply.block_diagram_run,
            reply.block_diagram_open,
            reply.result.as_ref().err().map(String::as_str),
        ));
        assert!(app.toolkits.bd.diagram.is_none());
        assert!(app.status.contains("cancelled"));

        // Drain the rollback job.
        app.bd_advance();
        finish(&mut app);
        pump(&mut app, &ctx);

        // Verify the model is NOT left hidden in the engine registry despite throwing CloseFcn.
        command(
            &mut app,
            &ctx,
            "still_loaded__ = double(~isempty(find_system('SearchDepth', 0, 'Name', 'bad_close')));",
        );
        let matrust::Array::Numeric(still) = app.variables["still_loaded__"].clone() else {
            panic!("expected numeric still_loaded__");
        };
        assert_eq!(
            still.data(),
            &[0.0],
            "cancelled open with throwing CloseFcn must not leave hidden model loaded"
        );
        assert!(app.toolkits.bd.diagram.is_none());

        // Same cancelled-open rollback check for an .mdl file with throwing CloseFcn.
        let mdl_path = dir.path().join("bad_close_mdl.mdl");
        std::fs::write(
            &mdl_path,
            "Model {\n\
               Name \"bad_close_mdl\"\n\
               CloseFcn \"error('refuse mdl close');\"\n\
               System {\n\
                 Name \"bad_close_mdl\"\n\
                 Block {\n\
                   BlockType Constant\n\
                   Name \"C\"\n\
                 }\n\
               }\n\
             }\n",
        )
        .unwrap();
        app.bd_open_file(mdl_path, true);
        let reply = app
            .worker
            .receive
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(reply.block_diagram_open.as_ref().unwrap().is_ok());
        app.stop_work();
        app.busy = false;
        assert!(app.bd_receive(
            reply.block_revision,
            reply.block_diagram,
            reply.block_diagram_edit,
            reply.block_diagram_save,
            reply.block_diagram_reload,
            reply.block_diagram_close,
            reply.block_diagram_run,
            reply.block_diagram_open,
            reply.result.as_ref().err().map(String::as_str),
        ));
        app.bd_advance();
        finish(&mut app);
        pump(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "still_mdl__ = double(~isempty(find_system('SearchDepth', 0, 'Name', 'bad_close_mdl')));",
        );
        let matrust::Array::Numeric(still_mdl) = app.variables["still_mdl__"].clone() else {
            panic!("expected numeric still_mdl__");
        };
        assert_eq!(
            still_mdl.data(),
            &[0.0],
            "cancelled MDL open with throwing CloseFcn must not leave hidden model loaded"
        );
    }

    // Review item 15 — MDL open (valid & invalid stems) and desktop SLX/MRSIM reload must
    // use bounded chunked reads with cancellation and open-file regular-file verification.
    #[test]
    fn bd_fxrc_15_mdl_open_and_slx_reload_bounded_with_cancel() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Pre-cancelled desktop reload of .mrsim / .slx must abort without loading.
        let mrsim_path = dir.path().join("reload_m.mrsim");
        let mrsim_str = mrsim_path.to_string_lossy().replace('\'', "''");
        let mut engine = matrust::Engine::default();
        engine
            .execute(&format!(
                "new_system('reload_m'); \
                 add_block('simulink/Sources/Constant','reload_m/C','Value','1'); \
                 save_system('reload_m','{mrsim_str}');"
            ))
            .unwrap();
        let mut versions = std::collections::BTreeMap::new();
        engine.cancellation().store(true, Ordering::Relaxed);
        let err = perform_bd_reload(&mut engine, "reload_m", &mrsim_path, &mut versions)
            .expect_err("cancelled perform_bd_reload must fail");
        assert!(
            err.to_ascii_lowercase().contains("cancel"),
            "expected cancellation error from perform_bd_reload, got: {err}"
        );
        engine.cancellation().store(false, Ordering::Relaxed);

        // 2. Non-regular file (directory or symlink to /dev/null on Unix) rejected on open/reload.
        #[cfg(unix)]
        {
            let dev_null_mdl = dir.path().join("nonreg.mdl");
            std::os::unix::fs::symlink("/dev/null", &dev_null_mdl).unwrap();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let mut handles = matrust::blocksim::diagram::Handles::default();
            let err = matrust::blocksim::mdl::load_file(&dev_null_mdl, &mut handles, &cancel)
                .expect_err("non-regular MDL file must be rejected");
            assert!(
                err.contains("regular"),
                "expected regular-file error for MDL, got: {err}"
            );

            let bad_stem_mdl = dir.path().join("123-nonreg.mdl");
            std::os::unix::fs::symlink("/dev/null", &bad_stem_mdl).unwrap();
            let mut e2 = matrust::Engine::default();
            let err = bd_convert::open_into_registry(&bad_stem_mdl, &mut e2, true, &cancel)
                .expect_err("non-regular invalid-stem MDL must be rejected");
            assert!(
                err.contains("regular"),
                "expected regular-file error for invalid-stem MDL, got: {err}"
            );

            let dev_null_slx = dir.path().join("nonreg.slx");
            std::os::unix::fs::symlink("/dev/null", &dev_null_slx).unwrap();
            let err = perform_bd_reload(&mut engine, "reload_m", &dev_null_slx, &mut versions)
                .expect_err("non-regular SLX reload must be rejected");
            assert!(
                err.contains("regular"),
                "expected regular-file error for SLX reload, got: {err}"
            );
        }

        // 3. Growing stream past max_bytes stops reading immediately without reading full stream,
        // and mid-read cancellation stops reading immediately after cancel flips.
        struct CountingReader<'a> {
            chunk_size: usize,
            chunks_read: usize,
            cancel_after: Option<usize>,
            cancel: &'a std::sync::atomic::AtomicBool,
        }
        impl std::io::Read for CountingReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.chunks_read += 1;
                if self.cancel_after == Some(self.chunks_read) {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                let n = buf.len().min(self.chunk_size);
                buf[..n].fill(b'a');
                Ok(n)
            }
        }

        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut growing = CountingReader {
            chunk_size: 4096,
            chunks_read: 0,
            cancel_after: None,
            cancel: &cancel,
        };
        let err = matrust::blocksim::file::read_bounded_reader(&mut growing, 10_000, 1024, &cancel)
            .expect_err("stream growing past limit must fail");
        assert!(
            err.contains("limit"),
            "expected size limit error, got: {err}"
        );
        assert_eq!(
            growing.chunks_read, 3,
            "bounded reader must stop on the first chunk crossing 10,000 bytes (3 * 4096 = 12288)"
        );

        let mut cancelling = CountingReader {
            chunk_size: 4096,
            chunks_read: 0,
            cancel_after: Some(2),
            cancel: &cancel,
        };
        let err =
            matrust::blocksim::file::read_bounded_reader(&mut cancelling, 1_000_000, 1024, &cancel)
                .expect_err("mid-read cancellation must abort");
        assert!(
            err.to_ascii_lowercase().contains("cancel"),
            "expected cancellation error, got: {err}"
        );
        assert_eq!(
            cancelling.chunks_read, 2,
            "reader must stop immediately after chunk 2 sets cancel"
        );

        // 4. Sparse oversized (>64 MiB) MDL and SLX files rejected without allocating >64 MiB.
        let big_mdl = dir.path().join("123-huge.mdl");
        let f = std::fs::File::create(&big_mdl).unwrap();
        f.set_len(matrust::blocksim::file::MAX_FILE_BYTES + 4096)
            .unwrap();
        drop(f);
        let mut e3 = matrust::Engine::default();
        let no_cancel = std::sync::atomic::AtomicBool::new(false);
        let err = bd_convert::open_into_registry(&big_mdl, &mut e3, true, &no_cancel)
            .expect_err("oversized invalid-stem MDL must fail");
        assert!(err.contains("limit"), "got: {err}");

        let big_slx = dir.path().join("huge.slx");
        let f = std::fs::File::create(&big_slx).unwrap();
        f.set_len(matrust::blocksim::file::MAX_FILE_BYTES + 4096)
            .unwrap();
        drop(f);
        let err = perform_bd_reload(&mut engine, "reload_m", &big_slx, &mut versions)
            .expect_err("oversized SLX reload must fail");
        assert!(err.contains("limit"), "got: {err}");
    }

    #[test]
    fn bd_u3_s8_picker_unavailable_shows_message_and_inline_path_box() {
        let dir = tempfile::tempdir().unwrap();
        let save_path = dir.path().join("fallback_saved.mrsim");

        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.folder = dir.path().to_path_buf();
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('fbm'); add_block('simulink/Sources/Constant','fbm/C','Value','7'); open_system('fbm');",
        );

        bd_view::BdView::set_test_picker_unavailable(Some(
            "System file picker is unavailable. Enter a file path below.".into(),
        ));
        // Save As falls back to inline path box with status message.
        app.toolkits.bd.request_save_as(None);
        assert!(
            app.toolkits.bd.path_prompt.is_some(),
            "Save As must open inline path prompt when native picker is unavailable"
        );
        let out = frame(&mut app, &ctx);
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("file picker is unavailable")),
            "inline fallback status message must render: {texts:?}"
        );
        // Submit the inline Save As path -> saves the model cleanly.
        app.toolkits.bd.path_prompt.as_mut().unwrap().path =
            save_path.to_string_lossy().to_string();
        let save_btn = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Save" => {
                    // Pick the button inside the path prompt (below row 1 toolbar).
                    let r = s.shape.visual_bounding_rect();
                    (r.top() > 90.0).then_some(r.center())
                }
                _ => None,
            })
            .expect("Save button in inline path prompt");
        frame_events(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(save_btn),
                egui::Event::PointerButton {
                    pos: save_btn,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: save_btn,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        pump(&mut app, &ctx);
        assert!(
            save_path.is_file(),
            "inline Save As fallback must write {save_path:?}"
        );

        // Close and test Open… fallback path box.
        command(&mut app, &ctx, "close_system('fallback_saved', 0);");
        app.toolkits.bd.open_path_prompt_open(
            "System file picker is unavailable. Enter a file path below.".into(),
            dir.path(),
        );
        app.toolkits.bd.path_prompt.as_mut().unwrap().path =
            save_path.to_string_lossy().to_string();
        let out_open = frame(&mut app, &ctx);
        let open_btn = out_open
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Open" => {
                    let r = s.shape.visual_bounding_rect();
                    (r.top() > 40.0).then_some(r.center())
                }
                _ => None,
            })
            .expect("Open button in inline path prompt");
        frame_events(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(open_btn),
                egui::Event::PointerButton {
                    pos: open_btn,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: open_btn,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        pump(&mut app, &ctx);
        bd_view::BdView::set_test_picker_unavailable(None);
        assert_eq!(app.toolkits.bd.model.as_deref(), Some("fallback_saved"));
    }

    #[test]
    fn bd_u3_s11_failed_toolbar_run_not_echoed_to_command_window() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('badrun'); \
             add_block('simulink/Sources/Constant','badrun/C','Value','undefined_var_u3'); \
             add_block('simulink/Sinks/Out1','badrun/Y'); \
             add_line('badrun','C/1','Y/1'); \
             open_system('badrun');",
        );
        let console_before = app.console.len();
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
        pump(&mut app, &ctx);
        assert!(
            app.toolkits
                .bd
                .error
                .as_deref()
                .is_some_and(|e| e.contains("undefined_var_u3") && !e.starts_with("Line 1")),
            "BD tool must display cleaned error: {:?}",
            app.toolkits.bd.error
        );
        // One clean line in the Command Window, no raw parse-style error.
        let new = &app.console[console_before..];
        assert_eq!(new.len(), 1, "{new:?}");
        assert!(new[0].starts_with("Error in 'badrun/C'"), "{new:?}");
    }

    #[test]
    fn bd_u3_n2_examples_open_clean_not_dirty() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        app.bd_open_example(1);
        pump(&mut app, &ctx);
        assert_eq!(
            app.toolkits.bd.model.as_deref(),
            Some("demo2_mass_spring_damper")
        );
        assert!(
            !app.toolkits.bd.is_dirty(),
            "opened example must be clean (Dirty=off)"
        );
        assert!(
            !app.has_dirty_block_models(),
            "opened example must not mark dirty models"
        );
    }

    #[test]
    fn bd_u3_n13_n15_stop_status_spinner_headers_close_label_and_primary_save() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        frame(&mut app, &ctx);
        command(
            &mut app,
            &ctx,
            "new_system('m'); add_block('simulink/Sources/Constant','m/C'); open_system('m');",
        );

        // N13: stopped BD run sets main status to "Stopped" (not "Completed in ... ms").
        let rev = app.toolkits.bd.revision;
        app.bd_receive(
            rev,
            None,
            None,
            None,
            None,
            None,
            Some(bd_run::RunFinished {
                model: "m".into(),
                live: None,
                logs: None,
                warnings: Vec::new(),
                error: None,
                stopped: true,
            }),
            None,
            None,
        );
        app.status = "Completed in 123.45 ms".into();
        app.bd_advance();
        assert_eq!(app.status, "Stopped");

        // N15 (old N16): panel section headers use uppercase caption style ("LIBRARY", "LOGGED SIGNALS").
        app.toolkits.bd.library.open = true;
        app.toolkits.bd.logs.open = true;
        let out = frame(&mut app, &ctx);
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(texts.iter().any(|t| t == "LIBRARY"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "LOGGED SIGNALS"), "{texts:?}");

        // N15 (old N14): Unsaved-work modal styles "Save" with accent_fill.
        app.bd_close.pending = Some(PendingBdClose { model: "m".into() });
        let p = tokens::palette(&ctx);
        let _ = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    app.bd_pending_close_modal_ui(ui);
                });
            },
        );
        let modal = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    app.bd_pending_close_modal_ui(ui);
                });
            },
        );
        let save_rect = modal
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Save" => {
                    Some(s.shape.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("Save button in Unsaved work modal");
        let has_primary_fill = modal.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => r.fill == p.accent_fill && r.rect.contains(save_rect.center()),
            _ => false,
        });
        assert!(
            has_primary_fill,
            "Save button in Unsaved work modal must be styled as primary button"
        );
    }
}
#[cfg(test)]
#[path = "bd_app_course_tests.rs"]
mod course_tests;
