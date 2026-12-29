#[path = "text_search.rs"]
pub mod text_search;
#[cfg(test)]
use matrust::Matrix;
use matrust::{Array, BlocksimExt, Engine, Execution, Result, files, plot::Figure};
#[path = "figure_documents.rs"]
mod figure_documents;
#[path = "figure_history.rs"]
mod figure_history;
#[path = "ui_event_queue.rs"]
mod ui_event_queue;
pub use figure_documents::{FigureConflict, FigureStatus};
use files::figure_version::DiskVersion;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
pub enum Job {
    RoiActions(Vec<matrust::engine::RoiAction>),
    SearchFolder(Box<text_search::Request>),
    OpenSearchResult(Box<SearchOpen>),
    RootedVariable(Box<super::variable_edit_job::Request>),
    ReplaceCell(Box<super::cell_replace_job::Request>),
    PrepareDetached(Box<super::detached_figures::Prepare>),
    SelectExistingFigure(super::figure_target::Select),
    CloseExistingFigure(super::figure_target::Key),
    SaveDesign(Box<super::designer_output::Save>),
    /// A Filter Designer Apply script: runs on a copy of the Engine and is
    /// published only when it finishes, so a failure or Stop changes nothing.
    ApplyDesign(String, PathBuf),
    EditWorkspace(Box<super::workspace_edit::Request>),
    ScriptIo(Box<super::script_io::Request>),
    PrepareOpen(Box<super::open_files::EditorOpen>),
    PrepareExportBatch(Box<super::export_batch::Prepare>),
    ExportBatch(Box<super::export_batch::Run>),
    PickSample(Box<super::sample_inspector::Request>),
    RestoreSession(
        PathBuf,
        Option<matrust::session::figures::FigureManifest>,
        Option<matrust::session::workspace::Manifest>,
    ),
    #[cfg(test)]
    Script(String),
    ScriptInFolder(String, PathBuf),
    /// An unsaved editor tab's text: a script, so command syntax is lexical.
    UnsavedDocumentInFolder(String, PathBuf),
    ExportAppScript(String, PathBuf),
    ApplyAppScript(String, PathBuf),
    ExportVolumeSettings(
        Box<super::apps::volume_viewer::LabelSettingsExport>,
        PathBuf,
    ),
    DocumentInFolder(String, PathBuf, PathBuf),
    SelectionInFolder(Arc<str>, std::ops::Range<usize>, PathBuf),
    ScriptViewContext(Box<Job>, Vec<(u32, HistoryView)>),
    InspectWorkspace(PathBuf),
    LoadSelectedWorkspace(Box<files::MatCatalog>, std::collections::BTreeSet<String>),
    SaveWorkspace(PathBuf),
    SaveWorkspaceV73(PathBuf),
    ExportVariable(PathBuf, String),
    #[cfg(test)]
    SetCell(String, usize, usize, matrust::Scalar),
    OpenFigure(PathBuf),
    OpenFigureOrSelect(PathBuf),
    OpenImage(PathBuf),
    OpenEps(PathBuf, PathBuf),
    OpenPagedImage(PathBuf, u32),
    ImagePage(super::image_pages::Page),
    ExportPreview(super::image_export::Request),
    OriginalCopy(Box<super::original_copy::Request>),
    SingleExport(Box<super::single_export::Request>),
    CopyPreview(Arc<eframe::egui::ColorImage>),
    CopyFigure(Box<super::figure_copy::Request>),
    ReloadFigure(u32, PathBuf),
    SaveFigureConfirmed(u32, PathBuf, Option<[f64; 4]>, DiskVersion),
    EditFigure(Box<FigureEdit>),
    ViewFigure(Box<FigureEdit>),
    UndoFigure(u32, Option<HistoryView>),
    RedoFigure(u32, Option<HistoryView>),
    NewLayout(matrust::plot::TileGrid),
    PlotData(Box<super::plot_request::Request>),
    SaveFigure(PathBuf, Option<[f64; 4]>),
    SaveFigureById(u32, PathBuf, Option<[f64; 4]>),
    #[cfg(test)]
    ExportFigure(PathBuf, Option<[f64; 4]>),
    ExportSnapshot(Box<ExportRequest>),
    /// Drain queued interactive UI component events on the engine thread.
    DrainUiEvents,
    /// Apply queued gutter breakpoint operations while the engine is idle.
    DebugBreakpoints(Vec<matrust::DebugBreakpointOp>),
    /// Block Diagram tool: a copy of the named model (or only the model list)
    /// unless the given Registry revision is current (bd_view.rs).
    BlockDiagramSnapshot(Option<String>, u64),
    /// Block Diagram tool: run MATLAB edit statements on `model` through the
    /// engine and return its updated snapshot or the engine error text (bd_edit.rs).
    BlockDiagramEdit(String, Vec<String>),
    /// Block Diagram tool: attach the model's `Live` (published immediately to
    /// `Worker::bd_live` so the UI reads traces and writes pause/stop flags while
    /// the worker runs) and execute `set_param(model,'SimulationCommand','start')`.
    BlockDiagramRun(String),
    /// Block Diagram tool: create a new empty untitled blocksim model and open it.
    BlockDiagramNew,
    /// Block Diagram tool: build and open one of the 6 built-in demo examples.
    BlockDiagramExample(usize),
    /// Block Diagram tool: open a `.mrsim` (new or legacy) or `.slx` file into
    /// the engine's Registry and return its snapshot + any conversion warnings.
    BlockDiagramOpen(PathBuf, bool),
    /// Filter Designer: add a designed filter block into the active Block Diagram
    /// model (creating an untitled model if none is loaded).
    BlockDiagramAddFilter(Option<String>, matrust::simulation::Block, String),
    /// Block Diagram tool: save a model with external-change verification.
    BlockDiagramSave(String, super::bd_view::BdSaveKind),
    /// Block Diagram tool: reload a model from disk after a conflict decision.
    BlockDiagramReload(String, PathBuf),
    /// Block Diagram tool: close a model only if it is still clean on the worker.
    BlockDiagramCloseIfClean(String),
    /// Block Diagram tool: silently discard an adopted model handle after a
    /// cancelled open without invoking `CloseFcn`.
    BlockDiagramDiscardOpen(u64, Option<String>),
    /// Block Diagram tool: convert a legacy pre-stage-3 session model into the Registry.
    BlockDiagramRestoreLegacy(Box<super::bd_app::PendingLegacyModel>),
}
pub struct ExportRequest {
    pub vector: Option<matrust::plot::Canvas>,
    pub path: PathBuf,
    pub figure: Figure,
    pub width: u32,
    pub height: u32,
}
impl Job {
    pub fn absolute_figure_paths(self) -> Result<Self> {
        self.in_folder(std::path::Path::new("."))
    }
    pub fn in_folder(self, folder: &std::path::Path) -> Result<Self> {
        let absolute = |p: PathBuf| {
            std::path::absolute(if p.is_absolute() { p } else { folder.join(p) })
                .map_err(|e| e.to_string())
        };
        Ok(match self {
            Self::SaveDesign(mut request) => {
                request.path = absolute(std::mem::take(&mut request.path))?;
                Self::SaveDesign(request)
            }
            Self::ScriptIo(mut request) => {
                if let super::script_io::Kind::Save { path, .. }
                | super::script_io::Kind::SaveEdited { path, .. } = &mut request.kind
                {
                    *path = absolute(std::mem::take(path))?;
                }
                Self::ScriptIo(request)
            }
            Self::BlockDiagramOpen(p, activate) => Self::BlockDiagramOpen(absolute(p)?, activate),
            Self::BlockDiagramSave(model, super::bd_view::BdSaveKind::SaveAs(p)) => {
                Self::BlockDiagramSave(model, super::bd_view::BdSaveKind::SaveAs(absolute(p)?))
            }
            Self::BlockDiagramReload(model, p) => Self::BlockDiagramReload(model, absolute(p)?),
            Self::PrepareOpen(mut request) => {
                request.file.path = absolute(request.file.path)?;
                Self::PrepareOpen(request)
            }
            Self::DocumentInFolder(source, path, directory) => {
                Self::DocumentInFolder(source, absolute(path)?, directory)
            }
            Self::SaveWorkspace(p) => Self::SaveWorkspace(absolute(p)?),
            Self::SaveWorkspaceV73(p) => Self::SaveWorkspaceV73(absolute(p)?),
            Self::ExportVariable(p, name) => Self::ExportVariable(absolute(p)?, name),
            Self::PrepareExportBatch(mut request) => {
                request.folder = absolute(request.folder)?;
                Self::PrepareExportBatch(request)
            }
            Self::OpenFigure(p) => Self::OpenFigure(absolute(p)?),
            Self::OpenFigureOrSelect(p) => Self::OpenFigureOrSelect(absolute(p)?),
            Self::OpenImage(p) => Self::OpenImage(absolute(p)?),
            Self::OpenEps(p, renderer) => Self::OpenEps(absolute(p)?, absolute(renderer)?),
            Self::OpenPagedImage(p, index) => Self::OpenPagedImage(absolute(p)?, index),
            Self::OriginalCopy(mut request) => {
                if let super::original_copy::Action::Prepare(prepare) = &mut request.action {
                    prepare.source = absolute(std::mem::take(&mut prepare.source))?;
                    prepare.destination = absolute(std::mem::take(&mut prepare.destination))?;
                }
                Self::OriginalCopy(request)
            }
            Self::ExportPreview(mut request) => {
                request.path = absolute(request.path)?;
                request.source = absolute(request.source)?;
                Self::ExportPreview(request)
            }
            Self::ReloadFigure(id, p) => Self::ReloadFigure(id, absolute(p)?),
            Self::SaveFigureConfirmed(id, p, v, expected) => {
                Self::SaveFigureConfirmed(id, absolute(p)?, v, expected)
            }
            Self::SaveFigure(p, v) => Self::SaveFigure(absolute(p)?, v),
            Self::SaveFigureById(id, p, v) => Self::SaveFigureById(id, absolute(p)?, v),
            #[cfg(test)]
            Self::ExportFigure(p, v) => Self::ExportFigure(absolute(p)?, v),
            Self::ExportSnapshot(mut request) => {
                request.path = absolute(request.path)?;
                Self::ExportSnapshot(request)
            }
            Self::InspectWorkspace(p) => Self::InspectWorkspace(absolute(p)?),
            Self::DebugBreakpoints(ops) => {
                let mut resolved = Vec::with_capacity(ops.len());
                for op in ops {
                    resolved.push(match op {
                        matrust::DebugBreakpointOp::Set {
                            file,
                            line,
                            condition,
                            enabled,
                        } => matrust::DebugBreakpointOp::Set {
                            file: absolute(file)?,
                            line,
                            condition,
                            enabled,
                        },
                        matrust::DebugBreakpointOp::SetEnabled {
                            file,
                            line,
                            enabled,
                        } => matrust::DebugBreakpointOp::SetEnabled {
                            file: absolute(file)?,
                            line,
                            enabled,
                        },
                        matrust::DebugBreakpointOp::Clear { file, line } => {
                            matrust::DebugBreakpointOp::Clear {
                                file: absolute(file)?,
                                line,
                            }
                        }
                        matrust::DebugBreakpointOp::ClearFile { file } => {
                            matrust::DebugBreakpointOp::ClearFile {
                                file: absolute(file)?,
                            }
                        }
                        matrust::DebugBreakpointOp::SyncFile { file, entries } => {
                            matrust::DebugBreakpointOp::SyncFile {
                                file: absolute(file)?,
                                entries,
                            }
                        }
                    });
                }
                Self::DebugBreakpoints(resolved)
            }
            job => job,
        })
    }
}
pub type HistoryView = ([f64; 4], [bool; 2]);
pub fn with_history_view(figure: &Figure, view: Option<HistoryView>) -> Result<Figure> {
    let mut snapshot = figure.clone();
    if let Some((v, auto)) = view {
        if !auto[0] {
            snapshot.xlim = Some([v[0], v[1]]);
        }
        if !auto[1] {
            snapshot.ylim = Some([v[2], v[3]]);
        }
    }
    snapshot.validate()?;
    Ok(snapshot)
}
pub struct FigureEdit {
    pub view_before: Option<HistoryView>,
    pub id: u32,
    pub original: Figure,
    pub updated: Figure,
}
impl FigureEdit {
    /// Visibility and position edits honor the user's current manual pan/zoom without
    /// freezing axes that are still automatic. Explicit property edits win.
    pub fn preserve_manual_view(&mut self, view: Option<[f64; 4]>, auto: [bool; 2]) {
        let Some(view) = view else { return };
        self.view_before = Some((view, auto));
        let changed = self.original.active_position() != self.updated.active_position()
            || self.updated.series.iter().any(|s| {
                self.original
                    .series
                    .iter()
                    .any(|old| old.points.same_storage(&s.points) && old.visible != s.visible)
            });
        if !changed {
            return;
        }
        if !auto[0]
            && self.updated.xlim == self.original.xlim
            && self.updated.xscale == self.original.xscale
        {
            self.updated.xlim = Some([view[0], view[1]]);
        }
        if !auto[1]
            && self.updated.ylim == self.original.ylim
            && self.updated.yscale == self.original.yscale
        {
            self.updated.ylim = Some([view[2], view[3]]);
        }
    }
}
pub struct RecoveredFigures {
    pub windows: BTreeMap<u32, super::figure_recovery::Placement>,
    pub placement_notes: Vec<String>,
    pub views: BTreeMap<u32, matrust::session::figures::FigureView>,
    pub warnings: Vec<String>,
}
pub struct SearchOpen {
    pub generation: u64,
    pub query: text_search::Query,
    pub hit: text_search::Hit,
    pub interaction: u64,
    pub open: super::open_files::Request,
}
pub struct SearchOpened {
    pub generation: u64,
    pub query: text_search::Query,
    pub hit: text_search::Hit,
    pub interaction: u64,
    pub existing_path: Option<PathBuf>,
    pub result: Result<super::open_files::Prepared>,
}
pub struct Finished {
    pub app_launches: matrust::engine::app_launchers::Requests,
    pub mpc_catalogue: Vec<matrust::engine::mpc_app_hooks::Source>,
    pub fuzzy_catalogue: Vec<(String, matrust::engine::fuzzy_app_hooks::System)>,
    pub registration_catalogue: Vec<matrust::engine::regest_app_hooks::GeoVariable>,
    pub profiler_viewer: Option<Result<Array>>,
    pub current_folder: Option<PathBuf>,
    /// The engine's `format` setting after the job, for workspace previews.
    pub display: matrust::display_format::DisplayFormat,
    pub folder_search: Option<text_search::Finished>,
    pub search_open: Option<SearchOpened>,
    pub variable_revision: super::variable_edit_job::Token,
    pub variable_edit: Option<super::variable_edit_job::Finished>,
    pub cell_replacement: Option<super::cell_replace_job::Finished>,
    pub detached_prepared: Option<super::detached_figures::Prepared>,
    pub selected_existing: Option<super::figure_target::Acknowledgement>,
    pub design_save: Option<Result<PathBuf>>,
    pub workspace_change: Option<super::workspace_edit::Change>,
    pub script_io: Option<super::script_io::Finished>,
    pub prepared_open: Option<Result<super::open_files::Prepared>>,
    pub export_plan: Option<super::export_batch::Plan>,
    pub original_copy: Option<super::original_copy::Finished>,
    pub single_export: Option<super::single_export::Finished>,
    pub export_outcome: Option<super::export_batch::Outcome>,
    pub sample_hit: Option<matrust::plot::SampleHit>,
    pub image_preview: Option<super::image_load::Preview>,
    pub page_preview: Option<super::image_pages::Page>,
    pub figures: BTreeMap<u32, Figure>,
    pub recovered: Option<RecoveredFigures>,
    pub result: Result<Execution>,
    pub vars: BTreeMap<String, Array>,
    /// Class names of the objects among `vars` (stored as structs).
    pub object_classes: BTreeMap<String, String>,
    pub figure: Option<Figure>,
    pub figure_ids: Vec<u32>,
    pub current_figure: u32,
    /// The job updates the view of an existing figure.
    pub figure_view_update: bool,
    pub figure_documents: BTreeMap<u32, FigureStatus>,
    pub figure_history: BTreeMap<u32, (usize, usize)>,
    pub saved_figure: Option<u32>,
    pub reloaded_figure: Option<u32>,
    pub figure_conflict: Option<FigureConflict>,
    pub workspace_catalog: Option<files::MatCatalog>,
    pub elapsed: Duration,
    pub diagnostic: Option<matrust::syntax::Diagnostic>,
    pub file_diagnostic: Option<matrust::engine::FileDiagnostic>,
    pub partial_output: Execution,
    pub ui_snapshot: matrust::engine::UiSnapshot,
    pub pointer_policies: Vec<matrust::engine::FigurePointerPolicy>,
    pub debug_bp_sync: Option<DebugBpSyncResult>,
    pub breakpoints: Vec<matrust::DebugBreakpoint>,
    pub debug_bp_applied: u64,
    /// Registry revision after the job; the Block Diagram tool asks for a
    /// snapshot when it changed.
    pub block_revision: u64,
    /// Every open block-diagram model in the Registry whose `Dirty` flag is on.
    pub dirty_block_models: Vec<DirtyBlockModel>,
    pub block_diagram: Option<matrust::blocksim::registry::Snapshot>,
    pub block_diagram_edit: Option<Result<matrust::blocksim::registry::Snapshot>>,
    pub block_diagram_save: Option<Result<super::bd_view::BdSaveOutcome>>,
    pub block_diagram_reload: Option<Result<super::bd_convert::BdOpenOutcome>>,
    pub block_diagram_close: Option<Result<super::bd_view::BdCloseOutcome>>,
    pub block_diagram_run: Option<super::bd_run::RunFinished>,
    pub block_diagram_open: Option<Result<super::bd_convert::BdOpenOutcome>>,
}
/// One unsaved block-diagram model reported by the worker for quit/close prompts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtyBlockModel {
    pub name: String,
    pub file: Option<PathBuf>,
}
#[derive(Clone, Debug)]
pub enum DebugEvent {
    Paused {
        stack: matrust::DebugStack,
        variables: Vec<matrust::DebugVariable>,
    },
    Breakpoints(Vec<matrust::DebugBreakpoint>, u64),
    HoverResult {
        id: u64,
        value: Option<matrust::DebugHoverValue>,
    },
    Resumed,
}
#[derive(Clone, Debug, Default)]
pub struct DebugBpSyncResult {
    pub error: Option<String>,
    pub rejected: Vec<(PathBuf, usize)>,
}
/// Immutable host context bound to a job at submission, never read on the worker.
pub struct Request {
    pub job: Job,
    pub theme: matrust::plot::BaseTheme,
    /// Command window width in characters, for `Columns 1 through N` wrapping.
    pub console_width: usize,
}
impl From<Job> for Request {
    fn from(job: Job) -> Self {
        Self {
            job,
            theme: matrust::plot::BaseTheme::Light,
            console_width: matrust::display_format::DEFAULT_WIDTH,
        }
    }
}

/// A script asked for a line (`input`, bare `pause`): the output it printed
/// before the prompt, then the prompt the Command Window shows.
pub struct InputRequest {
    pub output: Vec<String>,
    pub clear: bool,
    pub prompt: String,
}
/// A script's dialog (uigetfile, inputdlg, msgbox, waitbar, ...) with the
/// output it printed before; `reply` is set when the script waits for the answer.
pub struct DialogTicket {
    pub request: matrust::engine::DialogRequest,
    /// Owned first by the queued ticket and then by the visible window.
    pub window: Option<Arc<()>>,
    pub reply: Option<mpsc::Sender<matrust::engine::DialogReply>>,
    pub output: Vec<String>,
    pub clear: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditPath {
    pub path: PathBuf,
    pub source_read_only: bool,
}

/// Editor open request from `edit` in a running script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditRequest {
    pub path: Option<EditPath>,
    pub untitled_name: Option<String>,
}

/// The engine's console host on the worker: prompts go to the UI and the
/// answer comes back from the Command Window; Stop ends the wait.
struct CommandWindowHost {
    requests: mpsc::Sender<InputRequest>,
    dialogs: mpsc::Sender<DialogTicket>,
    edits: mpsc::Sender<EditRequest>,
    answers: Receiver<String>,
    cancel: Arc<AtomicBool>,
    context: eframe::egui::Context,
    output: Vec<String>,
    clear: bool,
    /// Latest `drawnow` snapshot; the UI takes it on its next frame.
    frames: FrameSlot,
    /// Interactive UI component events polled during `uiwait(fig)`.
    ui_events: Arc<std::sync::Mutex<ui_event_queue::UiEventQueue>>,
    /// Debugger pause/resume and breakpoint updates sent to the UI thread.
    debug_events: mpsc::Sender<DebugEvent>,
    /// Gutter breakpoint mutations sent from the UI while running or paused.
    debug_bp_ops: Arc<std::sync::Mutex<Receiver<matrust::DebugBreakpointOp>>>,
    /// Number of queued breakpoint ops already drained on the worker thread.
    debug_bp_applied: Arc<std::sync::atomic::AtomicU64>,
    pending_bp_ops: Vec<matrust::DebugBreakpointOp>,
    /// Read-only hover lookup requests queued from the UI while paused.
    debug_hover_reqs: Receiver<(u64, String)>,
    pending_hover_reqs: Vec<(u64, String)>,
    debug_prompt_sent: bool,
    #[cfg(not(test))]
    bell: Bell,
}

/// The system alert sound for `beep`. Tests record the call instead.
#[cfg(not(test))]
#[derive(Default)]
struct Bell {
    /// Sound-theme player of the previous bell.
    #[cfg(not(any(windows, target_os = "macos")))]
    player: Option<std::process::Child>,
}
#[cfg(not(test))]
impl Bell {
    #[cfg(windows)]
    fn ring(&mut self) {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        // SAFETY: takes a plain flag (0 = default sound) and queues the sound.
        unsafe { MessageBeep(0) };
    }
    #[cfg(target_os = "macos")]
    fn ring(&mut self) {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSBeep();
        }
        // SAFETY: no arguments; plays the user's alert sound asynchronously.
        unsafe { NSBeep() };
    }
    /// Linux has no bell call common to X11 and Wayland: play the desktop
    /// theme's bell, or ring the terminal the app was started from.
    #[cfg(not(any(windows, target_os = "macos")))]
    fn ring(&mut self) {
        use std::io::{IsTerminal, Write};
        use std::process::{Command, Stdio};
        // One player at a time: a loop of beeps must not pile up processes.
        // `try_wait` also reaps a finished one.
        if let Some(player) = &mut self.player
            && matches!(player.try_wait(), Ok(None))
        {
            return;
        }
        self.player = Command::new("canberra-gtk-play")
            .arg("--id=bell")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        if self.player.is_none() {
            let mut stderr = std::io::stderr();
            if stderr.is_terminal() {
                let _ = stderr.write_all(b"\x07").and_then(|()| stderr.flush());
            }
        }
    }
}

/// Worker threads that rang the bell, one entry per ring.
#[cfg(test)]
static TEST_BELLS: std::sync::Mutex<Vec<std::thread::ThreadId>> = std::sync::Mutex::new(Vec::new());

/// One-slot mailbox: a newer frame replaces an unpainted older one.
pub type FrameSlot = Arc<std::sync::Mutex<Option<matrust::engine::GraphicsFrame>>>;
pub type BdLiveSlot = Arc<std::sync::Mutex<Option<(String, Arc<matrust::blocksim::live::Live>)>>>;

// Check Stop regularly, but never round a short uiwait up to a full poll.
fn dialog_poll_interval(now: Instant, deadline: Option<Instant>) -> Duration {
    let poll = Duration::from_millis(50);
    deadline.map_or(poll, |end| poll.min(end.saturating_duration_since(now)))
}

#[test]
fn dialog_poll_respects_short_waits_and_expired_deadlines() {
    let now = Instant::now();
    let short = Duration::from_millis(1);
    assert_eq!(dialog_poll_interval(now, Some(now + short)), short);
    assert_eq!(dialog_poll_interval(now + short, Some(now)), Duration::ZERO);
    assert_eq!(
        dialog_poll_interval(now, Some(now + Duration::from_secs(1))),
        dialog_poll_interval(now, None)
    );
}

impl CommandWindowHost {
    fn send_dialog(
        &mut self,
        request: matrust::engine::DialogRequest,
        window: Option<Arc<()>>,
    ) -> matrust::engine::DialogReply {
        use matrust::engine::{DialogReply, DialogRequest};
        let blocks = request.blocks();
        let deadline = match &request {
            DialogRequest::WaitClosed {
                timeout: Some(seconds),
                ..
            } => Instant::now().checked_add(Duration::from_secs_f64(seconds.min(1e7))),
            _ => None,
        };
        let (reply, answer) = mpsc::channel();
        let ticket = DialogTicket {
            request,
            window,
            reply: blocks.then_some(reply),
            output: if blocks {
                std::mem::take(&mut self.output)
            } else {
                Vec::new()
            },
            clear: blocks && std::mem::take(&mut self.clear),
        };
        if self.dialogs.send(ticket).is_err() {
            return DialogReply::Unsupported;
        }
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
        if !blocks {
            return DialogReply::Done;
        }
        loop {
            if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return DialogReply::Cancelled;
            }
            let poll = dialog_poll_interval(Instant::now(), deadline);
            if poll.is_zero() {
                return DialogReply::Done;
            }
            match answer.recv_timeout(poll) {
                Ok(reply) => return reply,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return DialogReply::Cancelled,
            }
        }
    }
    fn send_edit(&self, request: EditRequest) -> bool {
        if self.edits.send(request).is_err() {
            return false;
        }
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
        true
    }
}
impl matrust::HostIo for CommandWindowHost {
    fn draw_frame(&mut self, frame: matrust::engine::GraphicsFrame) {
        if let Ok(mut slot) = self.frames.lock() {
            *slot = Some(frame);
        }
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    fn read_line(&mut self, prompt: &str) -> Option<String> {
        // An answer typed for an earlier, cancelled prompt is stale.
        while self.answers.try_recv().is_ok() {}
        let request = InputRequest {
            output: std::mem::take(&mut self.output),
            clear: std::mem::take(&mut self.clear),
            prompt: prompt.to_owned(),
        };
        self.requests.send(request).ok()?;
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
        loop {
            if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            match self.answers.recv_timeout(Duration::from_millis(50)) {
                Ok(answer) => return Some(answer),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
    fn open_dialog(
        &mut self,
        request: matrust::engine::DialogRequest,
    ) -> (matrust::engine::DialogReply, Option<std::sync::Weak<()>>) {
        let token = Arc::new(());
        let window = Arc::downgrade(&token);
        let reply = self.send_dialog(request, Some(token));
        // An undelivered request falls back to a headless handle. No native
        // window owns the token in that case.
        let lifetime = (reply == matrust::engine::DialogReply::Done).then_some(window);
        (reply, lifetime)
    }
    fn dialog(&mut self, request: matrust::engine::DialogRequest) -> matrust::engine::DialogReply {
        self.send_dialog(request, None)
    }
    fn show_output(&mut self, lines: &[String], clear: bool) -> bool {
        if clear {
            self.output.clear();
            self.clear = true;
        }
        self.output.extend_from_slice(lines);
        true
    }
    fn edit_file(&mut self, path: Option<&std::path::Path>, untitled_name: Option<&str>) -> bool {
        self.send_edit(EditRequest {
            path: path.map(|path| EditPath {
                path: path.to_owned(),
                source_read_only: false,
            }),
            untitled_name: untitled_name.map(str::to_owned),
        })
    }
    fn edit_file_copy(&mut self, path: &std::path::Path) -> bool {
        self.send_edit(EditRequest {
            path: Some(EditPath {
                path: path.to_owned(),
                source_read_only: true,
            }),
            untitled_name: None,
        })
    }
    fn open_url(&mut self, url: &str) -> Option<std::result::Result<(), String>> {
        let (program, args) = matrust::bench::share::opener(url);
        #[cfg(test)]
        if let Some(result) = test_open_url(program, &args) {
            return Some(result);
        }
        let result = std::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("unable to launch {program}: {e}"));
        Some(result)
    }
    fn beep(&mut self) {
        #[cfg(not(test))]
        self.bell.ring();
        #[cfg(test)]
        TEST_BELLS.lock().unwrap().push(std::thread::current().id());
    }
    fn supports_ui_wait(&self) -> bool {
        true
    }
    fn poll_ui_event(&mut self, timeout: Duration) -> Option<matrust::engine::UiEvent> {
        self.ui_events
            .lock()
            .ok()
            .and_then(|mut queue| queue.next(timeout))
    }
    fn try_poll_ui_event(&mut self) -> Option<matrust::engine::UiEvent> {
        self.ui_events
            .lock()
            .ok()
            .and_then(|mut queue| queue.try_next())
    }
    fn supports_debug_pause(&self) -> bool {
        true
    }
    fn debug_state(&mut self, stack: &matrust::DebugStack, variables: &[matrust::DebugVariable]) {
        let _ = self.debug_events.send(DebugEvent::Paused {
            stack: stack.clone(),
            variables: variables.to_vec(),
        });
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    fn debug_breakpoints_changed(&mut self, breakpoints: &[matrust::DebugBreakpoint]) {
        let applied = self
            .debug_bp_applied
            .load(std::sync::atomic::Ordering::Relaxed);
        let _ = self
            .debug_events
            .send(DebugEvent::Breakpoints(breakpoints.to_vec(), applied));
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    fn debug_resumed(&mut self) {
        self.debug_prompt_sent = false;
        self.pending_hover_reqs.clear();
        while self.debug_hover_reqs.try_recv().is_ok() {}
        let _ = self.debug_events.send(DebugEvent::Resumed);
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    fn take_debug_breakpoint_ops(&mut self) -> Vec<matrust::DebugBreakpointOp> {
        let mut ops = std::mem::take(&mut self.pending_bp_ops);
        let mut from_channel = 0u64;
        if let Ok(rx) = self.debug_bp_ops.lock() {
            while let Ok(op) = rx.try_recv() {
                ops.push(op);
                from_channel += 1;
            }
        }
        if from_channel > 0 {
            self.debug_bp_applied
                .fetch_add(from_channel, std::sync::atomic::Ordering::Relaxed);
        }
        ops
    }
    fn take_debug_hover_requests(&mut self) -> Vec<(u64, String)> {
        let mut reqs = std::mem::take(&mut self.pending_hover_reqs);
        while let Ok(req) = self.debug_hover_reqs.try_recv() {
            reqs.push(req);
        }
        if reqs.len() > 16 {
            reqs.drain(..reqs.len() - 16);
        }
        reqs
    }
    fn debug_hover_result(&mut self, id: u64, value: Option<matrust::DebugHoverValue>) {
        let _ = self
            .debug_events
            .send(DebugEvent::HoverResult { id, value });
        self.context
            .request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    fn debug_read(&mut self, prompt: &str) -> Option<String> {
        if !self.debug_prompt_sent {
            // An answer typed for an earlier, cancelled prompt is stale.
            while self.answers.try_recv().is_ok() {}
            let request = InputRequest {
                output: std::mem::take(&mut self.output),
                clear: std::mem::take(&mut self.clear),
                prompt: prompt.to_owned(),
            };
            self.requests.send(request).ok()?;
            self.debug_prompt_sent = true;
            self.context
                .request_repaint_of(eframe::egui::ViewportId::ROOT);
        }
        loop {
            if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                self.debug_prompt_sent = false;
                return None;
            }
            if let Ok(rx) = self.debug_bp_ops.lock() {
                let mut drained = 0u64;
                while let Ok(op) = rx.try_recv() {
                    self.pending_bp_ops.push(op);
                    drained += 1;
                }
                if drained > 0 {
                    self.debug_bp_applied
                        .fetch_add(drained, std::sync::atomic::Ordering::Relaxed);
                }
            }
            while let Ok(req) = self.debug_hover_reqs.try_recv() {
                self.pending_hover_reqs.push(req);
            }
            if self.pending_hover_reqs.len() > 16 {
                let drop_n = self.pending_hover_reqs.len() - 16;
                self.pending_hover_reqs.drain(..drop_n);
            }
            if !self.pending_bp_ops.is_empty() || !self.pending_hover_reqs.is_empty() {
                return Some(String::new());
            }
            match self.answers.recv_timeout(Duration::from_millis(15)) {
                Ok(answer) => {
                    self.debug_prompt_sent = false;
                    return Some(answer);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.debug_prompt_sent = false;
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
type UrlOpenerHook = Box<dyn FnMut(&str, &[String]) -> std::result::Result<(), String> + Send>;

#[cfg(test)]
static TEST_URL_OPENER: std::sync::Mutex<Option<UrlOpenerHook>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn test_open_url(program: &str, args: &[String]) -> Option<std::result::Result<(), String>> {
    TEST_URL_OPENER
        .lock()
        .ok()
        .and_then(|mut guard| guard.as_mut().map(|hook| hook(program, args)))
}

#[cfg(test)]
pub(super) fn set_test_url_opener(hook: Option<UrlOpenerHook>) {
    if let Ok(mut guard) = TEST_URL_OPENER.lock() {
        *guard = hook;
    }
}

pub struct Worker {
    pub opening: bool,
    pub send: SyncSender<Request>,
    pub receive: Receiver<Finished>,
    pub cancel: Arc<AtomicBool>,
    /// Prompts of a running script that waits for an answer.
    pub input: Receiver<InputRequest>,
    /// Answers typed in the Command Window for those prompts.
    pub answers: mpsc::Sender<String>,
    /// Dialogs of a running script (dialog_windows.rs shows them).
    pub dialogs: Receiver<DialogTicket>,
    /// Editor open requests from `edit` in a running script.
    pub edits: Receiver<EditRequest>,
    pub fuzzy_designer: super::apps::fuzzy_designer::OpenSlot,
    pub app_designer: super::apps::app_designer::OpenSlot,
    pub dicom_browser: super::apps::dicom_browser::OpenSlot,
    pub registration_estimator: super::apps::registration_estimator::OpenSlot,
    pub camera_calibrator: super::apps::camera_calibrator::OpenSlot,
    pub volume_viewer: super::apps::volume_viewer::OpenSlot,
    pub pde_modeler: super::apps::pde_modeler::OpenSlot,
    pub mpc_designer: super::apps::mpc_designer::OpenSlot,
    pub video_viewer: super::apps::video_viewer::OpenSlot,
    pub comparison_paths: super::apps::comparison_tool::OpenSlot,
    thread: Option<std::thread::JoinHandle<()>>,
    request_context: eframe::egui::Context,
    /// Width of the command window in characters, refreshed every frame.
    pub console_width: usize,
    /// Figures a running script flushed with `drawnow` or `pause`.
    pub frames: FrameSlot,
    /// Shared `Live` published when a Block Diagram run starts on the worker.
    pub bd_live: BdLiveSlot,
    /// Interactive UI component events sent from the UI thread to the engine thread.
    pub ui_events: mpsc::Sender<matrust::engine::UiEvent>,
    /// Debugger pause/resume and breakpoint updates from the worker thread.
    pub debug_events: Receiver<DebugEvent>,
    /// Gutter breakpoint mutations queued from the UI while running or paused.
    pub debug_bp_ops: mpsc::Sender<matrust::DebugBreakpointOp>,
    /// Atomic flag set after queueing to `debug_bp_ops` so running code drains them.
    pub debug_bp_ops_pending: Arc<std::sync::atomic::AtomicBool>,
    /// Bounded read-only hover lookup requests sent from the UI while paused.
    pub debug_hover_reqs: mpsc::Sender<(u64, String)>,
}
impl Worker {
    /// Take the newest unpainted `drawnow` frame, if any.
    pub fn take_frame(&self) -> Option<matrust::engine::GraphicsFrame> {
        self.frames.lock().ok().and_then(|mut slot| slot.take())
    }
    /// Take the newly attached Block Diagram `Live`, if the worker published one.
    pub fn take_bd_live(&self) -> Option<(String, Arc<matrust::blocksim::live::Live>)> {
        self.bd_live.lock().ok().and_then(|mut slot| slot.take())
    }
    pub fn new(context: eframe::egui::Context) -> Self {
        let video_viewer = super::apps::video_viewer::OpenSlot::default();
        let open_video = video_viewer.clone();
        let comparison_paths = super::apps::comparison_tool::OpenSlot::default();
        let open_comparison = comparison_paths.clone();
        let dicom_browser = super::apps::dicom_browser::OpenSlot::default();
        let open_dicom = dicom_browser.clone();
        let registration_estimator = super::apps::registration_estimator::OpenSlot::default();
        let open_registration = registration_estimator.clone();
        let camera_calibrator = super::apps::camera_calibrator::OpenSlot::default();
        let open_camcal = camera_calibrator.clone();
        let volume_viewer = super::apps::volume_viewer::OpenSlot::default();
        let open_volume = volume_viewer.clone();
        let pde_modeler = super::apps::pde_modeler::OpenSlot::default();
        let open_pde_modeler = pde_modeler.clone();
        let mpc_designer = super::apps::mpc_designer::OpenSlot::default();
        let open_mpc = mpc_designer.clone();
        let fuzzy_designer = super::apps::fuzzy_designer::OpenSlot::default();
        let open_fuzzy = fuzzy_designer.clone();
        let app_designer = super::apps::app_designer::OpenSlot::default();
        let open_app_designer = app_designer.clone();
        let request_context = context.clone();
        let (send, requests) = mpsc::sync_channel::<Request>(1);
        let (responses, receive) = mpsc::sync_channel(1);
        // No step or output limit: Stop ends a long run; memory guards follow physical RAM.
        let mut engine = Engine::with_limits(matrust::engine::Limits::local());
        let cancel = engine.cancellation();
        let (input_requests, input) = mpsc::channel();
        let (answers, answer_receiver) = mpsc::channel();
        let (dialog_requests, dialogs) = mpsc::channel();
        let (edit_requests, edits) = mpsc::channel();
        let (ui_events, ui_events_rx) = mpsc::channel();
        let ui_events_rx = Arc::new(std::sync::Mutex::new(ui_event_queue::UiEventQueue::new(
            ui_events_rx,
        )));
        let worker_ui_events_rx = ui_events_rx.clone();
        let (debug_event_tx, debug_events) = mpsc::channel();
        let (debug_bp_ops, debug_bp_ops_rx) = mpsc::channel();
        let (debug_hover_reqs, debug_hover_reqs_rx) = mpsc::channel();
        let debug_bp_ops_rx = Arc::new(std::sync::Mutex::new(debug_bp_ops_rx));
        let worker_debug_bp_ops_rx = debug_bp_ops_rx.clone();
        let debug_bp_applied = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_debug_bp_applied = debug_bp_applied.clone();
        let debug_bp_ops_pending = matrust::debug_bp_ops_pending(&engine);
        let frames = FrameSlot::default();
        let bd_live = BdLiveSlot::default();
        let worker_bd_live = bd_live.clone();
        engine.set_host_io(Some(Box::new(CommandWindowHost {
            frames: frames.clone(),
            ui_events: ui_events_rx,
            debug_events: debug_event_tx,
            debug_bp_ops: debug_bp_ops_rx,
            debug_bp_applied,
            pending_bp_ops: Vec::new(),
            debug_hover_reqs: debug_hover_reqs_rx,
            pending_hover_reqs: Vec::new(),
            debug_prompt_sent: false,
            #[cfg(not(test))]
            bell: Bell::default(),
            requests: input_requests,
            dialogs: dialog_requests,
            edits: edit_requests,
            answers: answer_receiver,
            cancel: cancel.clone(),
            context: context.clone(),
            output: Vec::new(),
            clear: false,
        })));
        let thread = std::thread::spawn(move || {
            let mut path_warnings = engine.spath_load_saved_path();
            use matrust::engine::app_launchers::Launch;
            use matrust::session::ToolTab;
            let app_launchers = matrust::engine::app_launchers::present();
            let _video_hook = matrust::engine::implay::present(move |launch| {
                *open_video
                    .lock()
                    .map_err(|_| "Video Viewer presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::VideoViewer).record();
                Ok(())
            });
            let _dicom_hook = matrust::present_dicom_browser(move |folder| {
                *open_dicom
                    .lock()
                    .map_err(|_| "DICOM Browser presentation lock failed")? = Some(folder);
                Launch::App(ToolTab::DicomBrowser).record();
                Ok(())
            });
            let _registration_hook = matrust::engine::regest_app_hooks::present(move |launch| {
                *open_registration
                    .lock()
                    .map_err(|_| "Registration Estimator presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::RegistrationEstimator).record();
                Ok(())
            });
            let _camcal_hook = matrust::engine::camcal_app_hooks::present(move |launch| {
                *open_camcal
                    .lock()
                    .map_err(|_| "Camera Calibrator presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::CameraCalibrator).record();
                Ok(())
            });
            let _volume_hook = matrust::engine::volume_viewer_app_hooks::present(move |launch| {
                *open_volume
                    .lock()
                    .map_err(|_| "Volume Viewer presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::VolumeViewer).record();
                Ok(())
            });
            let _pde_hook = matrust::engine::pde_modeler_app_hooks::present(move |launch| {
                *open_pde_modeler
                    .lock()
                    .map_err(|_| "PDE Modeler presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::PdeModeler).record();
                Ok(())
            });
            let _mpc_hook = matrust::engine::mpc_app_hooks::present(move |source| {
                *open_mpc
                    .lock()
                    .map_err(|_| "MPC Designer presentation lock failed")? = Some(source);
                Launch::App(ToolTab::MpcDesigner).record();
                Ok(())
            });
            let _econ_hook = matrust::engine::econ_app_hooks::present(move || {
                Launch::App(ToolTab::EconometricModeler).record();
                Ok(())
            });
            let _comm_hook = matrust::engine::comm_app_hooks::present(move |app| {
                use matrust::engine::comm_app_hooks::Launch::*;
                Launch::App(match app {
                    Ber => ToolTab::BitErrorRateAnalysis,
                    Waveform => ToolTab::WirelessWaveformGenerator,
                })
                .record();
                Ok(())
            });
            let _fuzzy_hook = matrust::engine::fuzzy_app_hooks::present(move |system| {
                *open_fuzzy
                    .lock()
                    .map_err(|_| "Fuzzy designer presentation lock failed")? = Some(system);
                Launch::App(ToolTab::FuzzyLogicDesigner).record();
                Ok(())
            });
            let _app_designer_hook = matrust::engine::app_designer_model::present(move |launch| {
                *open_app_designer
                    .lock()
                    .map_err(|_| "App Designer presentation lock failed")? = Some(launch);
                Launch::App(ToolTab::AppDesigner).record();
                Ok(())
            });
            let _neural_hook = matrust::engine::neural_app_hooks::present(move |app| {
                use matrust::engine::neural_app_hooks::Launch::*;
                match app {
                    Picker => Launch::AppsHome,
                    Fitting => Launch::App(ToolTab::NeuralNetFitting),
                    PatternRecognition => Launch::App(ToolTab::NeuralNetPatternRecognition),
                    Clustering => Launch::App(ToolTab::NeuralNetClustering),
                    TimeSeries => Launch::App(ToolTab::NeuralNetTimeSeries),
                }
                .record();
                Ok(())
            });
            let _comparison_hook = matrust::engine::compare_builtin::present_comparisons(
                move |left, right, comparison| {
                    let kind = match comparison {
                        matrust::engine::compare::Comparison::Text(_) => {
                            matrust::engine::compare::ComparisonType::Text
                        }
                        matrust::engine::compare::Comparison::Binary(_) => {
                            matrust::engine::compare::ComparisonType::Binary
                        }
                        _ => matrust::engine::compare::ComparisonType::Auto,
                    };
                    *open_comparison
                        .lock()
                        .map_err(|_| "Comparison presentation lock failed")? =
                        Some((left.to_owned(), right.to_owned(), kind));
                    Launch::App(ToolTab::ComparisonTool).record();
                    Ok(())
                },
            );
            let mut documents = figure_documents::Documents::default();
            let mut bd_versions: BTreeMap<u64, (PathBuf, super::bd_view::BdDiskVersion)> =
                BTreeMap::new();
            let mut variable_revision = super::variable_edit_job::Token::default();
            let drain_debug_bp_ops =
                |engine: &mut Engine,
                 rx: &Arc<std::sync::Mutex<Receiver<matrust::DebugBreakpointOp>>>,
                 applied: &Arc<std::sync::atomic::AtomicU64>| {
                    let mut queued = Vec::new();
                    if let Ok(guard) = rx.lock() {
                        while let Ok(op) = guard.try_recv() {
                            queued.push(op);
                        }
                    }
                    let count = queued.len() as u64;
                    for op in queued {
                        let _ = matrust::debug_apply_breakpoint_op(engine, op);
                    }
                    if count > 0 {
                        applied.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
                    }
                };
            while let Ok(Request {
                job,
                theme,
                console_width,
            }) = requests.recv()
            {
                drain_debug_bp_ops(
                    &mut engine,
                    &worker_debug_bp_ops_rx,
                    &worker_debug_bp_applied,
                );
                engine.set_graphics_theme_context(theme);
                engine.set_console_width(console_width);
                engine.file_diagnostic = None;
                let figure_view_update = matches!(&job, Job::ViewFigure(_));
                let folder_job = match &job {
                    Job::ScriptViewContext(inner, _) => inner.as_ref(),
                    _ => &job,
                };
                let submitted_folder = match folder_job {
                    Job::ScriptInFolder(_, folder)
                    | Job::UnsavedDocumentInFolder(_, folder)
                    | Job::ExportAppScript(_, folder)
                    | Job::ApplyAppScript(_, folder)
                    | Job::ExportVolumeSettings(_, folder)
                    | Job::ApplyDesign(_, folder)
                    | Job::DocumentInFolder(_, _, folder)
                    | Job::SelectionInFolder(_, _, folder) => Some(folder.clone()),
                    _ => None,
                };
                // The folder the engine holds once the job's own folder was set;
                // a failed set reports no change.
                let start_folder = submitted_folder.and_then(|folder| {
                    engine.set_current_folder(&folder).ok()?;
                    engine.current_folder().map(std::path::Path::to_owned)
                });
                let start = Instant::now();
                let mut workspace_catalog = None;
                let mut recovered = None;
                let mut image_preview = None;
                let mut page_preview = None;
                let mut sample_hit = None;
                let mut block_diagram = None;
                let mut block_diagram_edit = None;
                let mut block_diagram_save = None;
                let mut block_diagram_reload = None;
                let mut block_diagram_close = None;
                let mut block_diagram_run = None;
                let mut block_diagram_open = None;
                let bd_dirty_before: BTreeMap<u64, bool> = engine
                    .blocksim_registry_mut()
                    .diagrams
                    .iter()
                    .map(|d| (d.handle.to_bits(), d.dirty))
                    .collect();
                let mut export_plan = None;
                let mut original_copy = None;
                let mut single_export = None;
                let mut export_outcome = None;
                let mut prepared_open = None;
                let mut folder_search = None;
                let mut search_open = None;
                let mut design_save = None;
                let mut script_io = None;
                let mut workspace_change = None;
                let mut variable_edit = None;
                let mut cell_replacement = None;
                let mut debug_bp_sync = None;
                let selection = match &job {
                    Job::SelectExistingFigure(request) => {
                        Some((request.key.clone(), request.ticket))
                    }
                    _ => None,
                };
                let mut detached_prepared = None;
                let (result, saved_figure) = if let Job::RootedVariable(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let finished = super::variable_edit_job::perform(
                        &mut engine,
                        &variable_revision,
                        *request,
                    );
                    let result = finished
                        .result
                        .as_ref()
                        .map(|_| Execution::default())
                        .map_err(Clone::clone);
                    variable_edit = Some(finished);
                    (result, None)
                } else if let Job::ReplaceCell(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let finished =
                        super::cell_replace_job::perform(&mut engine, &variable_revision, *request);
                    let result = finished
                        .result
                        .as_ref()
                        .map(|_| Execution::default())
                        .map_err(Clone::clone);
                    cell_replacement = Some(finished);
                    (result, None)
                } else if let Job::PrepareDetached(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let geometry = request.key.check(&engine).and_then(|()| {
                        let live = engine
                            .figures()
                            .find(|(id, _)| *id == request.key.number)
                            .unwrap()
                            .1;
                        if !live.same_snapshot(&request.original) {
                            return Err("Figure changed before display preparation".into());
                        }
                        super::figure_geometry::Geometry::prepare(
                            request.key.number,
                            live,
                            &engine.cancellation(),
                        )
                    });
                    let result = geometry
                        .as_ref()
                        .map(|_| Execution::default())
                        .map_err(Clone::clone);
                    detached_prepared = Some(super::detached_figures::Prepared {
                        request: *request,
                        geometry,
                    });
                    (result, None)
                } else if let Job::SearchFolder(request) = job {
                    folder_search = Some(text_search::perform(*request, &engine.cancellation()));
                    (Ok(Execution::default()), None)
                } else if let Job::OpenSearchResult(request) = job {
                    let SearchOpen {
                        generation,
                        query,
                        hit,
                        interaction,
                        open,
                    } = *request;
                    let scripts = open.scripts.clone();
                    let result = text_search::verify(&hit, &engine.cancellation())
                        .and_then(|()| super::open_files::prepare(open, &engine.cancellation()));
                    let existing_path = match &result {
                        Ok(super::open_files::Prepared::ExistingScript(id, _)) => scripts
                            .into_iter()
                            .find(|(candidate, _)| candidate == id)
                            .map(|(_, path)| path),
                        _ => None,
                    };
                    search_open = Some(SearchOpened {
                        generation,
                        query,
                        hit,
                        interaction,
                        existing_path,
                        result,
                    });
                    (Ok(Execution::default()), None)
                } else if let Job::PrepareOpen(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let prepared = request.prepare(&engine.cancellation());
                    let result = prepared
                        .as_ref()
                        .map(|_| Execution::default())
                        .map_err(Clone::clone);
                    prepared_open = Some(prepared);
                    (result, None)
                } else if let Job::EditWorkspace(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let result =
                        super::workspace_edit::perform(&mut engine, *request).map(|change| {
                            let output = vec![change.message()];
                            workspace_change = Some(change);
                            Execution::with_output(output, false)
                        });
                    (result, None)
                } else if let Job::ScriptIo(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    script_io = Some(super::script_io::perform(*request, &engine.cancellation()));
                    (Ok(Execution::default()), None)
                } else if let Job::SaveDesign(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    design_save = Some(super::designer_output::save(
                        *request,
                        &engine.cancellation(),
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramSnapshot(name, since) = job {
                    block_diagram = Some(engine.blocksim_snapshot(name.as_deref(), since));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramEdit(model, statements) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_edit =
                        Some(run_block_diagram_edit(&mut engine, &model, &statements));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramRun(model) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let result = match engine.blocksim_live(&model) {
                        Ok(live) => {
                            live.arm_for_start();
                            if let Ok(mut slot) = worker_bd_live.lock() {
                                *slot = Some((model.clone(), live.clone()));
                            }
                            context.request_repaint_of(eframe::egui::ViewportId::ROOT);
                            let cmd = format!(
                                "set_param({}, 'SimulationCommand', 'start');",
                                super::bd_edit::matlab_char(&model)
                            );
                            let res = engine.execute(&cmd);
                            live.disarm();
                            let output_lines: &[String] = match &res {
                                Ok(exec) => exec.output.as_slice(),
                                Err(_) => engine.failed_output.output.as_slice(),
                            };
                            let warnings: Vec<String> = output_lines
                                .iter()
                                .filter_map(|line| {
                                    let trimmed = line.trim();
                                    trimmed
                                        .strip_prefix("Warning:")
                                        .map(|rest| rest.trim().to_string())
                                        .filter(|s| !s.is_empty())
                                })
                                .collect();
                            let stopped = live.stop.load(std::sync::atomic::Ordering::Acquire);
                            let logs = if res.is_ok() {
                                engine.blocksim_last_logs(&model)
                            } else {
                                None
                            };
                            let (run_err, worker_res) = match res {
                                Ok(exec) => (None, Ok(exec)),
                                // The warnings before the error stay readable.
                                Err(err) => {
                                    (Some(err), Ok(std::mem::take(&mut engine.failed_output)))
                                }
                            };
                            block_diagram_run = Some(super::bd_run::RunFinished {
                                model,
                                live: Some(live),
                                logs,
                                warnings,
                                error: run_err,
                                stopped,
                            });
                            worker_res
                        }
                        Err(err) => {
                            block_diagram_run = Some(super::bd_run::RunFinished {
                                model,
                                live: None,
                                logs: None,
                                warnings: Vec::new(),
                                error: Some(err),
                                stopped: false,
                            });
                            Ok(Execution::default())
                        }
                    };
                    (result, None)
                } else if matches!(job, Job::BlockDiagramNew) {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let reg = engine.blocksim_registry_mut();
                    let name = reg.untitled_name();
                    block_diagram_open = Some(reg.new_model(&name).map(|m| {
                        let handle = reg.diagrams[m].handle;
                        reg.note_open(m);
                        let snapshot = reg.snapshot(Some(&name), 0);
                        super::bd_convert::BdOpenOutcome {
                            status: format!("Created new model '{name}'"),
                            model: name,
                            adopted_handle: Some(handle),
                            snapshot,
                            warnings: Vec::new(),
                            activate: true,
                        }
                    }));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramExample(index) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let outcome = match super::bd_view::demo_build_script(index) {
                        Some((title, model_name, script)) => engine.execute(&script).map(|_| {
                            let reg = engine.blocksim_registry_mut();
                            let adopted_handle = reg.model_index(model_name).map(|m| {
                                reg.note_open(m);
                                reg.diagrams[m].handle
                            });
                            let snapshot = reg.snapshot(Some(model_name), 0);
                            super::bd_convert::BdOpenOutcome {
                                status: format!("Opened example '{title}'"),
                                model: model_name.to_string(),
                                adopted_handle,
                                snapshot,
                                warnings: Vec::new(),
                                activate: true,
                            }
                        }),
                        None => Err(format!("Unknown block diagram example #{index}.")),
                    };
                    block_diagram_open = Some(outcome);
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramOpen(path, activate) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let cancel = engine.cancellation();
                    block_diagram_open = Some(super::bd_convert::open_into_registry(
                        &path,
                        &mut engine,
                        activate,
                        &cancel,
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramAddFilter(active_model, block, summary) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_open = Some(super::bd_convert::add_filter_into_registry(
                        engine.blocksim_registry_mut(),
                        active_model.as_deref(),
                        &block,
                        &summary,
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramSave(model, kind) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_save = Some(super::bd_app::perform_bd_save(
                        &mut engine,
                        &model,
                        kind,
                        &mut bd_versions,
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramReload(model, path) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_reload = Some(super::bd_app::perform_bd_reload(
                        &mut engine,
                        &model,
                        &path,
                        &mut bd_versions,
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramCloseIfClean(model) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_close = Some(super::bd_app::perform_bd_close_if_clean(
                        &mut engine,
                        &model,
                        &mut bd_versions,
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramDiscardOpen(handle_bits, keep_model) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    engine.blocksim_discard_handle(f64::from_bits(handle_bits));
                    bd_versions.remove(&handle_bits);
                    block_diagram = Some(engine.blocksim_snapshot(keep_model.as_deref(), 0));
                    (Ok(Execution::default()), None)
                } else if let Job::BlockDiagramRestoreLegacy(legacy) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    block_diagram_open = Some(super::bd_app::perform_bd_restore_legacy(
                        &mut engine,
                        &legacy,
                        &mut bd_versions,
                    ));
                    (Ok(Execution::default()), None)
                } else if matches!(
                    &job,
                    Job::OpenImage(_)
                        | Job::OpenEps(..)
                        | Job::OpenPagedImage(..)
                        | Job::ImagePage(_)
                ) {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let side = context.input(|i| i.max_texture_side);
                    let cancel = engine.cancellation();
                    let loaded = match job {
                        Job::OpenPagedImage(path, index) => {
                            super::image_pages::open(&path, index, side, &cancel)
                                .map_err(|error| super::image_load::open_error(&path, error))
                                .map(|(image, page)| (image, Some(page)))
                        }
                        Job::ImagePage(page) => {
                            super::image_pages::render(page.document, page.index, side, &cancel)
                                .map(|(image, page)| (image, Some(page)))
                        }
                        Job::OpenEps(path, renderer) => {
                            super::eps_load::load(&path, &renderer, side, &cancel)
                                .map_err(|error| super::image_load::open_error(&path, error))
                                .map(|image| (image, None))
                        }
                        Job::OpenImage(path) => {
                            let load = if path
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
                            {
                                super::svg_load::load
                            } else {
                                super::image_load::load
                            };
                            load(&path, side, &cancel)
                                .map_err(|error| super::image_load::open_error(&path, error))
                                .map(|image| (image, None))
                        }
                        _ => unreachable!(),
                    };
                    let result = loaded.map(|(preview, page)| {
                        let message =
                            format!("Opened image {}", crate::path_label::display(&preview.path));
                        image_preview = Some(preview);
                        page_preview = page;
                        Execution::with_output(vec![message], false)
                    });
                    (result, None)
                } else if matches!(&job, Job::CopyPreview(_) | Job::CopyFigure(_)) {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let (prepared, message) = match job {
                        Job::CopyPreview(pixels) => (
                            super::image_export::clipboard(&pixels, &engine.cancellation()),
                            "Sent preview image to clipboard",
                        ),
                        Job::CopyFigure(request) => (
                            super::figure_copy::prepare_in_theme(
                                &request,
                                theme,
                                &engine.cancellation(),
                            ),
                            "Sent figure image to clipboard",
                        ),
                        _ => unreachable!(),
                    };
                    let result = prepared.map(|image| {
                        context.copy_image(image);
                        Execution::with_output(vec![message.into()], false)
                    });
                    (result, None)
                } else if let Job::SingleExport(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    single_export = Some(super::single_export::perform(
                        *request,
                        theme,
                        &engine.cancellation(),
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::OriginalCopy(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    original_copy = Some(super::original_copy::perform(
                        *request,
                        &engine.cancellation(),
                    ));
                    (Ok(Execution::default()), None)
                } else if let Job::PrepareExportBatch(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let result = super::export_batch::prepare(*request, &engine.cancellation())
                        .map(|mut plan| {
                            plan.theme = theme;
                            export_plan = Some(plan);
                            Execution::default()
                        });
                    (result, None)
                } else if let Job::ExportBatch(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let outcome =
                        super::export_batch::run(*request, &engine.cancellation(), || {
                            context.request_repaint_of(eframe::egui::ViewportId::ROOT)
                        });
                    let result = outcome.error.clone().map_or_else(
                        || {
                            Ok(Execution::with_output(
                                vec![format!("Exported {} figures", outcome.completed)],
                                false,
                            ))
                        },
                        Err,
                    );
                    export_outcome = Some(outcome);
                    (result, None)
                } else if let Job::PickSample(request) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let result = request
                        .axes
                        .nearest_sample(request.query, &engine.cancellation())
                        .map(|hit| {
                            sample_hit = hit;
                            Execution::default()
                        });
                    (result, None)
                } else if let Job::InspectWorkspace(path) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let result =
                        files::inspect_workspace(&path, &engine.cancellation()).map(|catalog| {
                            let count = catalog.variables().len();
                            workspace_catalog = Some(catalog);
                            Execution::with_output(
                                vec![format!(
                                    "Inspected {count} variables in {}",
                                    crate::path_label::display(&path)
                                )],
                                false,
                            )
                        });
                    (result, None)
                } else if let Job::RestoreSession(path, manifest, workspace) = job {
                    let report = manifest.map_or_else(
                        matrust::session::figures::FigureRestoration::empty,
                        |manifest| {
                            matrust::session::figures::restore_figures(
                                &path,
                                &manifest,
                                &engine.cancellation(),
                            )
                        },
                    );
                    let views = report
                        .figures
                        .figures
                        .iter()
                        .filter_map(|d| d.view.clone().map(|v| (d.id, v)))
                        .collect();
                    let count = report.figures.figures.len();
                    let mut windows: BTreeMap<_, _> = report
                        .figures
                        .figures
                        .iter()
                        .filter_map(|doc| {
                            doc.window.clone().map(|window| {
                                (
                                    doc.id,
                                    super::figure_recovery::Placement {
                                        identity: doc.figure.identity.clone(),
                                        window,
                                    },
                                )
                            })
                        })
                        .collect();
                    let mut bindings = report.workspace_bindings().clone();
                    let mut warnings = report.warnings;
                    let placement_notes = report.placement_notes;
                    let result = documents.restore(&mut engine, report.figures).map(|_| {
                        Execution::with_output(
                            vec![format!(
                                "Recovered {count} open figures from the last checkpoint."
                            )],
                            false,
                        )
                    });
                    if let Err(error) = &result {
                        bindings.detach_all();
                        windows.clear();
                        warnings.push(error.clone());
                    }
                    // A decoded reference alone is insufficient: only identities actually
                    // admitted by Documents::restore may leave this worker.
                    windows.retain(|id, p| {
                        engine.figures().any(|(live_id, f)| {
                            live_id == *id && p.identity.same_object(&f.identity)
                        })
                    });
                    let mut result = result;
                    if let Some(manifest) = workspace {
                        match matrust::session::workspace::restore_with_figures(
                            &path,
                            &manifest,
                            &bindings,
                            &engine.cancellation(),
                        )
                        .and_then(|restored| {
                            warnings.extend(restored.warnings);
                            let values = restored.values;
                            let count = values.len();
                            engine.merge_workspace(values)?;
                            Ok(count)
                        }) {
                            Ok(count) => {
                                if let Ok(execution) = &mut result {
                                    execution.output.push(format!("Recovered {count} workspace variables from the last checkpoint."));
                                    execution.output.extend(manifest.skipped_note());
                                }
                            }
                            Err(error) => warnings.push(format!("Workspace: {error}")),
                        }
                    }
                    recovered = Some(RecoveredFigures {
                        views,
                        warnings,
                        windows,
                        placement_notes,
                    });
                    (result, None)
                } else if matches!(job, Job::DrainUiEvents) {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let mut out = Execution::default();
                    let mut run_result: Result<()> = Ok(());
                    loop {
                        let next = worker_ui_events_rx
                            .lock()
                            .ok()
                            .and_then(|mut queue| queue.try_next());
                        let Some(ev) = next else {
                            break;
                        };
                        if let Err(err) =
                            matrust::engine::dispatch_ui_event_or_warn(&mut engine, ev, &mut out)
                        {
                            run_result = Err(err);
                            break;
                        }
                    }
                    (run_result.map(|()| out), None)
                } else if let Job::DebugBreakpoints(ops) = job {
                    engine.diagnostic = None;
                    engine.failed_output = Execution::default();
                    let mut sync = DebugBpSyncResult::default();
                    for op in ops {
                        let set_target = match &op {
                            matrust::DebugBreakpointOp::Set { file, line, .. } => {
                                Some((file.clone(), *line))
                            }
                            _ => None,
                        };
                        if let Err(err) = matrust::debug_apply_breakpoint_op(&mut engine, op) {
                            if let Some(target) = set_target
                                && err.contains("No executable line")
                            {
                                sync.rejected.push(target);
                            }
                            sync.error = Some(err);
                        }
                    }
                    debug_bp_sync = Some(sync);
                    (Ok(Execution::default()), None)
                } else {
                    documents.perform(&mut engine, job)
                };
                drain_debug_bp_ops(
                    &mut engine,
                    &worker_debug_bp_ops_rx,
                    &worker_debug_bp_applied,
                );
                let selected_existing =
                    selection.map(|(key, ticket)| super::figure_target::Acknowledgement {
                        key,
                        ticket,
                        accepted: result.is_ok(),
                    });
                // Every completed job invalidates earlier requests, including remove/rebind
                // to exactly the same immutable root within one script.
                variable_revision = super::variable_edit_job::Token::default();
                let mut result = result;
                let mut partial_output = std::mem::take(&mut engine.failed_output);
                // Deliver startup warnings once, including when the first job fails.
                if let Ok(execution) = &mut result {
                    execution.output.splice(0..0, path_warnings.drain(..));
                    keep_newest_output(&mut execution.output);
                } else {
                    partial_output.output.splice(0..0, path_warnings.drain(..));
                }
                keep_newest_output(&mut partial_output.output);
                let current_folder = start_folder.and_then(|started| {
                    let current = engine.current_folder()?;
                    (current != started).then(|| current.to_owned())
                });
                super::bd_app::sync_bd_versions(&mut engine, &bd_dirty_before, &mut bd_versions);
                let reply = Finished {
                    app_launches: app_launchers.take(),
                    mpc_catalogue: matrust::engine::mpc_app_hooks::catalogue(&engine),
                    fuzzy_catalogue: matrust::engine::fuzzy_app_hooks::catalogue(&engine),
                    registration_catalogue: matrust::engine::regest_app_hooks::catalogue(&engine),
                    profiler_viewer: engine.take_profiler_viewer(),
                    current_folder,
                    display: engine.display,
                    folder_search,
                    search_open,
                    variable_revision: variable_revision.clone(),
                    variable_edit,
                    cell_replacement,
                    detached_prepared,
                    selected_existing,
                    design_save,
                    workspace_change,
                    script_io,
                    prepared_open,
                    export_plan,
                    original_copy,
                    single_export,
                    export_outcome,
                    sample_hit,
                    image_preview,
                    page_preview,
                    figures: engine.figures().map(|(id, f)| (id, f.clone())).collect(),
                    recovered,
                    diagnostic: engine.diagnostic.take(),
                    file_diagnostic: engine.file_diagnostic.take(),
                    partial_output,
                    result,
                    vars: engine.workspace(),
                    object_classes: engine.object_classes(),
                    figure: engine.figure.clone(),
                    figure_ids: engine.figure_ids(),
                    current_figure: engine.current_figure,
                    figure_view_update,
                    figure_documents: documents.statuses(),
                    figure_history: documents.history_counts(),
                    saved_figure,
                    reloaded_figure: documents.take_reloaded(),
                    figure_conflict: documents.take_conflict(),
                    workspace_catalog,
                    elapsed: start.elapsed(),
                    ui_snapshot: matrust::engine::capture_ui_snapshot(&engine),
                    pointer_policies: matrust::engine::figure_pointer_policies(&engine),
                    debug_bp_sync,
                    breakpoints: matrust::debug_breakpoints(&engine),
                    block_revision: engine.blocksim_snapshot(None, 0).revision,
                    dirty_block_models: engine
                        .blocksim_registry_mut()
                        .diagrams
                        .iter()
                        .filter(|d| d.dirty)
                        .map(|d| DirtyBlockModel {
                            name: d.name.clone(),
                            file: d.file.clone(),
                        })
                        .collect(),
                    block_diagram,
                    block_diagram_edit,
                    block_diagram_save,
                    block_diagram_reload,
                    block_diagram_close,
                    block_diagram_run,
                    block_diagram_open,
                    debug_bp_applied: worker_debug_bp_applied
                        .load(std::sync::atomic::Ordering::Relaxed),
                };
                if responses.send(reply).is_err() {
                    break;
                }
                context.request_repaint_of(eframe::egui::ViewportId::ROOT);
            }
        });
        Self {
            opening: false,
            send,
            receive,
            cancel,
            input,
            answers,
            dialogs,
            edits,
            fuzzy_designer,
            app_designer,
            mpc_designer,
            video_viewer,
            dicom_browser,
            registration_estimator,
            camera_calibrator,
            volume_viewer,
            pde_modeler,
            comparison_paths,
            thread: Some(thread),
            request_context,
            console_width: matrust::display_format::DEFAULT_WIDTH,
            frames,
            bd_live,
            ui_events,
            debug_events,
            debug_bp_ops,
            debug_bp_ops_pending,
            debug_hover_reqs,
        }
    }
    pub fn theme(&self) -> matrust::plot::BaseTheme {
        super::figure_view::host_theme(&self.request_context)
    }
    pub fn request(&self, job: Job) -> Request {
        Request {
            job,
            theme: self.theme(),
            console_width: self.console_width,
        }
    }
    /// Release native results and let the worker finish before graphics/runtime
    /// teardown. Disconnect both channels so an unread response cannot block join.
    pub fn shutdown(&mut self) {
        if self.thread.is_none() {
            return;
        }
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (send, _) = mpsc::sync_channel(0);
        let (_, receive) = mpsc::sync_channel(0);
        drop(std::mem::replace(&mut self.send, send));
        drop(std::mem::replace(&mut self.receive, receive));
        if let Some(thread) = self.thread.take()
            && (!self.opening || thread.is_finished())
        {
            let _ = thread.join();
        }
        // A preflight OS read may not be interruptible. Its channels are now
        // disconnected; the owned worker exits when that call returns, without
        // retaining a native preview or blocking window teardown.
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod opening_shutdown_tests {
    use super::*;
    #[test]
    fn file_preflight_shutdown_disconnects_without_joining_a_blocked_read() {
        let (release, gate) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            gate.recv_timeout(Duration::from_secs(2)).unwrap();
            finished.send(()).unwrap();
        });
        let (send, _requests) = mpsc::sync_channel(1);
        let (_responses, receive) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let (_input_requests, input) = mpsc::channel();
        let (answers, _answer_receiver) = mpsc::channel();
        let (_dialog_requests, dialogs) = mpsc::channel();
        let (_edit_requests, edits) = mpsc::channel();
        let mut worker = Worker {
            fuzzy_designer: Default::default(),
            app_designer: Default::default(),
            mpc_designer: Default::default(),
            video_viewer: Default::default(),
            dicom_browser: Default::default(),
            registration_estimator: Default::default(),
            camera_calibrator: Default::default(),
            volume_viewer: Default::default(),
            pde_modeler: Default::default(),
            comparison_paths: Default::default(),
            opening: true,
            send,
            receive,
            cancel: cancel.clone(),
            input,
            answers,
            dialogs,
            edits,
            thread: Some(thread),
            request_context: eframe::egui::Context::default(),
            console_width: matrust::display_format::DEFAULT_WIDTH,
            frames: FrameSlot::default(),
            bd_live: BdLiveSlot::default(),
            ui_events: mpsc::channel().0,
            debug_events: mpsc::channel().1,
            debug_bp_ops: mpsc::channel().0,
            debug_bp_ops_pending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            debug_hover_reqs: mpsc::channel().0,
        };
        worker.shutdown();
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
        assert!(worker.thread.is_none());
        // This send only succeeds if shutdown returned before the blocked read
        // was released. Then explicitly await termination so the test leaks none.
        release.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}
/// Output entries and bytes one run hands to the Command Window.
const SHOWN_ENTRIES: usize = 20_000;
const SHOWN_BYTES: usize = 32 * 1024 * 1024;
/// Runs have no output limit; keep the Command Window responsive by showing the newest
/// output only, after one line that counts the entries left out.
pub(super) fn keep_newest_output(output: &mut Vec<String>) {
    let mut kept = 0;
    let mut bytes = 0usize;
    for entry in output.iter().rev() {
        if kept == SHOWN_ENTRIES || bytes.saturating_add(entry.len()) > SHOWN_BYTES {
            break;
        }
        bytes += entry.len();
        kept += 1;
    }
    if kept == output.len() || (kept + 1 == output.len() && omitted_lines(&output[0]).is_some()) {
        return;
    }
    let mut hidden_lines = 0;
    if kept == 0 {
        // One entry larger than the whole window: keep its last whole lines.
        let last = output.last_mut().unwrap();
        let cut = last.len() - SHOWN_BYTES;
        let start = match memchr::memchr(b'\n', &last.as_bytes()[cut..]) {
            Some(i) => cut + i + 1,
            // One line longer than the window: keep its end from a character boundary.
            None => (cut..last.len())
                .find(|&i| last.is_char_boundary(i))
                .unwrap_or(last.len()),
        };
        hidden_lines = last[..start].matches('\n').count();
        last.drain(..start);
        kept = 1;
    }
    let hidden = output.len() - kept;
    hidden_lines += output[..hidden]
        .iter()
        .map(|entry| omitted_lines(entry).unwrap_or_else(|| entry.lines().count().max(1)))
        .sum::<usize>();
    output.drain(..hidden);
    output.insert(
        0,
        format!("... {hidden_lines} earlier output lines not shown"),
    );
}
fn omitted_lines(entry: &str) -> Option<usize> {
    entry
        .strip_prefix("... ")?
        .strip_suffix(" earlier output lines not shown")?
        .parse()
        .ok()
}
fn figure_snapshot(engine: &Engine, view: Option<[f64; 4]>) -> Result<Figure> {
    let mut figure = engine.figure.clone().ok_or("No figure to save or export")?;
    if let Some([a, b, c, d]) = view {
        matrust::plot::validate_limits([a, b])?;
        matrust::plot::validate_limits([c, d])?;
        figure.xlim = Some([a, b]);
        figure.ylim = Some([c, d]);
    }
    Ok(figure)
}
pub(crate) fn perform(engine: &mut Engine, job: Job) -> Result<Execution> {
    let view_only = matches!(&job, Job::ViewFigure(_));
    engine.diagnostic = None;
    engine.failed_output = Execution::default();
    let message = match job {
        Job::RoiActions(actions) => {
            let mut out = Execution::default();
            for action in actions {
                matrust::engine::apply_roi_action(engine, action, &mut out)?;
            }
            return Ok(out);
        }
        Job::PrepareDetached(_) => {
            return Err("Display preparation requires the worker response channel".into());
        }
        Job::SelectExistingFigure(request) => {
            request.key.check(engine)?;
            engine.select_figure(request.key.number)?;
            return Ok(Execution::default());
        }
        Job::CloseExistingFigure(key) => {
            engine.close_existing_figure(key.number, &key.identity)?;
            return Ok(Execution::default());
        }
        Job::OpenFigureOrSelect(..)
        | Job::ScriptViewContext(..)
        | Job::ReloadFigure(..)
        | Job::SaveFigureConfirmed(..)
        | Job::UndoFigure(..)
        | Job::RedoFigure(..) => {
            return Err("Protected figure operation requires document tracking".into());
        }
        Job::RestoreSession(..) => {
            return Err("Figure recovery requires the worker response channel".into());
        }
        Job::InspectWorkspace(_) | Job::PickSample(_) => {
            return Err("Workspace inspection requires the worker response channel".into());
        }
        Job::RootedVariable(_)
        | Job::ReplaceCell(_)
        | Job::EditWorkspace(_)
        | Job::ScriptIo(_)
        | Job::BlockDiagramSnapshot(..)
        | Job::BlockDiagramEdit(..)
        | Job::BlockDiagramRun(..)
        | Job::BlockDiagramNew
        | Job::BlockDiagramExample(_)
        | Job::BlockDiagramOpen(..)
        | Job::BlockDiagramAddFilter(..)
        | Job::BlockDiagramSave(..)
        | Job::BlockDiagramReload(..)
        | Job::BlockDiagramCloseIfClean(..)
        | Job::BlockDiagramDiscardOpen(..)
        | Job::BlockDiagramRestoreLegacy(..)
        | Job::SaveDesign(_)
        | Job::SearchFolder(_)
        | Job::DrainUiEvents
        | Job::DebugBreakpoints(_)
        | Job::OpenSearchResult(_)
        | Job::PrepareOpen(_)
        | Job::OriginalCopy(_)
        | Job::SingleExport(_)
        | Job::PrepareExportBatch(_)
        | Job::ExportBatch(_) => {
            return Err("Batch export requires the worker response channel".into());
        }
        Job::OpenImage(_)
        | Job::OpenEps(..)
        | Job::OpenPagedImage(..)
        | Job::ImagePage(_)
        | Job::CopyPreview(_)
        | Job::CopyFigure(_) => {
            return Err("Image preview requires the worker response channel".into());
        }
        Job::LoadSelectedWorkspace(catalog, names) => {
            let retained = engine
                .workspace()
                .iter()
                .filter(|(name, _)| !names.contains(*name))
                .map(|(_, m)| m.bytes() as u64)
                .sum::<u64>();
            let incoming = catalog
                .variables()
                .filter(|v| names.contains(&v.name))
                .try_fold(0u64, |n, v| {
                    n.checked_add(v.storage_bytes().unwrap_or(u64::MAX))
                })
                .ok_or("Selected workspace size overflow")?;
            if retained.saturating_add(incoming) > 256 * 1024 * 1024 {
                return Err("Selection plus existing variables exceeds 256 MiB; clear unused variables or select fewer".into());
            }
            let variables = files::load_selected_arrays(&catalog, &names, &engine.cancellation())?;
            let count = variables.len();
            engine.merge_workspace(variables)?;
            format!(
                "Loaded {count} selected variables from {}",
                crate::path_label::display(catalog.path())
            )
        }
        #[cfg(test)]
        Job::Script(source) => return engine.execute(&source),
        Job::ScriptInFolder(source, folder) => {
            engine.set_current_folder(&folder)?;
            return engine.execute(&source);
        }
        Job::UnsavedDocumentInFolder(source, folder) => {
            engine.set_current_folder(&folder)?;
            return engine.execute_script(&source);
        }
        Job::ExportAppScript(source, folder) => {
            engine.set_current_folder(&folder)?;
            return super::apps::execute_export(engine, &source);
        }
        Job::ApplyAppScript(source, folder) => {
            engine.set_current_folder(&folder)?;
            return super::apps::execute_apply(engine, &source);
        }
        Job::ExportVolumeSettings(settings, folder) => {
            engine.set_current_folder(&folder)?;
            return settings.execute(engine);
        }
        Job::ApplyDesign(source, folder) => {
            let mut candidate = engine.clone();
            candidate.set_current_folder(&folder)?;
            let output = candidate.execute(&source)?;
            matrust::dsp::check_cancel(&engine.cancellation())?;
            *engine = candidate;
            return Ok(output);
        }
        Job::DocumentInFolder(source, path, folder) => {
            engine.set_current_folder(&folder)?;
            return engine.execute_document(&source, &path);
        }
        Job::SelectionInFolder(source, range, folder) => {
            engine.set_current_folder(&folder)?;
            return engine.execute_selection(&source, range);
        }
        #[cfg(test)]
        Job::SetCell(name, row, col, value) => {
            let matrix = engine
                .array(&name)
                .ok_or("Variable no longer exists")?
                .with_scalar(row, col, value, &engine.cancellation())?;
            engine.merge_workspace(BTreeMap::from([(name.clone(), matrix)]))?;
            format!("{name}({},{}) = {value}", row + 1, col + 1)
        }
        Job::SaveWorkspace(path) => {
            files::save_array_workspace(&path, &engine.workspace(), &engine.cancellation())?;
            format!("Saved workspace {}", crate::path_label::display(&path))
        }
        Job::SaveWorkspaceV73(path) => {
            files::save_array_workspace_v73(&path, &engine.workspace(), &engine.cancellation())?;
            format!("Saved v7.3 workspace {}", crate::path_label::display(&path))
        }
        Job::ExportVariable(path, name) => {
            files::write_array_csv(
                &path,
                &engine.array(&name).ok_or("Select a workspace variable")?,
                &engine.cancellation(),
            )?;
            format!("Saved {}", crate::path_label::display(&path))
        }
        Job::OpenFigure(path) => {
            let ids = engine.figure_ids();
            if ids.len() >= 16 {
                return Err("At most 16 figures can be open; close unused figures".into());
            }
            let figure = files::load_figure(&path)?;
            let id = (1..=17).find(|id| !ids.contains(id)).unwrap();
            engine.select_figure(id)?;
            engine.figure = Some(figure);
            let details = if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("fig"))
            {
                " (MATLAB 2-D data/styles imported; fonts and unspecified marker sizes use MatRust defaults; normalized axes positions are retained; callbacks are not executed)"
            } else {
                ""
            };
            format!(
                "Opened figure {}{details}",
                crate::path_label::display(&path)
            )
        }
        Job::NewLayout(grid) => {
            let figure = Figure::tiled_layout(grid)?;
            let ids = engine.figure_ids();
            let id = (1..=17).find(|n| !ids.contains(n)).unwrap();
            engine.select_figure(id)?;
            engine.figure = Some(figure);
            format!("Created tiled layout in figure {id}")
        }
        Job::PlotData(request) => {
            let id = request.create(engine)?;
            format!("Created workspace plot in figure {id}")
        }
        Job::EditFigure(edit) | Job::ViewFigure(edit) => {
            if engine.current_figure != edit.id
                || !engine
                    .figure
                    .as_ref()
                    .is_some_and(|f| f.same_snapshot(&edit.original))
            {
                return Err("Figure changed while its properties were open. Cancel and reopen Properties to edit the current figure.".into());
            }
            edit.updated.validate()?;
            if edit.view_before.is_some() {
                with_history_view(&edit.original, edit.view_before)?;
            }
            engine.figure = Some(edit.updated);
            if view_only {
                // Turning a surface or choosing a tile is no edit to report.
                return Ok(Execution::default());
            }
            format!("Updated properties of figure {}", edit.id)
        }
        Job::SaveFigure(path, view) => {
            let figure = figure_snapshot(engine, view)?;
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("fig"))
            {
                files::save_matlab_figure_with_theme(
                    &path,
                    &figure,
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            } else {
                files::save_figure(&path, &figure)?;
            }
            format!(
                "Saved editable figure {}",
                crate::path_label::display(&path)
            )
        }
        Job::SaveFigureById(id, path, view) => {
            let mut figure = engine
                .figures()
                .find(|(n, _)| *n == id)
                .map(|(_, f)| f.clone())
                .ok_or("Figure no longer exists")?;
            if let Some([a, b, c, d]) = view {
                figure.xlim = Some([a, b]);
                figure.ylim = Some([c, d]);
            }
            figure.validate()?;
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("fig"))
            {
                files::save_matlab_figure_with_theme(
                    &path,
                    &figure,
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            } else {
                files::save_figure(&path, &figure)?;
            }
            format!(
                "Saved editable figure {}",
                crate::path_label::display(&path)
            )
        }
        #[cfg(test)]
        Job::ExportFigure(path, view) => {
            let figure = figure_snapshot(engine, view)?;
            if path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("csv"))
            {
                files::write_figure_csv(&path, &figure)?;
            } else {
                matrust::export::export_figure_in_theme_with_cancel(
                    &figure,
                    &path,
                    [1440, 840],
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            }
            format!("Exported {}", crate::path_label::display(&path))
        }
        Job::ExportSnapshot(request) => {
            if engine
                .cancellation()
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err("Cancelled".into());
            }
            if request
                .path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("csv"))
            {
                files::write_figure_csv_with_cancel(
                    &request.path,
                    &request.figure,
                    &engine.cancellation(),
                )?;
            } else if request
                .path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("m"))
            {
                files::write_matlab_plot_reconstruction_with_theme(
                    &request.path,
                    &request.figure,
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            } else if let Some(canvas) = request.vector {
                matrust::export::export_vector_in_theme_with_cancel(
                    &request.figure,
                    &request.path,
                    canvas,
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            } else {
                matrust::export::export_figure_in_theme_with_cancel(
                    &request.figure,
                    &request.path,
                    [request.width, request.height],
                    engine.graphics_theme_context(),
                    &engine.cancellation(),
                )?;
            }
            format!("Exported {}", crate::path_label::display(&request.path))
        }
        Job::ExportPreview(request) => {
            super::image_export::save(&request, &engine.cancellation())?;
            format!(
                "Saved preview to {}",
                crate::path_label::display(&request.path)
            )
        }
    };
    Ok(Execution::with_output(vec![message], false))
}

#[cfg(test)]
mod figure_tests {
    use super::*;
    #[test]
    fn selected_mat_import_is_transactional_and_preflights_existing_workspace() {
        use std::collections::BTreeSet;
        let mut engine = Engine::default();
        engine
            .variables
            .insert("compact".into(), Matrix::scalar(99.));
        let original = engine.variables["compact"].clone();
        let catalog = files::inspect_workspace(
            std::path::Path::new("tests/fixtures/mat/mat-import-v7.mat"),
            &engine.cancellation(),
        )
        .unwrap();
        assert!(
            perform(
                &mut engine,
                Job::LoadSelectedWorkspace(
                    Box::new(catalog.clone()),
                    // A missing name fails the whole selection (too_precise loads as int64 now).
                    BTreeSet::from(["compact".into(), "no_such_variable".into()])
                )
            )
            .is_err()
        );
        assert_eq!(engine.variables["compact"].data(), original.data());
        perform(
            &mut engine,
            Job::LoadSelectedWorkspace(
                Box::new(catalog.clone()),
                BTreeSet::from(["compact".into()]),
            ),
        )
        .unwrap();
        assert_eq!(engine.variables["compact"].data(), &[7.]);
        engine.variables.clear();
        let large = Matrix::filled(16 * 1024 * 1024, 1, 0.).unwrap();
        engine.variables.insert("d".into(), large.clone());
        engine.variables.insert("keep".into(), large);
        assert!(
            perform(
                &mut engine,
                Job::LoadSelectedWorkspace(
                    Box::new(catalog.clone()),
                    BTreeSet::from(["compact".into()])
                )
            )
            .unwrap_err()
            .contains("existing variables")
        );
        assert_eq!(engine.variables.len(), 2);
        perform(
            &mut engine,
            Job::LoadSelectedWorkspace(Box::new(catalog), BTreeSet::from(["d".into()])),
        )
        .unwrap();
        assert_eq!(engine.variables["d"].len(), 6);
        assert_eq!(engine.variables["keep"].len(), 16 * 1024 * 1024);
    }
    #[test]
    fn visibility_edits_preserve_manual_zoom_and_saved_hidden_data() {
        let mut engine = Engine::default();
        engine
            .execute("plot([1 2 3],[1 2 3], [1 2 3],[100 200 300]);")
            .unwrap();
        let original = engine.figure.clone().unwrap();
        let mut updated = original.clone();
        updated.series[1].visible = false;
        let mut edit = FigureEdit {
            view_before: None,
            id: 1,
            original: original.clone(),
            updated: updated.clone(),
        };
        edit.preserve_manual_view(Some([1.25, 2.5, 0., 50.]), [false, true]);
        assert_eq!(edit.updated.xlim, Some([1.25, 2.5]));
        assert!(edit.updated.ylim.is_none());
        perform(&mut engine, Job::EditFigure(Box::new(edit))).unwrap();
        assert_eq!(
            engine.figure.as_ref().unwrap().bounds(),
            ([1.25, 2.5], [1., 3.])
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("visibility.mfig");
        perform(&mut engine, Job::SaveFigure(path.clone(), None)).unwrap();
        let f = files::load_figure(&path).unwrap();
        assert!(!f.series[1].visible);
        assert_eq!(f.series[1].points, original.series[1].points);
        let mut edit = FigureEdit {
            view_before: None,
            id: 1,
            original,
            updated,
        };
        edit.updated.xlim = Some([1., 10.]);
        edit.preserve_manual_view(Some([1.25, 2.5, 0., 50.]), [false, true]);
        assert_eq!(edit.updated.xlim, Some([1., 10.]));
    }
    #[test]
    fn position_edit_preserves_manual_zoom_rejects_stale_edits_and_saves() {
        let mut engine = Engine::default();
        engine
            .execute("plot(1:100);title('Keep samples');")
            .unwrap();
        let original = engine.figure.clone().unwrap();
        let mut updated = original.clone();
        updated.reposition_axes([0.15, 0.2, 0.7, 0.6]).unwrap();
        let mut edit = FigureEdit {
            view_before: None,
            id: 1,
            original: original.clone(),
            updated: updated.clone(),
        };
        edit.preserve_manual_view(Some([20., 40., 10., 60.]), [false, true]);
        assert_eq!(edit.updated.xlim, Some([20., 40.]));
        assert!(edit.updated.ylim.is_none());
        perform(&mut engine, Job::EditFigure(Box::new(edit))).unwrap();
        let current = engine.figure.clone().unwrap();
        assert!((original.series[0].points).same_storage(&current.series[0].points));
        assert!(
            perform(
                &mut engine,
                Job::EditFigure(Box::new(FigureEdit {
                    view_before: None,
                    id: 1,
                    original,
                    updated
                }))
            )
            .is_err()
        );
        assert!(current.same_snapshot(engine.figure.as_ref().unwrap()));
        let dir = tempfile::tempdir().unwrap();
        for extension in ["fig", "mfig"] {
            let path = dir.path().join(format!("position.{extension}"));
            perform(&mut engine, Job::SaveFigure(path.clone(), None)).unwrap();
            let loaded = files::load_figure(&path).unwrap();
            assert_eq!(loaded.svg(), current.svg());
            assert_eq!(loaded.xlim, Some([20., 40.]));
        }
        let mut explicit = current.clone();
        explicit.reposition_axes([0.1, 0.1, 0.8, 0.8]).unwrap();
        explicit.xlim = Some([10., 50.]);
        let mut edit = FigureEdit {
            view_before: None,
            id: 1,
            original: current,
            updated: explicit,
        };
        edit.preserve_manual_view(Some([20., 40., 10., 60.]), [false, false]);
        assert_eq!(edit.updated.xlim, Some([10., 50.]));
        assert_eq!(edit.updated.ylim, Some([10., 60.]));
    }
    #[test]
    fn property_edits_preserve_samples_and_roundtrip_metadata() {
        use matrust::plot::{AxisScale, LinePattern};
        let mut engine = Engine::default();
        engine
            .execute("plot([1 10 100],[1 2 3],[1 10 100],[3 2 1]);")
            .unwrap();
        let original = engine.figure.clone().unwrap();
        let mut updated = original.clone();
        updated.title = "Gain λ <reference>".into();
        updated.xlabel = "Frequency".into();
        updated.ylabel = "Gain".into();
        updated.xscale = AxisScale::Log;
        updated.xlim = Some([1., 100.]);
        updated.ylim = Some([0., 4.]);
        updated.legend = true;
        updated.legend_location = matrust::plot::LegendLocation::Southwest;
        updated.xgrid = false;
        updated.ygrid = false;
        updated.hold = true;
        updated.series.swap(0, 1);
        updated.series[0].label = "Measured".into();
        updated.series[0].color = [19, 127, 211];
        updated.series[0].explicit_color = true;
        updated.series[0].pattern = LinePattern::DashDot;
        updated.series[0].markers = true;
        updated.series[0].marker_filled = true;
        perform(
            &mut engine,
            Job::EditFigure(Box::new(FigureEdit {
                view_before: None,
                id: 1,
                original: original.clone(),
                updated,
            })),
        )
        .unwrap();
        let result = engine.figure.as_ref().unwrap();
        assert!((result.series[0].points).same_storage(&original.series[1].points));
        assert!((result.series[1].points).same_storage(&original.series[0].points));
        assert_eq!(original.title, "");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.mfig");
        perform(&mut engine, Job::SaveFigure(path.clone(), None)).unwrap();
        let loaded = files::load_figure(&path).unwrap();
        assert_eq!(loaded.title, "Gain λ <reference>");
        assert_eq!(loaded.xlabel, "Frequency");
        assert_eq!(loaded.ylabel, "Gain");
        assert_eq!(loaded.xscale, AxisScale::Log);
        assert_eq!(loaded.xlim, Some([1., 100.]));
        assert_eq!(loaded.ylim, Some([0., 4.]));
        assert!(loaded.legend && loaded.hold && !loaded.xgrid && !loaded.ygrid);
        assert_eq!(
            loaded.legend_location,
            matrust::plot::LegendLocation::Southwest
        );
        assert_eq!(loaded.series[0].label, "Measured");
        assert_eq!(loaded.series[0].color, [19, 127, 211]);
        assert_eq!(loaded.series[0].pattern, LinePattern::DashDot);
        assert!(loaded.series[0].markers && loaded.series[0].marker_filled);
        assert_eq!(loaded.series[0].points, original.series[1].points);
        let svg = loaded.svg();
        assert!(svg.contains("&lt;reference&gt;"));
        assert!(svg.contains("Measured"));
        let png = dir.path().join("edited.png");
        perform(&mut engine, Job::ExportFigure(png.clone(), None)).unwrap();
        let image = image::open(png).unwrap().to_rgb8();
        assert!(image.pixels().filter(|p| p.0 == [19, 127, 211]).count() > 25);
        let original = engine.figure.clone().unwrap();
        let mut updated = original.clone();
        updated.series.remove(0);
        perform(
            &mut engine,
            Job::EditFigure(Box::new(FigureEdit {
                view_before: None,
                id: 1,
                original,
                updated,
            })),
        )
        .unwrap();
        assert_eq!(engine.figure.as_ref().unwrap().series.len(), 1);
        engine.execute("figure(2);plot(1,2);figure(1);").unwrap();
        assert_eq!(engine.figure.as_ref().unwrap().title, "Gain λ <reference>");
    }
    #[test]
    fn stale_and_invalid_property_edits_leave_current_figure_untouched() {
        let mut engine = Engine::default();
        engine.execute("plot([1 2],[3 4]);").unwrap();
        let original = engine.figure.clone().unwrap();
        for (id, limits) in [
            (2, Some([1., 2.])),
            (1, Some([2., 1.])),
            (1, Some([0., f64::NEG_INFINITY])),
        ] {
            let mut updated = original.clone();
            updated.xlim = limits;
            assert!(
                perform(
                    &mut engine,
                    Job::EditFigure(Box::new(FigureEdit {
                        view_before: None,
                        id,
                        original: original.clone(),
                        updated
                    }))
                )
                .is_err()
            );
            assert!(engine.figure.as_ref().unwrap().same_snapshot(&original));
        }
        engine.execute("title('Newer title');").unwrap();
        let newer = engine.figure.clone().unwrap();
        assert!(
            perform(
                &mut engine,
                Job::EditFigure(Box::new(FigureEdit {
                    view_before: None,
                    id: 1,
                    original: original.clone(),
                    updated: original.clone()
                }))
            )
            .is_err()
        );
        assert!(engine.figure.as_ref().unwrap().same_snapshot(&newer));
        engine.execute("plot([1 2],[3 4]);").unwrap();
        assert!(!engine.figure.as_ref().unwrap().same_snapshot(&original));
    }
    #[test]
    fn matlab_figure_import_is_transactional_and_save_rejects_unsupported_legend() {
        let mut engine = Engine::default();
        perform(
            &mut engine,
            Job::OpenFigure(PathBuf::from("tests/fixtures/fig/matlab-lines.fig")),
        )
        .unwrap();
        let points = engine.figure.as_ref().unwrap().series[0].points.clone();
        assert!(
            perform(
                &mut engine,
                Job::OpenFigure(PathBuf::from("tests/fixtures/fig/matlab-surface.fig"))
            )
            .is_err()
        );
        assert!((points).same_storage(&engine.figure.as_ref().unwrap().series[0].points));
        let dir = tempfile::tempdir().unwrap();
        let supported = engine.figure.clone().unwrap();
        assert!(supported.legend && supported.legend_location.is_default());
        assert!(!supported.legend_state.as_ref().unwrap().auto_update);
        assert!(files::matlab_figure_export_restriction(&supported).is_none());
        let supported_path = dir.path().join("supported.fig");
        perform(&mut engine, Job::SaveFigure(supported_path.clone(), None)).unwrap();
        let mut reopened = Engine::default();
        perform(&mut reopened, Job::OpenFigure(supported_path)).unwrap();
        let restored = reopened.figure.as_ref().unwrap();
        assert!(restored.legend && restored.legend_location.is_default());
        assert!(!restored.legend_state.as_ref().unwrap().auto_update);
        assert_eq!(restored.series.len(), supported.series.len());
        assert_eq!(
            restored
                .legend_members()
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            supported
                .legend_members()
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        );
        for (before, after) in supported.series.iter().zip(&restored.series) {
            assert_eq!(
                (before.kind, &before.label, before.visible),
                (after.kind, &after.label, after.visible)
            );
            assert_eq!(before.points.len(), after.points.len());
            for (before, after) in before.points.iter().zip(after.points.iter()) {
                assert_eq!(before.map(f64::to_bits), after.map(f64::to_bits));
            }
        }
        engine.execute("legend('Location','southwest');").unwrap();
        let unsupported = engine.figure.clone().unwrap();
        assert_eq!(
            unsupported.legend_location,
            matrust::plot::LegendLocation::Southwest
        );
        assert!(
            files::matlab_figure_export_restriction(&unsupported)
                .unwrap()
                .contains("visible northeast")
        );
        let path = dir.path().join("test.fig");
        std::fs::write(&path, b"existing").unwrap();
        assert!(perform(&mut engine, Job::SaveFigure(path.clone(), None)).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"existing");
        assert!(engine.figure.as_ref().unwrap().same_snapshot(&unsupported));
        assert!(points.same_storage(&engine.figure.as_ref().unwrap().series[0].points));
    }
    #[test]
    fn logarithmic_zoom_saves_data_limits_and_rejects_invalid_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.mfig");
        let mut engine = Engine::default();
        engine.execute("loglog([1 10 100],[1 10 100]);").unwrap();
        perform(
            &mut engine,
            Job::SaveFigure(path.clone(), Some([2., 20., 3., 30.])),
        )
        .unwrap();
        let f = files::load_figure(&path).unwrap();
        assert_eq!(f.xlim, Some([2., 20.]));
        assert_eq!(f.ylim, Some([3., 30.]));
        assert_eq!(f.xscale, matrust::plot::AxisScale::Log);
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            perform(
                &mut engine,
                Job::SaveFigure(path.clone(), Some([-1., 20., 3., 30.]))
            )
            .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn saved_view_preserves_zoom_and_reopens_all_series() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("view.mfig");
        let mut engine = Engine::default();
        engine
            .execute("plot([0 1 2],[0 2 0],[0 1 2],[1 0 1]);legend('A','B');")
            .unwrap();
        perform(
            &mut engine,
            Job::SaveFigure(path.clone(), Some([0.5, 1.5, 0., 1.])),
        )
        .unwrap();
        assert!(engine.figure.as_ref().unwrap().xlim.is_none());
        engine.execute("clf;").unwrap();
        perform(&mut engine, Job::OpenFigure(path)).unwrap();
        let f = engine.figure.unwrap();
        assert_eq!(f.xlim, Some([0.5, 1.5]));
        assert_eq!(f.series.len(), 2);
        assert!(f.legend);
    }
}

#[cfg(test)]
mod typed_scalar_job_tests {
    use super::*;
    use matrust::{Complex64, Scalar};

    #[test]
    fn typed_cell_worker_rejects_complex_without_mutation_then_preserves_real_aliases() {
        let mut engine = Engine::default();
        engine.execute("A=[1 2];B=A;L=logical([0 1]);").unwrap();
        let before = engine.workspace();
        for imaginary in [0., -0., 3.] {
            let error = perform(
                &mut engine,
                Job::SetCell(
                    "A".into(),
                    0,
                    0,
                    Scalar::Complex(Complex64::new(9., imaginary)),
                ),
            )
            .unwrap_err();
            assert!(error.contains("requires a real or logical"));
            for (name, value) in &before {
                assert!(value.same_snapshot(&engine.array(name).unwrap()));
            }
        }
        perform(
            &mut engine,
            Job::SetCell("A".into(), 0, 0, Scalar::Real(9.)),
        )
        .unwrap();
        assert_eq!(engine.variables["A"].data(), &[9., 2.]);
        assert_eq!(engine.variables["B"].data(), &[1., 2.]);
        assert!(before["B"].same_snapshot(&engine.array("B").unwrap()));
        perform(
            &mut engine,
            Job::SetCell("L".into(), 0, 0, Scalar::Logical(true)),
        )
        .unwrap();
        assert_eq!(engine.logical_variables["L"].data(), &[1, 1]);
        let after = engine.array("A").unwrap();
        engine
            .cancellation()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            perform(
                &mut engine,
                Job::SetCell("A".into(), 0, 0, Scalar::Real(10.))
            )
            .is_err()
        );
        assert!(after.same_snapshot(&engine.array("A").unwrap()));
    }
}

#[cfg(test)]
mod complex_value_job_tests {
    use super::*;
    use matrust::{Complex64, Scalar};

    #[test]
    fn complex_cell_and_workspace_jobs_preserve_type_aliases_and_failure_state() {
        use super::super::workspace_edit::{self, Action, Request};
        let mut engine = Engine::default();
        engine
            .execute("Z=complex([1 2],[-0 3]);Alias=Z;R=5;")
            .unwrap();
        let original = engine.array("Z").unwrap();
        perform(
            &mut engine,
            Job::SetCell("Z".into(), 0, 1, Scalar::Complex(Complex64::new(9., -8.))),
        )
        .unwrap();
        assert_eq!(
            engine.complex_variables["Z"].get(0, 1).unwrap(),
            Complex64::new(9., -8.)
        );
        assert!(engine.array("Alias").unwrap().same_snapshot(&original));
        let edited = engine.array("Z").unwrap();
        assert_eq!(
            edited.scalar(0, 0).unwrap().into_complex().im.to_bits(),
            (-0.0_f64).to_bits()
        );
        workspace_edit::perform(
            &mut engine,
            Request {
                targets: std::collections::BTreeMap::from([("Z".into(), edited.clone())]),
                action: Action::Rename("Renamed".into()),
            },
        )
        .unwrap();
        assert!(engine.array("Z").is_none());
        assert!(edited.same_snapshot(&engine.array("Renamed").unwrap()));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preserve.mat");
        std::fs::write(&path, b"existing destination").unwrap();
        perform(&mut engine, Job::SaveWorkspaceV73(path.clone())).unwrap();
        let v73 = files::inspect_workspace(&path, &engine.cancellation()).unwrap();
        let v73_loaded = files::load_selected_arrays(
            &v73,
            &["Renamed".to_owned()].into_iter().collect(),
            &engine.cancellation(),
        )
        .unwrap();
        assert_eq!(
            v73_loaded["Renamed"].as_complex().unwrap().data()[1],
            Complex64::new(9., -8.)
        );
        assert!(edited.same_snapshot(&engine.array("Renamed").unwrap()));
        perform(&mut engine, Job::SaveWorkspace(path.clone())).unwrap();
        let catalog = files::inspect_workspace(&path, &engine.cancellation()).unwrap();
        let loaded = files::load_selected_arrays(
            &catalog,
            &["Renamed".to_owned()].into_iter().collect(),
            &engine.cancellation(),
        )
        .unwrap();
        let restored = loaded["Renamed"].as_complex().unwrap();
        assert_eq!(restored.data()[0].im.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(restored.data()[1], Complex64::new(9., -8.));
        assert!(edited.same_snapshot(&engine.array("Renamed").unwrap()));
        let cancel = engine.cancellation();
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            perform(
                &mut engine,
                Job::SetCell("Renamed".into(), 0, 0, Scalar::Real(77.))
            )
            .unwrap_err()
            .contains("cancelled")
        );
        assert!(edited.same_snapshot(&engine.array("Renamed").unwrap()));
        cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        perform(
            &mut engine,
            Job::SetCell("Renamed".into(), 0, 0, Scalar::Logical(true)),
        )
        .unwrap();
        assert_eq!(
            engine.complex_variables["Renamed"].get(0, 0).unwrap(),
            Complex64::new(1., 0.)
        );
        let removed = engine.array("Renamed").unwrap();
        workspace_edit::perform(
            &mut engine,
            Request {
                targets: std::collections::BTreeMap::from([("Renamed".into(), removed)]),
                action: Action::Remove { all: false },
            },
        )
        .unwrap();
        assert!(engine.array("Renamed").is_none());
        assert!(original.same_snapshot(&engine.array("Alias").unwrap()));
        assert_eq!(engine.variables["R"].data(), &[5.]);
    }
}

#[cfg(test)]
#[path = "worker_repaint_tests.rs"]
mod worker_repaint_tests;

#[cfg(test)]
#[path = "bar_outline_worker_tests.rs"]
mod bar_outline_worker_tests;

/// Executes a Block Diagram edit batch atomically against `engine`. If any
/// statement fails or cancellation is requested before completion, the entire
/// blocksim `Registry` (diagrams, handle allocator, current system/block, and
/// revision state) is rolled back so no partial edits or leaked handles remain.
pub(crate) fn run_block_diagram_edit(
    engine: &mut Engine,
    model: &str,
    statements: &[String],
) -> Result<matrust::blocksim::registry::Snapshot> {
    let before_models = engine.blocksim_snapshot(None, 0).models;
    let saved = engine.blocksim_registry_mut().clone();
    let cancel = engine.cancellation();
    let mut edit_err = None;
    for stmt in statements {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            edit_err = Some("Calculation cancelled".to_string());
            break;
        }
        let result = if let Some(payload) = stmt.strip_prefix(super::bd_sf_edit::PREFIX) {
            super::bd_sf_edit::apply(engine, model, payload)
        } else if let Some(payload) = stmt.strip_prefix(super::bd_restore::PREFIX) {
            super::bd_restore::apply(engine, model, payload)
        } else {
            engine.execute(stmt).map(|_| ())
        };
        if let Err(e) = result {
            edit_err = Some(e);
            break;
        }
    }
    if edit_err.is_none() && cancel.load(std::sync::atomic::Ordering::Relaxed) {
        edit_err = Some("Calculation cancelled".to_string());
    }
    if let Some(e) = edit_err {
        *engine.blocksim_registry_mut() = saved;
        return Err(e);
    }
    let mut snap = engine.blocksim_snapshot(Some(model), 0);
    if snap.diagram.is_none()
        && let Some(renamed) = snap
            .models
            .iter()
            .find(|n| !before_models.contains(n))
            .cloned()
    {
        snap = engine.blocksim_snapshot(Some(&renamed), 0);
    }
    Ok(snap)
}

#[cfg(test)]
mod bd_batch_tests {
    use super::*;
    use crate::bd_edit;
    use matrust::blocksim::diagram::{BlockRec, MAX_BLOCKS};
    use matrust::blocksim::library;

    #[test]
    fn bd_fxr_b_6_failed_batch_rolls_back_diagram_and_handles() {
        let mut engine = Engine::default();
        engine
            .execute(
                "new_system('m'); \
                 add_block('simulink/Sources/Constant','m/C1','Position',[0 0 30 30]); \
                 add_block('simulink/Math Operations/Gain','m/G1','Position',[60 0 90 30]);",
            )
            .unwrap();
        let row = library::lookup("simulink/Sources/Constant").unwrap();
        {
            let reg = engine.blocksim_registry_mut();
            let m = reg.model_index("m").unwrap();
            let target = MAX_BLOCKS - 1;
            for k in reg.diagrams[m].blocks.len()..target {
                let rec = BlockRec::from_library(row, &format!("Fill{k}"));
                reg.diagrams[m].insert_block(rec, &mut reg.handles).unwrap();
            }
            assert_eq!(reg.diagrams[m].blocks.len(), MAX_BLOCKS - 1);
        }

        let snap_before = engine.blocksim_snapshot(Some("m"), 0);
        let d_before = snap_before.diagram.unwrap();
        let c1 = d_before.block_index("C1").unwrap();
        let g1 = d_before.block_index("G1").unwrap();
        let clip = bd_edit::copy_selection(&d_before, &[c1, g1]).unwrap();
        let (plan, _) = bd_edit::plan_paste(&d_before, "", &clip, [24.0, 24.0]).unwrap();
        assert!(plan.forward.len() >= 2);

        let expected_next_handle = engine.blocksim_registry_mut().handles.clone().next();
        let rev_before = snap_before.revision;

        // First insert hits MAX_BLOCKS, second fails; the whole batch must roll back.
        let err = run_block_diagram_edit(&mut engine, "m", &plan.forward)
            .expect_err("pasting 2 blocks into a 9999-block model must fail");
        assert!(err.contains("maximum"), "unexpected error: {err}");

        let snap_after = engine.blocksim_snapshot(Some("m"), 0);
        let d_after = snap_after.diagram.unwrap();
        assert_eq!(
            d_after.blocks.len(),
            MAX_BLOCKS - 1,
            "failed batch must roll back the first inserted block"
        );
        assert_eq!(
            snap_after.revision, rev_before,
            "failed batch must not advance diagram revision"
        );
        let actual_next_handle = engine.blocksim_registry_mut().handles.clone().next();
        assert_eq!(
            actual_next_handle, expected_next_handle,
            "failed batch must roll back handle allocator"
        );

        // Cancelled batch must also roll back completely.
        let mut engine2 = Engine::default();
        engine2
            .execute("new_system('m2'); add_block('simulink/Sources/Constant','m2/C1');")
            .unwrap();
        let before2 = engine2.blocksim_snapshot(Some("m2"), 0);
        let next_h2 = engine2.blocksim_registry_mut().handles.clone().next();
        let cancel = engine2.cancellation();
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let stmts = vec![
            "add_block('simulink/Sources/Constant','m2/C2');".to_string(),
            "add_block('simulink/Sources/Constant','m2/C3');".to_string(),
        ];
        assert!(run_block_diagram_edit(&mut engine2, "m2", &stmts).is_err());
        cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        let after2 = engine2.blocksim_snapshot(Some("m2"), 0);
        assert_eq!(after2.diagram.unwrap().blocks.len(), 1);
        assert_eq!(after2.revision, before2.revision);
        assert_eq!(
            engine2.blocksim_registry_mut().handles.clone().next(),
            next_h2
        );
    }
}

#[cfg(test)]
mod output_window_tests {
    use super::{SHOWN_BYTES, SHOWN_ENTRIES, keep_newest_output};
    #[test]
    fn long_output_keeps_the_newest_entries_after_one_note() {
        let mut output: Vec<String> = (0..SHOWN_ENTRIES + 5).map(|i| i.to_string()).collect();
        keep_newest_output(&mut output);
        assert_eq!(output.len(), SHOWN_ENTRIES + 1);
        assert_eq!(output[0], "... 5 earlier output lines not shown");
        assert_eq!(output[1], "5");
        assert_eq!(output.last().unwrap(), &(SHOWN_ENTRIES + 4).to_string());
        let mut short = vec!["a".to_string(), "b".to_string()];
        keep_newest_output(&mut short);
        assert_eq!(short, ["a", "b"]);
    }
    #[test]
    fn existing_notices_and_multiline_entries_are_counted_when_trimming_again() {
        let mut output = vec!["... 5000 earlier output lines not shown".into()];
        output.extend((0..SHOWN_ENTRIES).map(|i| format!("{i}\nsecond\nthird")));
        keep_newest_output(&mut output);
        assert_eq!(output[0], "... 5000 earlier output lines not shown");
        output.push("newest".into());
        keep_newest_output(&mut output);
        assert_eq!(output.len(), SHOWN_ENTRIES + 1);
        assert_eq!(output[0], "... 5003 earlier output lines not shown");
        assert_eq!(output[1], "1\nsecond\nthird");
        assert_eq!(output.last().unwrap(), "newest");
    }
    #[test]
    fn large_output_is_bounded_by_bytes() {
        let mut output = vec!["x".repeat(SHOWN_BYTES / 2 + 1); 3];
        keep_newest_output(&mut output);
        assert_eq!(output.len(), 2);
        assert_eq!(output[0], "... 2 earlier output lines not shown");
        // One entry of 1.5 * SHOWN_BYTES: whole lines from its end, the rest counted.
        let line = format!("{}\n", "é".repeat(1023));
        let mut huge = vec![line.repeat(SHOWN_BYTES / 2048 * 3)];
        keep_newest_output(&mut huge);
        assert_eq!(huge.len(), 2);
        assert!(huge[1].len() <= SHOWN_BYTES && huge[1].starts_with('é'));
        let mut line = vec!["é".repeat(SHOWN_BYTES / 2 + 1)];
        keep_newest_output(&mut line);
        assert!(line[1].len() <= SHOWN_BYTES && line[1].starts_with('é'));
        let shown = huge[1].matches('\n').count();
        assert_eq!(
            huge[0],
            format!(
                "... {} earlier output lines not shown",
                SHOWN_BYTES / 2048 * 3 - shown
            )
        );
    }
}
