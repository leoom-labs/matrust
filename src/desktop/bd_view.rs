//! Block Diagram tool (stage 3 b1/b2): view and edit over the engine's
//! loaded block diagrams (`new_system`, `open_system`, `add_block`, ...).
//! The UI holds a copy of one `Diagram` and the Registry revision it came
//! from; every edit runs MATLAB statements on the worker thread through
//! `Job::BlockDiagramEdit` and returns the new snapshot (or an inline error).
//! Subsystems open by double-click; the breadcrumb bar goes back up.
use super::bd_canvas::{self, Camera, PaintOverlay, PortFilter};
use super::bd_edit::{self, EditPlan};
use super::bd_interactive::{self, BdInteractive};
use super::bd_library::{BdLibrary, LibraryAction};
use super::bd_logs::{self, BdLogs, LogsAction};
use super::bd_params::{BdParamsDialog, ParamsAction};
use super::bd_run::{BdRun, RunAction};
use super::bd_scope::{self, BdScopes};
use super::tokens;
use crate::egui::{self, Pos2, Rect, RichText};
use matrust::blocksim::Diagram;
use matrust::blocksim::diagram::PortRef;
use matrust::blocksim::library::LIBRARY;
use matrust::blocksim::live::Live;
use matrust::blocksim::registry::Snapshot;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

const MAX_UNDO: usize = 64;

/// Non-empty marker written to the OS clipboard when copying blocks so
/// egui-winit always dispatches `Ctrl+V` even when no text was copied before.
pub const BD_CLIPBOARD_MARKER: &str = "matrust-block-diagram";

/// One built-in demo example offered from the Block Diagram empty state.
pub struct BdExample {
    pub title: &'static str,
    pub model: &'static str,
    pub description: &'static str,
}

/// The 6 Block Diagram demo models (reusing the scripts from `examples/blocksim/`
/// and `tests/blocksim_demos.rs`).
pub const DEMO_EXAMPLES: &[BdExample] = &[
    BdExample {
        title: "Bouncing Ball",
        model: "demo1_bouncing_ball",
        description: "Zero-crossing impact detection with Integrator state reset",
    },
    BdExample {
        title: "Mass-Spring-Damper",
        model: "demo2_mass_spring_damper",
        description: "Second-order mechanical step response",
    },
    BdExample {
        title: "PID Control Loop",
        model: "demo3_pid_loop",
        description: "Parallel PID controller with second-order plant feedback",
    },
    BdExample {
        title: "Van der Pol Oscillator",
        model: "demo4_van_der_pol",
        description: "Stiff nonlinear oscillator (mu = 1000, ode15s)",
    },
    BdExample {
        title: "Discrete Filter Chain",
        model: "demo5_filter_chain",
        description: "Multirate discrete transfer function, rate transition and filter",
    },
    BdExample {
        title: "Enabled Subsystem",
        model: "demo6_enabled_subsystem",
        description: "Pulse-gated enabled subsystem integrating a constant",
    },
];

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
";

/// Returns `(title, model_name, build_script)` for one of the 6 demo examples
/// with any trailing `out = sim(m);` removed so opening is instant.
pub fn demo_build_script(index: usize) -> Option<(&'static str, &'static str, String)> {
    let meta = DEMO_EXAMPLES.get(index)?;
    let raw = match index {
        0 => DEMO1_SCRIPT,
        1 => DEMO2_SCRIPT,
        2 => DEMO3_SCRIPT,
        3 => DEMO4_SCRIPT,
        4 => DEMO5_SCRIPT,
        5 => DEMO6_SCRIPT,
        _ => return None,
    };
    let mut build_only = raw
        .lines()
        .filter(|line| line.trim() != "out = sim(m);")
        .collect::<Vec<_>>()
        .join("\n");
    build_only.push_str(&format!("\nset_param('{}', 'Dirty', 'off');\n", meta.model));
    Some((meta.title, meta.model, build_only))
}

/// Finds block indices in the shown system (`parent`) that are named in `err`
/// (directly via `'<block_path>'`, or as an ancestor subsystem of a named child).
pub fn error_block_indices(d: &Diagram, parent: &str, err: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let prefix = if parent.is_empty() {
        String::new()
    } else {
        format!("{parent}/")
    };
    for (i, b) in d.blocks.iter().enumerate() {
        let bp = d.block_path(i);
        let single = format!("'{bp}'");
        let double = format!("\"{bp}\"");
        if !err.contains(&single) && !err.contains(&double) {
            continue;
        }
        if b.parent == parent {
            if !out.contains(&i) {
                out.push(i);
            }
        } else if let Some(rel) = b.parent.strip_prefix(&prefix) {
            // Highlight the visible subsystem block in `parent` containing the error.
            let first_seg = split_first_escaped_segment(rel);
            if let Some(sub_idx) = d.blocks.iter().position(|sb| {
                sb.parent == parent
                    && matrust::blocksim::diagram::escape_name(&sb.name) == first_seg
            }) && !out.contains(&sub_idx)
            {
                out.push(sub_idx);
            }
        }
    }
    out
}

fn split_first_escaped_segment(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                i += 2;
                continue;
            }
            return &path[..i];
        }
        i += 1;
    }
    path
}

/// Chosen once at press time. A later frame does not look again, so a block
/// that slides under the original press point during a pan does not stop it.
#[derive(Clone, Debug, Default, PartialEq)]
enum Gesture {
    #[default]
    None,
    /// Panning the viewport (plain primary drag on empty space, or middle drag).
    Pan,
    /// Rubber-band box selection (Shift + primary drag on empty space).
    RubberBand {
        start: Pos2,
        current: Pos2,
        additive: bool,
    },
    /// Pressed on a block body; turns into a snapped move once dragged.
    Move {
        press_screen: Pos2,
        press_model: [f64; 2],
        delta: [f64; 2],
        dragged: bool,
        /// `(block_handle_bits, initial_shown_rect_position)` for dragged blocks.
        blocks: Vec<(u64, [f64; 4])>,
    },
    /// Dragging a connection from an output/state port, or branching from a line.
    Connect {
        src: PortRef,
        press_screen: Pos2,
        origin_model: Pos2,
        current_model: Pos2,
        from_line: bool,
        dragged: bool,
    },
    /// Pressed on a block's name label (suppresses pan while awaiting double-click).
    Label,
}

#[derive(Clone, Debug)]
struct RenameState {
    block_handle: u64,
    text: String,
    focus_requested: bool,
    armed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Normal,
    Undo,
    Redo,
}

#[derive(Clone, Debug)]
struct QueuedEdit {
    plan: EditPlan,
    kind: EditKind,
    from_params: bool,
    select_pasted: Vec<(String, String)>,
    /// Block moves `(handle bits, new position)` of a queued Move, drawn at
    /// their new place until the run ends and the edit applies (N10).
    moves: Vec<(u64, [f64; 4])>,
}

/// Content fingerprint of a `.mrsim` file on disk for external-change checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BdDiskVersion {
    /// Legacy restored session with no matching disk baseline; forces conflict check on Save.
    Unknown,
    Missing,
    Present {
        bytes: u64,
        blake3: [u8; 32],
    },
}

/// How a desktop Block Diagram save job should write to disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BdSaveKind {
    /// Save to the model's existing backing file after checking disk version.
    SaveExisting,
    /// Overwrite the existing backing file if it still matches the observed version.
    OverwriteConfirmed(BdDiskVersion),
    /// Save under an explicit target file path.
    SaveAs(PathBuf),
}

/// External disk modification detected when saving a loaded model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BdSaveConflict {
    pub model: String,
    pub path: PathBuf,
    pub observed: BdDiskVersion,
}

/// Result of `Job::BlockDiagramSave`.
#[derive(Clone, Debug)]
pub enum BdSaveOutcome {
    Saved {
        /// Model name before the save (may differ from `snapshot.diagram.name` after Save As).
        model: String,
        snapshot: Box<Snapshot>,
    },
    Conflict(BdSaveConflict),
    /// The model has no backing file on disk; caller should prompt Save As.
    NeedsSaveAs(String),
}

/// Result of `Job::BlockDiagramCloseIfClean`.
#[derive(Clone, Debug)]
pub enum BdCloseOutcome {
    Closed(Snapshot),
    Dirty { model: String, snapshot: Snapshot },
}

/// Computes the content fingerprint of an in-memory `.mrsim` byte slice.
pub fn hash_bd_bytes(bytes: &[u8]) -> BdDiskVersion {
    BdDiskVersion::Present {
        bytes: bytes.len() as u64,
        blake3: *blake3::hash(bytes).as_bytes(),
    }
}

/// Inspects a `.mrsim` file on disk in bounded chunks to detect external edits.
pub fn inspect_bd_file(path: &std::path::Path) -> matrust::Result<BdDiskVersion> {
    use std::io::{ErrorKind, Read};
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BdDiskVersion::Missing),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > matrust::blocksim::file::MAX_FILE_BYTES {
        return Err(format!(
            "{}: model file must be a regular file within the size limit.",
            path.display()
        ));
    }
    let mut hasher = blake3::Hasher::new();
    let mut bytes = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = match file.read(&mut buf) {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            r => r.map_err(|e| format!("{}: {e}", path.display()))?,
        };
        if n == 0 {
            break;
        }
        bytes = bytes.saturating_add(n as u64);
        if bytes > matrust::blocksim::file::MAX_FILE_BYTES {
            return Err(format!(
                "{}: model file exceeds its size limit.",
                path.display()
            ));
        }
        hasher.update(&buf[..n]);
    }
    Ok(BdDiskVersion::Present {
        bytes,
        blake3: *hasher.finalize().as_bytes(),
    })
}

#[derive(Clone)]
struct ActiveRun {
    model: String,
    live: Option<Arc<Live>>,
    in_flight: bool,
}

#[derive(Default)]
pub struct BdView {
    chart_editor: Option<super::bd_sf_view::Editor>,
    /// The tab is open.
    pub open: bool,
    /// Loaded model names at `revision`.
    pub models: Vec<String>,
    /// Every loaded model in the engine Registry with `Dirty` on (not only the shown one).
    pub dirty_models: Vec<super::worker::DirtyBlockModel>,
    /// The model shown (also while its copy is on the way).
    pub model: Option<String>,
    /// Models shown before, most recent last: after the shown model closes,
    /// the most recent one still loaded is shown (R9).
    recent: Vec<String>,
    pub diagram: Option<Diagram>,
    /// The model shown was saved here. The status line says so until the
    /// model is changed or another one is shown.
    saved: bool,
    /// Registry revision of `models` and `diagram`.
    pub revision: u64,
    /// Newest revision a finished job reported.
    pub engine_revision: u64,
    /// Count of open_system calls already acted on.
    opens_seen: u64,
    /// Active pointer gesture, decided on press and kept until release.
    gesture: Gesture,
    /// Subsystem names from the root to the shown system (unescaped).
    pub path: Vec<String>,
    pub camera: Camera,
    /// Fit the next frame (model opened, system changed).
    fit_pending: bool,
    /// True once the user manually pans or zooms; reset by Fit or opening a system.
    user_transformed: bool,
    /// Canvas size recorded at the last automatic/explicit fit (for resize refit).
    last_fit_view_size: Option<egui::Vec2>,
    /// Camera state recorded at the last fit (to distinguish direct test overrides).
    last_fit_camera: Option<Camera>,
    /// A snapshot job is wanted: (model, revision the caller has).
    wanted: Option<(Option<String>, u64)>,
    /// A snapshot or edit job is running.
    pub(super) asking: bool,
    /// Selected block handles (`f64::to_bits`) in the current system.
    selected_blocks: Vec<u64>,
    /// Selected line branches as `(src_port_handle_bits, dst_port_handle_bits)`.
    selected_lines: Vec<(u64, u64)>,
    /// Active inline rename editor on a block's name label.
    rename: Option<RenameState>,
    /// Edits waiting to be submitted to the worker.
    pending_edits: VecDeque<QueuedEdit>,
    /// The edit currently running on the worker.
    in_flight: Option<QueuedEdit>,
    /// Pending desktop Save / Overwrite / Save As job waiting to run after queued edits.
    pending_save: Option<(String, BdSaveKind)>,
    /// Pending reload-from-disk job (triggered from the disk-conflict modal).
    pending_reload: Option<(String, PathBuf)>,
    /// Pending worker-verified clean close waiting to run after queued edits and active runs.
    pending_close_check: Option<String>,
    /// Completed edits that can be undone with Ctrl+Z / Undo.
    undo_stack: Vec<EditPlan>,
    /// Undone edits that can be redone with Ctrl+Y / Ctrl+Shift+Z / Redo.
    redo_stack: Vec<EditPlan>,
    /// Diagram clipboard preserved across model switches (Copy / Cut / Paste).
    clipboard: Option<bd_edit::DiagramClipboard>,
    /// Inline error message from the last failed edit, cleared on next success.
    pub error: Option<String>,
    /// Warnings emitted by the last simulation run (e.g. algebraic-loop warnings).
    pub run_warnings: Vec<String>,
    /// Visible import/conversion warnings per model (legacy `.mrsim` / `.slx`
    /// unmappable or adjusted items; never silent).
    pub warnings: BTreeMap<String, Vec<String>>,
    /// Block library browser side panel (default open).
    pub library: BdLibrary,
    /// Block parameter dialog (one non-modal window per tool).
    pub(super) params: BdParamsDialog,
    /// Run/Pause/Stop toolbar and attached Live state (stage 3 e).
    pub run: BdRun,
    /// Active simulation handle kept independently of model selection so
    /// switching models and switching back preserves Pause/Continue/Stop.
    active_run: Option<ActiveRun>,
    /// Open live sink windows (Scope, Floating Scope, Display, XY Graph).
    pub scopes: BdScopes,
    /// Logged Signals viewer panel and run-to-run comparison (stage 3 f).
    pub logs: BdLogs,
    /// Open Slider Gain windows and live Manual Switch overrides (stage 3 g).
    pub interactive: BdInteractive,
    /// Block targeted by the open right-click context menu (`f64::to_bits`).
    context_block: Option<u64>,
    /// Source port targeted by the open right-click line context menu (`f64::to_bits`).
    context_line_src: Option<u64>,
    /// Toolbar Close button requested closing the currently shown model.
    close_requested: bool,
    /// Empty-state or toolbar "New model" button requested creating a fresh untitled model.
    pending_new_model: bool,
    /// Toolbar or empty-state "Open…" button requested opening a model file picker.
    pending_open_model: bool,
    /// Explicit model file path submitted from the inline fallback path box.
    pending_open_path: Option<PathBuf>,
    /// Referenced model name requested from a ModelReference block (not yet loaded).
    pending_open_ref_model: Option<String>,
    /// Empty-state or toolbar "Examples" menu requested building and opening a demo model.
    pending_example: Option<usize>,
    /// Inline file path prompt shown when the native OS file picker cannot open (S8).
    pub(super) path_prompt: Option<PathPrompt>,
    /// Current workspace folder (used for Enum class lookup and relative path fallback).
    pub workspace_folder: Option<PathBuf>,
    /// Base workspace variables snapshot (used for Variant Subsystem active-choice display).
    pub base_vars: BTreeMap<String, matrust::Array>,
    /// Latest rendered port/line/block hover tooltip text (for tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub last_hover_tooltip: Option<String>,
    /// Canvas rectangle and what the last frame drew (layout tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) canvas_rect: Option<egui::Rect>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) painted: bd_canvas::Painted,
    /// Screen areas of the strips floating over the canvas last frame (N5).
    strip_rects: Vec<Rect>,
}

/// Inline path entry mode when the system file picker cannot open (S8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PathPromptMode {
    Open,
    SaveAs { model: String },
}

/// State of the inline fallback path prompt shown when the native picker is unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PathPrompt {
    pub mode: PathPromptMode,
    pub path: String,
    pub message: String,
    pub focus_requested: bool,
}

/// Result of attempting to open the native Save As file picker.
pub(super) enum PickerOutcome {
    Picked(PathBuf),
    Cancelled,
    Unavailable(String),
}

#[cfg(test)]
thread_local! {
    static SAVE_AS_PICKER: std::cell::RefCell<VecDeque<Option<PathBuf>>> =
        const { std::cell::RefCell::new(VecDeque::new()) };
    static PICKER_UNAVAILABLE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Returns `Some(reason)` when the native system file picker cannot open
/// (for example, Linux without xdg-desktop-portal FileChooser or zenity).
pub(super) fn native_picker_unavailable() -> Option<String> {
    #[cfg(test)]
    {
        PICKER_UNAVAILABLE.with(|slot| slot.borrow().clone())
    }
    #[cfg(all(not(test), target_os = "linux"))]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static FOUND: AtomicBool = AtomicBool::new(false);
        if FOUND.load(Ordering::Relaxed) {
            return None;
        }
        let on_path = |tool: &str| {
            std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(tool).is_file()))
        };
        let found = on_path("zenity")
            || match std::process::Command::new("busctl")
                .args([
                    "--user",
                    "--timeout=2",
                    "introspect",
                    "org.freedesktop.portal.Desktop",
                    "/org/freedesktop/portal/desktop",
                    "org.freedesktop.portal.FileChooser",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                Ok(status) => status.success(),
                Err(_) => std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
            };
        if found {
            FOUND.store(true, Ordering::Relaxed);
            None
        } else {
            Some("No system file dialog is available. Type the file path below.".to_string())
        }
    }
    #[cfg(all(not(test), not(target_os = "linux")))]
    {
        None
    }
}

pub(super) fn pick_save_as_outcome(
    model: &str,
    current: Option<&std::path::Path>,
) -> PickerOutcome {
    #[cfg(test)]
    if let Some(choice) = SAVE_AS_PICKER.with(|slot| slot.borrow_mut().pop_front()) {
        return match choice {
            Some(p) => PickerOutcome::Picked(p),
            None => PickerOutcome::Cancelled,
        };
    }
    if let Some(reason) = native_picker_unavailable() {
        return PickerOutcome::Unavailable(reason);
    }
    let (filters, default_ext) = save_as_filters_for(current);
    let mut dialog = crate::file_dialogs::FileDialog::new()
        .set_title("Save Block Diagram As")
        .set_file_name(format!("{model}.{default_ext}"));
    for &(name, extensions) in filters {
        dialog = dialog.add_filter(name, extensions);
    }
    if let Some(dir) = current.and_then(|p| p.parent()) {
        dialog = dialog.set_directory(dir);
    }
    match dialog.save_file() {
        Some(p) => PickerOutcome::Picked(p),
        None => PickerOutcome::Cancelled,
    }
}

/// The kinds of file for Save As. The ending of the name decides the format,
/// so the first kind holds both.
pub(super) fn save_as_filters_for(
    current: Option<&std::path::Path>,
) -> (
    &'static [(&'static str, &'static [&'static str])],
    &'static str,
) {
    let is_slx = current
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("slx"));
    if is_slx {
        (
            &[
                ("Models (.slx, .mrsim)", &["slx", "mrsim"]),
                ("Simulink Model (.slx)", &["slx"]),
                ("MatRust Model (.mrsim)", &["mrsim"]),
            ],
            "slx",
        )
    } else {
        (
            &[
                ("Models (.mrsim, .slx)", &["mrsim", "slx"]),
                ("MatRust Model (.mrsim)", &["mrsim"]),
                ("Simulink Model (.slx)", &["slx"]),
            ],
            "mrsim",
        )
    }
}

#[allow(dead_code)]
pub(super) fn pick_save_as_file(model: &str, current: Option<&std::path::Path>) -> Option<PathBuf> {
    match pick_save_as_outcome(model, current) {
        PickerOutcome::Picked(p) => Some(p),
        PickerOutcome::Cancelled | PickerOutcome::Unavailable(_) => None,
    }
}

impl BdView {
    /// Whether the shown model has unsaved changes (from the engine's `Dirty`
    /// parameter on the snapshot).
    pub fn is_dirty(&self) -> bool {
        self.diagram.as_ref().is_some_and(|d| d.dirty)
    }

    /// Updates the full list of dirty models reported by the worker.
    pub fn note_dirty_models(&mut self, dirty: Vec<super::worker::DirtyBlockModel>) {
        self.dirty_models = dirty;
    }

    /// Whether any loaded model in the engine Registry has `Dirty` on.
    pub fn has_dirty_models(&self) -> bool {
        !self.dirty_models.is_empty() || self.is_dirty()
    }

    /// Clears cached dirty flags when the user chooses Discard on quit.
    pub fn discard_dirty_models(&mut self) {
        self.dirty_models.clear();
        if let Some(d) = &mut self.diagram {
            d.dirty = false;
        }
    }

    /// Requests closing the currently shown model (checked against Dirty by Workspace).
    pub fn request_close_model(&mut self) {
        if self.model.is_some() {
            self.close_requested = true;
        }
    }

    /// Consumes a pending close-model request from the toolbar.
    pub(super) fn take_close_requested(&mut self) -> bool {
        std::mem::take(&mut self.close_requested)
    }

    /// Consumes a pending "New model" request from the empty state.
    pub(super) fn take_pending_new_model(&mut self) -> bool {
        std::mem::take(&mut self.pending_new_model)
    }

    /// Consumes a pending "Open…" request from the toolbar or empty state.
    pub(super) fn take_pending_open_model(&mut self) -> bool {
        std::mem::take(&mut self.pending_open_model)
    }

    /// Consumes an explicit path submitted via the inline Open fallback box.
    pub(super) fn take_pending_open_path(&mut self) -> Option<PathBuf> {
        self.pending_open_path.take()
    }

    /// Consumes a referenced-model open request (from ModelReference dialog/menu/double-click).
    pub(super) fn take_pending_open_ref_model(&mut self) -> Option<String> {
        self.pending_open_ref_model.take()
    }

    /// Consumes a pending "Examples" selection from the empty state or toolbar.
    pub(super) fn take_pending_example(&mut self) -> Option<usize> {
        self.pending_example.take()
    }

    /// Opens the inline fallback path box for Open… when the native picker cannot open.
    pub(super) fn open_path_prompt_open(&mut self, message: String, folder: &std::path::Path) {
        let initial = folder.to_string_lossy().to_string();
        let path = if initial.is_empty() || initial.ends_with(std::path::MAIN_SEPARATOR) {
            initial
        } else {
            format!("{initial}{}", std::path::MAIN_SEPARATOR)
        };
        self.path_prompt = Some(PathPrompt {
            mode: PathPromptMode::Open,
            path,
            message,
            focus_requested: true,
        });
    }

    /// Opens the inline fallback path box for Save As when the native picker cannot open.
    pub(super) fn open_path_prompt_save_as(
        &mut self,
        model: String,
        message: String,
        current: Option<&std::path::Path>,
    ) {
        let (_, default_ext) = save_as_filters_for(current);
        let default_path = if let Some(p) = current {
            p.to_path_buf()
        } else if let Some(dir) = &self.workspace_folder {
            dir.join(format!("{model}.{default_ext}"))
        } else {
            PathBuf::from(format!("{model}.{default_ext}"))
        };
        self.path_prompt = Some(PathPrompt {
            mode: PathPromptMode::SaveAs { model },
            path: default_path.to_string_lossy().to_string(),
            message,
            focus_requested: true,
        });
    }

    /// Opens a referenced model: switches immediately if already loaded, else
    /// queues a desktop lookup/open for `bd_app`.
    pub(super) fn request_open_referenced_model(&mut self, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let stem = trimmed
            .strip_suffix(".slx")
            .or_else(|| trimmed.strip_suffix(".mdl"))
            .or_else(|| trimmed.strip_suffix(".mrsim"))
            .unwrap_or(trimmed);
        if self.models.iter().any(|m| m == stem) {
            self.params.close();
            self.show_model(stem);
        } else {
            self.params.close();
            self.pending_open_ref_model = Some(trimmed.to_string());
        }
    }

    fn model_is_dirty(&self, name: &str) -> bool {
        (self.model.as_deref() == Some(name) && self.is_dirty())
            || self.dirty_models.iter().any(|m| m.name == name)
    }

    fn search_dirs(&self) -> Vec<PathBuf> {
        self.workspace_folder.iter().cloned().collect()
    }

    /// Whether any simulation run is currently active (shown model or background model).
    pub fn has_active_run(&self) -> bool {
        self.run.is_running()
            || self.active_run.as_ref().is_some_and(|a| {
                a.in_flight
                    || a.live
                        .as_ref()
                        .is_some_and(|l| l.status() != matrust::blocksim::live::Status::Stopped)
            })
    }

    /// Status string of the active simulation run (`"running"`, `"paused"`,
    /// `"initializing"`, `"terminating"`), or `None` when no run is active.
    pub fn active_run_status(&self) -> Option<&'static str> {
        if self.run.is_running() {
            return Some(self.run.status_text());
        }
        let active = self.active_run.as_ref()?;
        use matrust::blocksim::live::Status;
        use std::sync::atomic::Ordering;
        match active.live.as_ref() {
            Some(live) => {
                let s = live.status();
                if s != Status::Stopped && live.stop.load(Ordering::Acquire) {
                    Some("terminating")
                } else if s == Status::Stopped && active.in_flight {
                    Some("initializing")
                } else if s != Status::Stopped {
                    Some(s.name())
                } else {
                    None
                }
            }
            None if active.in_flight => Some("initializing"),
            None => None,
        }
    }

    /// Whether an inline block rename field is open.
    pub fn renaming(&self) -> bool {
        self.rename.is_some()
    }

    fn has_queued_undoable_edit(&self) -> bool {
        self.run.is_running()
            && self.in_flight.is_none()
            && self.pending_edits.iter().any(|q| {
                q.kind == EditKind::Normal
                    && !q.plan.is_save
                    && self.model.as_deref() == Some(q.plan.model.as_str())
            })
    }

    /// Number of edits queued while a simulation is running/paused.
    pub fn queued_edit_count(&self) -> usize {
        self.pending_edits
            .iter()
            .filter(|q| q.kind == EditKind::Normal && !q.plan.is_save)
            .count()
    }

    /// Whether at least one undoable edit is on the stack (or queued while paused/running).
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty() || self.has_queued_undoable_edit()
    }

    /// Whether at least one undone edit is on the redo stack.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Whether the diagram clipboard currently holds copied blocks.
    pub fn has_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }

    /// Visible warnings for the currently shown model (empty when none).
    pub fn active_warnings(&self) -> &[String] {
        self.model
            .as_deref()
            .and_then(|m| self.warnings.get(m))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Dismisses visible warnings for the currently shown model.
    pub fn dismiss_warnings(&mut self) {
        if let Some(m) = &self.model {
            self.warnings.remove(m);
        }
    }

    /// Receives a newly created or opened model from `Job::BlockDiagramNew` or
    /// `Job::BlockDiagramOpen`, storing any conversion warnings for display.
    pub fn receive_open(&mut self, s: Snapshot, model: &str, warnings: Vec<String>) {
        self.asking = false;
        self.models = s.models;
        self.logs.keep_models(&self.models);
        if let Some((_, count)) = s.opened {
            self.opens_seen = self.opens_seen.max(count);
        }
        let changed = self.model.as_deref() != Some(model);
        if changed {
            self.model = Some(model.to_string());
            self.path.clear();
            self.clear_interaction_state();
            self.params.close();
            self.run.reset();
            self.restore_active_run_for(model);
            self.scopes.close_all();
            self.logs.show_model(model);
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.fit_pending = true;
            self.user_transformed = false;
        }
        self.error = None;
        self.run_warnings.clear();
        if warnings.is_empty() {
            self.warnings.remove(model);
        } else {
            self.warnings.insert(model.to_string(), warnings);
        }
        if let Some(d) = s.diagram {
            self.diagram = Some(d);
        }
        self.revision = s.revision;
        self.engine_revision = self.engine_revision.max(s.revision);
        self.wanted = None;
        self.trim_path();
        self.prune_selection();
        if let Some(d) = &self.diagram {
            self.params.sync_from_snapshot(d);
            self.run.sync_from_diagram(d);
            self.scopes.sync_with_diagram(d);
        }
    }

    /// Opens the library side panel if hidden and focuses its search box.
    pub fn focus_library_search(&mut self) {
        self.library.focus_search();
    }

    /// Attaches the shared `Arc<Live>` for `model` (called while the worker
    /// runs or when a run finishes).
    pub fn attach_live(&mut self, model: &str, live: Arc<Live>) {
        if let Some(active) = &mut self.active_run
            && active.model == model
        {
            active.live = Some(live.clone());
        } else if live.status() != matrust::blocksim::live::Status::Stopped {
            self.active_run = Some(ActiveRun {
                model: model.to_string(),
                live: Some(live.clone()),
                in_flight: self.run.run_in_flight,
            });
        }
        self.run.attach_live(model, live);
    }

    fn restore_active_run_for(&mut self, name: &str) {
        if let Some(active) = &self.active_run
            && active.model == name
            && (active.in_flight
                || active
                    .live
                    .as_ref()
                    .is_some_and(|l| l.status() != matrust::blocksim::live::Status::Stopped))
        {
            self.run.run_in_flight = active.in_flight;
            if let Some(live) = &active.live {
                self.run.attach_live(&active.model, live.clone());
            }
        }
    }

    /// Requests starting a simulation of the shown model (Run button / Ctrl+T).
    pub fn request_run(&mut self) -> bool {
        let Some(d) = self.diagram.clone() else {
            return false;
        };
        match self.run.request_run(&d) {
            RunAction::RunStarted => {
                self.error = None;
                self.run_warnings.clear();
                self.scopes.clear_data();
                true
            }
            RunAction::CommitStopTimeThenRun(plan) => {
                self.error = None;
                self.run_warnings.clear();
                self.scopes.clear_data();
                self.queue_edit(plan);
                true
            }
            RunAction::CommitStopTime(plan) => {
                self.queue_edit(plan);
                false
            }
            RunAction::None => false,
        }
    }

    /// Toggles pause / continue directly on `Live` from the UI thread.
    #[cfg(test)]
    pub fn request_pause_or_continue(&mut self) {
        self.run.request_pause_or_continue();
    }

    /// Requests stopping the active run directly on `Live` from the UI thread
    /// (Stop button / Ctrl+Shift+T).
    pub fn request_stop(&mut self) {
        if self.run.is_running() {
            self.run.request_stop();
        } else if let Some(active) = &self.active_run
            && let Some(live) = &active.live
        {
            live.stop.store(true, std::sync::atomic::Ordering::Release);
            live.pause
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }

    /// Takes the next pending model name for `Job::BlockDiagramRun`, once
    /// no edit, save, reload, close-check, or snapshot job is pending or in flight.
    pub fn take_pending_run(&mut self) -> Option<String> {
        if self.asking
            || self.in_flight.is_some()
            || !self.pending_edits.is_empty()
            || self.pending_save.is_some()
            || self.pending_reload.is_some()
            || self.pending_close_check.is_some()
        {
            return None;
        }
        let model = self.run.take_pending_run()?;
        self.active_run = Some(ActiveRun {
            model: model.clone(),
            live: None,
            in_flight: true,
        });
        Some(model)
    }

    /// Restores run in-flight state if the worker rejected submission.
    pub fn abort_run_in_flight(&mut self) {
        self.active_run = None;
        self.run.abort_in_flight();
    }

    /// Receives completion of a `Job::BlockDiagramRun` (with optional `logsout` data).
    pub fn receive_run_finished(
        &mut self,
        finished: super::bd_run::RunFinished,
        error: Option<&str>,
        revision: u64,
    ) {
        if self
            .active_run
            .as_ref()
            .is_some_and(|a| a.model == finished.model)
        {
            self.active_run = None;
        }
        let combined_err = finished.error.clone().or_else(|| error.map(str::to_string));
        self.run_warnings = finished.warnings.clone();
        self.run.finish_run(
            finished,
            combined_err.is_none(),
            self.diagram.as_ref(),
            &mut self.logs,
        );
        if let Some(d) = &self.diagram {
            self.params
                .reconcile_after_run(d, self.run.live().map(Arc::as_ref));
        }
        self.error = combined_err.as_deref().map(clean_tool_error);
        self.note_revision(revision);
    }

    /// Receives completion of a `Job::BlockDiagramRun` (Live-only test helper).
    #[cfg(test)]
    pub fn receive_run(
        &mut self,
        model: &str,
        live: Option<Arc<Live>>,
        error: Option<&str>,
        revision: u64,
    ) {
        self.receive_run_finished(
            super::bd_run::RunFinished {
                model: model.to_string(),
                live,
                logs: None,
                warnings: Vec::new(),
                error: error.map(str::to_string),
                stopped: false,
            },
            error,
            revision,
        );
    }

    /// Names of currently selected blocks in the shown system.
    #[cfg(test)]
    pub fn selected_block_names(&self) -> Vec<String> {
        let Some(d) = &self.diagram else {
            return Vec::new();
        };
        let parent = self.parent();
        d.blocks
            .iter()
            .filter(|b| b.parent == parent && self.selected_blocks.contains(&b.handle.to_bits()))
            .map(|b| b.name.clone())
            .collect()
    }

    /// Number of currently selected line branches.
    #[cfg(test)]
    pub fn selected_line_count(&self) -> usize {
        self.selected_lines.len()
    }

    /// Sets the headless test response for the next Save As dialog.
    #[cfg(test)]
    pub fn set_test_save_as_choice(choice: Option<PathBuf>) {
        SAVE_AS_PICKER.with(|slot| {
            let mut q = slot.borrow_mut();
            q.clear();
            q.push_back(choice);
        });
    }

    /// Appends another headless test response for sequential Save As dialogs.
    #[cfg(test)]
    pub fn push_test_save_as_choice(choice: Option<PathBuf>) {
        SAVE_AS_PICKER.with(|slot| slot.borrow_mut().push_back(choice));
    }

    /// Simulates an unavailable system file picker in headless tests (S8).
    #[cfg(test)]
    pub fn set_test_picker_unavailable(msg: Option<String>) {
        PICKER_UNAVAILABLE.with(|slot| *slot.borrow_mut() = msg);
    }

    /// A finished job reported the Registry revision `revision`.
    pub fn note_revision(&mut self, revision: u64) {
        self.engine_revision = revision;
        if revision != self.revision && self.wanted.is_none() {
            self.wanted = Some((self.model.clone(), self.revision));
        }
    }

    /// Asks for a fresh model list and copy (opening the menu or the tab).
    pub fn refresh(&mut self) {
        self.wanted = Some((self.model.clone(), 0));
    }

    /// The next edit job `(model, statements)` to send to the worker, if any.
    pub fn take_pending_edit(&mut self) -> Option<(String, Vec<String>)> {
        if self.asking || self.in_flight.is_some() {
            return None;
        }
        let next = self.pending_edits.pop_front()?;
        let model = next.plan.model.clone();
        let stmts = match next.kind {
            EditKind::Undo => next.plan.undo.clone(),
            EditKind::Normal | EditKind::Redo => next.plan.forward.clone(),
        };
        self.in_flight = Some(next);
        self.asking = true;
        Some((model, stmts))
    }

    /// Restores in-flight state if the worker rejected submission.
    pub fn abort_in_flight(&mut self) {
        self.asking = false;
        self.in_flight = None;
    }

    /// The snapshot job to send, once.
    pub fn take_wanted(&mut self) -> Option<(Option<String>, u64)> {
        if self.asking
            || self.in_flight.is_some()
            || self.pending_save.is_some()
            || self.pending_reload.is_some()
            || self.pending_close_check.is_some()
        {
            return None;
        }
        let w = self.wanted.take()?;
        self.asking = true;
        Some(w)
    }

    /// Queues a desktop save operation (`SaveExisting`, `OverwriteConfirmed`, or `SaveAs`).
    pub fn queue_save(&mut self, model: String, kind: BdSaveKind) {
        self.pending_save = Some((model, kind));
    }

    /// Takes the next pending desktop save job once all earlier edits have finished.
    pub fn take_pending_save(&mut self) -> Option<(String, BdSaveKind)> {
        if self.asking || self.in_flight.is_some() || !self.pending_edits.is_empty() {
            return None;
        }
        let save = self.pending_save.take()?;
        self.asking = true;
        Some(save)
    }

    /// Queues reloading a model from disk after a conflict decision.
    pub fn queue_reload(&mut self, model: String, path: PathBuf) {
        self.pending_reload = Some((model, path));
    }

    /// Takes the next pending reload job once earlier edits have finished.
    pub fn take_pending_reload(&mut self) -> Option<(String, PathBuf)> {
        if self.asking || self.in_flight.is_some() || !self.pending_edits.is_empty() {
            return None;
        }
        let reload = self.pending_reload.take()?;
        self.asking = true;
        Some(reload)
    }

    /// Queues a worker-verified clean close behind any pending edits or active run.
    pub fn queue_close_check(&mut self, model: String) {
        self.pending_close_check = Some(model);
    }

    /// Takes the next pending clean-close check after earlier edits and saves finish.
    pub fn take_pending_close_check(&mut self) -> Option<String> {
        if self.asking
            || self.in_flight.is_some()
            || !self.pending_edits.is_empty()
            || self.pending_save.is_some()
            || self.pending_reload.is_some()
        {
            return None;
        }
        let model = self.pending_close_check.take()?;
        self.asking = true;
        Some(model)
    }

    /// Queues an edit plan to run on the engine.
    pub fn queue_edit(&mut self, plan: EditPlan) {
        self.pending_edits.push_back(QueuedEdit {
            plan,
            kind: EditKind::Normal,
            from_params: false,
            select_pasted: Vec::new(),
            moves: Vec::new(),
        });
    }

    /// Queues a Move plan and remembers the new positions so a move dropped
    /// during a run stays where it was dropped until it applies (N10).
    fn queue_move(&mut self, d: &Diagram, plan: EditPlan, moves: &[(usize, [f64; 4])]) {
        let moves = moves
            .iter()
            .filter_map(|&(i, pos)| Some((d.blocks.get(i)?.handle.to_bits(), pos)))
            .collect();
        self.pending_edits.push_back(QueuedEdit {
            plan,
            kind: EditKind::Normal,
            from_params: false,
            select_pasted: Vec::new(),
            moves,
        });
    }

    /// Draws moves that are queued or applying at their new place: patches
    /// `d` and returns the original positions for [`Self::restore_positions`].
    fn preview_queued_moves(&self, d: &mut Diagram) -> Vec<(usize, [f64; 4])> {
        let mut old = Vec::new();
        for q in self.in_flight.iter().chain(self.pending_edits.iter()) {
            if q.kind != EditKind::Normal || q.plan.model != d.name {
                continue;
            }
            for &(h, pos) in &q.moves {
                if let Some(i) = d.blocks.iter().position(|b| b.handle.to_bits() == h) {
                    old.push((i, d.blocks[i].position));
                    d.blocks[i].position = pos;
                }
            }
        }
        old
    }

    fn restore_positions(d: &mut Diagram, old: Vec<(usize, [f64; 4])>) {
        for (i, pos) in old.into_iter().rev() {
            if let Some(b) = d.blocks.get_mut(i) {
                b.position = pos;
            }
        }
    }

    pub(super) fn queue_params_edit(&mut self, plan: EditPlan) {
        self.pending_edits.push_back(QueuedEdit {
            plan,
            kind: EditKind::Normal,
            from_params: true,
            select_pasted: Vec::new(),
            moves: Vec::new(),
        });
    }

    /// Queues the inverse statements of the last edit (Ctrl+Z / Undo), or
    /// cancels the most recently queued edit if a simulation is running/paused.
    pub fn request_undo(&mut self) -> bool {
        if self.in_flight.is_some() {
            return false;
        }
        if self.run.is_running()
            && let Some(shown) = self.model.as_deref()
            && let Some(pos) = self.pending_edits.iter().rposition(|q| {
                q.kind == EditKind::Normal && !q.plan.is_save && q.plan.model == shown
            })
        {
            self.pending_edits.remove(pos);
            return true;
        }
        if !self.pending_edits.is_empty() {
            return false;
        }
        let Some(shown) = self.model.as_deref() else {
            return false;
        };
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        if prev.undo.is_empty() || prev.model != shown {
            return false;
        }
        self.pending_edits.push_back(QueuedEdit {
            plan: prev,
            kind: EditKind::Undo,
            from_params: false,
            select_pasted: Vec::new(),
            moves: Vec::new(),
        });
        true
    }

    /// Queues the forward statements of the last undone edit (Ctrl+Y / Ctrl+Shift+Z / Redo).
    pub fn request_redo(&mut self) -> bool {
        if self.in_flight.is_some() || !self.pending_edits.is_empty() {
            return false;
        }
        let Some(shown) = self.model.as_deref() else {
            return false;
        };
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        if next.forward.is_empty() || next.model != shown {
            return false;
        }
        self.pending_edits.push_back(QueuedEdit {
            plan: next,
            kind: EditKind::Redo,
            from_params: false,
            select_pasted: Vec::new(),
            moves: Vec::new(),
        });
        true
    }

    fn copy_blocks(&mut self, d: &Diagram, targets: &[usize]) -> bool {
        let Some(clip) = bd_edit::copy_selection(d, targets) else {
            return false;
        };
        self.clipboard = Some(clip);
        true
    }

    fn cut_blocks(&mut self, d: &Diagram, targets: &[usize]) -> bool {
        if !self.copy_blocks(d, targets) {
            return false;
        }
        if let Some(mut plan) = bd_edit::plan_delete(d, targets, &[]) {
            plan.label = "Cut".into();
            self.selected_blocks.clear();
            self.selected_lines.clear();
            self.queue_edit(plan);
            return true;
        }
        false
    }

    fn paste_into(&mut self, d: &Diagram, parent: &str, view: egui::Rect) -> bool {
        let Some(clip) = &mut self.clipboard else {
            return false;
        };
        let mut offset = bd_edit::paste_offset(clip, clip.paste_count);
        // Another system, or a view that has moved on since the copy: the new
        // blocks appear in the middle of what is shown.
        let [l, t, r, b] = bd_edit::pasted_bounds(clip, offset);
        let shown = |p| view.contains(self.camera.to_screen(view.min, p));
        if !(shown([l, t]) && shown([r, b])) {
            let mut to = self.camera.to_model(view.min, view.center());
            // Not on top of the blocks of the paste before.
            to = to.map(|v| v + 2. * bd_edit::GRID * clip.paste_count as f64);
            for (axis, (from, to)) in [(l + r, to[0]), (t + b, to[1])].into_iter().enumerate() {
                offset[axis] += bd_edit::snap(to - from / 2.);
            }
        }
        let Some((plan, names)) = bd_edit::plan_paste(d, parent, clip, offset) else {
            return false;
        };
        clip.paste_count += 1;
        let select_pasted = names.into_iter().map(|n| (parent.to_string(), n)).collect();
        self.pending_edits.push_back(QueuedEdit {
            plan,
            kind: EditKind::Normal,
            from_params: false,
            select_pasted,
            moves: Vec::new(),
        });
        true
    }

    /// Saves the currently shown model. Untitled models (with no backing file yet)
    /// are routed through the Save As picker so first Save never overwrites an
    /// unopened `<name>.mrsim` file in the current folder.
    pub fn request_save(&mut self) -> bool {
        let Some(d) = self.diagram.as_ref() else {
            return false;
        };
        if d.file.is_none() {
            return self.request_save_as(None);
        }
        let model = d.name.clone();
        self.queue_save(model, BdSaveKind::SaveExisting);
        true
    }

    /// Opens the Save As picker (or uses `explicit` when provided) and queues
    /// a `SaveAs` job for the currently shown model. Falls back to an inline
    /// path prompt when the system file picker cannot open.
    pub fn request_save_as(&mut self, explicit: Option<PathBuf>) -> bool {
        let Some(model) = self.model.clone() else {
            return false;
        };
        let current = self.diagram.as_ref().and_then(|d| d.file.clone());
        if let Some(path) = explicit {
            self.queue_save(model, BdSaveKind::SaveAs(path));
            return true;
        }
        match pick_save_as_outcome(&model, current.as_deref()) {
            PickerOutcome::Picked(path) => {
                self.queue_save(model, BdSaveKind::SaveAs(path));
                true
            }
            PickerOutcome::Cancelled => false,
            PickerOutcome::Unavailable(reason) => {
                self.open_path_prompt_save_as(model, reason, current.as_deref());
                false
            }
        }
    }

    /// Applies a successful `Job::BlockDiagramSave` snapshot to the view.
    pub fn receive_save_snapshot(&mut self, saved_model: &str, s: Snapshot, revision: u64) {
        self.asking = false;
        self.error = None;
        self.models = s.models;
        let matches_shown = self.model.as_deref() == Some(saved_model)
            || s.diagram
                .as_ref()
                .is_some_and(|d| self.model.as_deref() == Some(d.name.as_str()));
        if matches_shown && let Some(d) = s.diagram {
            self.saved = true;
            let renamed = self.model.as_deref() != Some(d.name.as_str());
            if renamed {
                if let Some(old_name) = self.model.take()
                    && let Some(w) = self.warnings.remove(&old_name)
                {
                    self.warnings.insert(d.name.clone(), w);
                }
                // The model is the same one under a new name: its curves and its
                // undo list stay.
                let new = d.name.as_str();
                for plan in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
                    bd_edit::rename_model_in_plan(plan, saved_model, new);
                }
                self.run.rename_model(saved_model, new);
                self.logs.rename_model(saved_model, new);
                for shown in self.recent.iter_mut().filter(|m| *m == saved_model) {
                    *shown = new.to_string();
                }
                self.model = Some(new.to_string());
            }
            self.diagram = Some(d);
        }
        self.logs.keep_models(&self.models);
        self.revision = s.revision;
        self.engine_revision = self.engine_revision.max(revision).max(s.revision);
        self.prune_selection();
        self.trim_path();
        if let Some(d) = &self.diagram {
            self.params.sync_from_snapshot(d);
            self.run.sync_from_diagram(d);
            self.scopes.sync_with_diagram(d);
            self.interactive.sync_with_diagram(d, self.run.is_running());
        }
    }

    /// Records a failed `Job::BlockDiagramSave` inline while preserving the diagram.
    pub fn receive_save_error(&mut self, err: String, revision: u64) {
        self.asking = false;
        self.error = Some(err);
        self.engine_revision = self.engine_revision.max(revision);
    }

    /// Applies a reloaded diagram from disk, clearing local undo/redo history.
    pub fn receive_reload(&mut self, s: Snapshot, model: &str, warnings: Vec<String>) {
        self.receive_open(s, model, warnings);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.clear_interaction_state();
    }

    /// Receives the reply of a `BlockDiagramEdit` job. On error, records the
    /// error inline and keeps the previous snapshot untouched.
    pub fn receive_edit(&mut self, result: Result<Snapshot, String>, revision: u64) {
        self.asking = false;
        let finished = self.in_flight.take();
        let from_params = finished.as_ref().is_some_and(|f| f.from_params);
        let edited_shown = finished
            .as_ref()
            .is_none_or(|f| self.model.as_deref() == Some(f.plan.model.as_str()));
        match result {
            Ok(s) => {
                self.error = None;
                self.models = s.models;
                let prev_handles: HashSet<u64> = self
                    .diagram
                    .as_ref()
                    .map(|d| d.blocks.iter().map(|b| b.handle.to_bits()).collect())
                    .unwrap_or_default();
                let mut added_handle: Option<u64> = None;
                let mut pasted_handles: Vec<u64> = Vec::new();
                let mut added_undo_stmt: Option<String> = None;
                if edited_shown {
                    if let Some(d) = s.diagram {
                        let renamed = self.model.as_deref() != Some(d.name.as_str());
                        if renamed {
                            if let Some(old_name) = self.model.take() {
                                self.logs.rename_model(&old_name, &d.name);
                                if let Some(w) = self.warnings.remove(&old_name) {
                                    self.warnings.insert(d.name.clone(), w);
                                }
                            }
                            self.model = Some(d.name.clone());
                            self.undo_stack.clear();
                            self.redo_stack.clear();
                        }
                        if let Some(done) = &finished
                            && done.kind != EditKind::Undo
                            && let Some((target_parent, expected_name)) = &done.plan.select_added
                        {
                            let added_idx = d
                                .blocks
                                .iter()
                                .enumerate()
                                .filter(|(_, b)| {
                                    b.parent == *target_parent
                                        && !prev_handles.contains(&b.handle.to_bits())
                                })
                                .find(|(_, b)| b.name == *expected_name)
                                .map(|(i, _)| i)
                                .or_else(|| {
                                    d.blocks.iter().rposition(|b| {
                                        b.parent == *target_parent
                                            && !prev_handles.contains(&b.handle.to_bits())
                                    })
                                })
                                .or_else(|| d.block_in(target_parent, expected_name));
                            if let Some(idx) = added_idx {
                                added_undo_stmt = Some(format!(
                                    "delete_block({});",
                                    bd_edit::matlab_char(&d.block_path(idx))
                                ));
                                if self.parent() == *target_parent {
                                    added_handle = Some(d.blocks[idx].handle.to_bits());
                                }
                            }
                        }
                        if let Some(done) = &finished
                            && done.kind != EditKind::Undo
                            && !done.select_pasted.is_empty()
                        {
                            let cur_parent = self.parent();
                            for (target_parent, name) in &done.select_pasted {
                                if *target_parent == cur_parent
                                    && let Some(idx) = d.block_in(target_parent, name)
                                {
                                    pasted_handles.push(d.blocks[idx].handle.to_bits());
                                }
                            }
                        }
                        self.diagram = Some(d);
                    } else if self
                        .model
                        .as_ref()
                        .is_some_and(|m| !self.models.contains(m))
                    {
                        self.model = None;
                        self.diagram = None;
                        self.path.clear();
                        self.clear_interaction_state();
                        self.undo_stack.clear();
                        self.redo_stack.clear();
                    }
                } else if let Some(d) = s.diagram
                    && self.model.as_deref() == Some(d.name.as_str())
                {
                    self.diagram = Some(d);
                }
                if edited_shown && let Some(mut done) = finished {
                    match done.kind {
                        EditKind::Normal => {
                            if !done.plan.is_save && !done.plan.undo.is_empty() {
                                if let Some(undo_stmt) = added_undo_stmt {
                                    done.plan.undo = vec![undo_stmt];
                                }
                                if self.undo_stack.len() >= MAX_UNDO {
                                    self.undo_stack.remove(0);
                                }
                                self.undo_stack.push(done.plan);
                                self.redo_stack.clear();
                            }
                        }
                        EditKind::Undo => {
                            if !done.plan.forward.is_empty() {
                                if self.redo_stack.len() >= MAX_UNDO {
                                    self.redo_stack.remove(0);
                                }
                                self.redo_stack.push(done.plan);
                            }
                        }
                        EditKind::Redo => {
                            if !done.plan.undo.is_empty() {
                                if let Some(undo_stmt) = added_undo_stmt {
                                    done.plan.undo = vec![undo_stmt];
                                }
                                if self.undo_stack.len() >= MAX_UNDO {
                                    self.undo_stack.remove(0);
                                }
                                self.undo_stack.push(done.plan);
                            }
                        }
                    }
                }
                self.revision = s.revision;
                self.engine_revision = self.engine_revision.max(revision).max(s.revision);
                if !pasted_handles.is_empty() {
                    self.selected_blocks = pasted_handles;
                    self.selected_lines.clear();
                } else if let Some(h) = added_handle {
                    self.selected_blocks = vec![h];
                    self.selected_lines.clear();
                }
                self.prune_selection();
                self.trim_path();
                if let Some(d) = &self.diagram {
                    self.params.sync_after_edit(d, from_params);
                    self.run.sync_from_diagram(d);
                    self.scopes.sync_with_diagram(d);
                    self.interactive.sync_with_diagram(d, self.run.is_running());
                    if edited_shown && self.run.on_edit_finished(&d.name, true) {
                        self.scopes.clear_data();
                    }
                } else if edited_shown {
                    self.params.close();
                    self.run.reset();
                    self.scopes.close_all();
                    self.logs.reset();
                    self.interactive.close_all();
                }
                self.logs.keep_models(&self.models);
            }
            Err(err) => {
                if edited_shown {
                    if let Some(m) = self.model.clone() {
                        self.run.on_edit_finished(&m, false);
                    }
                    let cleaned = clean_tool_error(&err);
                    if from_params {
                        self.params.on_edit_error(cleaned);
                    } else {
                        self.error = Some(cleaned);
                    }
                }
                self.engine_revision = self.engine_revision.max(revision);
            }
        }
    }

    /// Shows model `name` from its root; its copy is asked for.
    pub fn show_model(&mut self, name: &str) {
        self.recent.retain(|m| m != name);
        self.recent.push(name.to_string());
        if self.recent.len() > 32 {
            self.recent.remove(0);
        }
        if self.model.as_deref() != Some(name) {
            self.model = Some(name.to_string());
            self.diagram = None;
            self.path.clear();
            self.clear_interaction_state();
            self.params.close();
            self.run.reset();
            self.restore_active_run_for(name);
            self.scopes.close_all();
            self.logs.show_model(name);
            self.interactive.close_all();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.error = None;
            self.run_warnings.clear();
            self.fit_pending = true;
            self.user_transformed = false;
        }
        self.wanted = Some((self.model.clone(), 0));
    }

    fn clear_interaction_state(&mut self) {
        self.saved = false;
        self.selected_blocks.clear();
        self.selected_lines.clear();
        self.rename = None;
        self.context_block = None;
        self.context_line_src = None;
        self.last_hover_tooltip = None;
        self.gesture = Gesture::None;
        self.library.clear_drag();
    }

    fn prune_selection(&mut self) {
        let Some(d) = &self.diagram else {
            self.selected_blocks.clear();
            self.selected_lines.clear();
            self.rename = None;
            return;
        };
        let parent = self.parent();
        self.selected_blocks.retain(|&h| {
            d.blocks
                .iter()
                .any(|b| b.parent == parent && b.handle.to_bits() == h)
        });
        self.selected_lines.retain(|&(sh, dh)| {
            let Some(src) = d.port_by_handle(f64::from_bits(sh)) else {
                return false;
            };
            let Some(dst) = d.port_by_handle(f64::from_bits(dh)) else {
                return false;
            };
            d.blocks[src.block].parent == parent
                && d.lines
                    .iter()
                    .any(|l| l.src == src && l.dsts.contains(&dst))
        });
        if let Some(ren) = &self.rename
            && !d
                .blocks
                .iter()
                .any(|b| b.parent == parent && b.handle.to_bits() == ren.block_handle)
        {
            self.rename = None;
        }
        if let Some(ctx_h) = self.context_block
            && !d
                .blocks
                .iter()
                .any(|b| b.parent == parent && b.handle.to_bits() == ctx_h)
        {
            self.context_block = None;
        }
        if let Some(ctx_lh) = self.context_line_src {
            let valid = d
                .port_by_handle(f64::from_bits(ctx_lh))
                .and_then(|src| d.blocks.get(src.block))
                .is_some_and(|b| b.parent == parent);
            if !valid {
                self.context_line_src = None;
            }
        }
    }

    /// Takes a snapshot; true when open_system named a model since the last
    /// one, so the caller opens or focuses the tab. load_system does not.
    pub fn receive(&mut self, s: Snapshot) -> bool {
        self.asking = false;
        self.models = s.models;
        self.logs.keep_models(&self.models);
        let mut opened = false;
        if let Some((name, count)) = s.opened
            && count != self.opens_seen
        {
            self.opens_seen = count;
            opened = true;
            if self.model.as_deref() != Some(name.as_str()) {
                self.show_model(&name);
                // The copy just received is of the former model.
                self.revision = s.revision;
                self.engine_revision = self.engine_revision.max(s.revision);
                return true;
            }
        }
        if let Some(d) = s.diagram
            && self.model.as_deref() == Some(d.name.as_str())
        {
            self.diagram = Some(d);
        }
        let mut closed = false;
        if self
            .model
            .as_ref()
            .is_some_and(|m| !self.models.contains(m))
        {
            self.model = None;
            self.diagram = None;
            self.path.clear();
            self.clear_interaction_state();
            self.params.close();
            self.run.reset();
            self.scopes.close_all();
            self.logs.reset();
            self.interactive.close_all();
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.error = None;
            self.run_warnings.clear();
            closed = true;
        }
        self.recent.retain(|m| self.models.contains(m));
        // R9: after the shown model closes, show the one used most recently
        // that is still loaded; a single loaded model is always shown.
        let next = if closed {
            self.recent.last().or(self.models.first()).cloned()
        } else if self.models.len() == 1 {
            Some(self.models[0].clone())
        } else {
            None
        };
        if self.model.is_none()
            && self.open
            && let Some(next) = next
        {
            self.show_model(&next);
        }
        self.revision = s.revision;
        if self.engine_revision > self.revision && self.wanted.is_none() {
            self.wanted = Some((self.model.clone(), self.revision));
        }
        self.trim_path();
        self.prune_selection();
        if let Some(d) = &self.diagram {
            self.params.sync_from_snapshot(d);
            self.run.sync_from_diagram(d);
            self.scopes.sync_with_diagram(d);
            self.interactive.sync_with_diagram(d, self.run.is_running());
        }
        opened
    }

    /// Drops path steps whose subsystem is gone (deleted or renamed).
    fn trim_path(&mut self) {
        let Some(d) = &self.diagram else {
            return;
        };
        let mut keep = 0;
        while keep < self.path.len() {
            let parent = bd_canvas::parent_of(&self.path[..=keep]);
            if d.subsystem_at(&parent).is_none() {
                break;
            }
            keep += 1;
        }
        if keep < self.path.len() {
            self.path.truncate(keep);
            self.clear_interaction_state();
            self.fit_pending = true;
        }
    }

    /// The parent string of the shown system's blocks.
    pub fn parent(&self) -> String {
        bd_canvas::parent_of(&self.path)
    }

    /// Opens subsystem block `i` of the shown system.
    pub fn enter(&mut self, i: usize) -> bool {
        let Some(d) = &self.diagram else {
            return false;
        };
        if i >= d.blocks.len() || d.blocks[i].parent != self.parent() || !bd_canvas::opens(d, i) {
            return false;
        }
        self.path.push(d.blocks[i].name.clone());
        self.clear_interaction_state();
        self.fit_pending = true;
        self.user_transformed = false;
        true
    }

    /// Goes up to the system `depth` steps below the root (0 = model root).
    pub fn up_to(&mut self, depth: usize) {
        if depth < self.path.len() {
            self.path.truncate(depth);
            self.clear_interaction_state();
            self.fit_pending = true;
            self.user_transformed = false;
        }
    }

    /// Navigates to the parent system of `block_path` if it differs from the
    /// currently visible system.
    fn navigate_to_block_parent(&mut self, block_path: &str) {
        let Some(d) = &self.diagram else {
            return;
        };
        let Some(bi) = (0..d.blocks.len()).find(|&i| d.block_path(i) == block_path) else {
            return;
        };
        let target_parent = &d.blocks[bi].parent;
        if *target_parent == self.parent() {
            return;
        }
        let new_path = if target_parent.is_empty() {
            Vec::new()
        } else {
            let parts =
                matrust::blocksim::registry::split_path(&format!("{}/{target_parent}", d.name));
            parts.into_iter().skip(1).collect()
        };
        self.path = new_path;
        self.clear_interaction_state();
        self.fit_pending = true;
        self.user_transformed = false;
    }

    /// Breadcrumb labels: the model, then each open subsystem.
    pub fn crumbs(&self) -> Vec<String> {
        self.model
            .iter()
            .cloned()
            .chain(self.path.iter().cloned())
            .collect()
    }

    /// Fits the shown system into `view`.
    pub fn fit(&mut self, view: egui::Rect) {
        let bounds = self.diagram.as_ref().and_then(|d| {
            let blocks = bd_canvas::system_blocks(d, &self.parent());
            bd_canvas::bounds(d, &blocks)
        });
        self.camera.fit(view, bounds);
        self.fit_pending = false;
        self.user_transformed = false;
        self.last_fit_view_size = Some(view.size());
        self.last_fit_camera = Some(self.camera);
    }

    /// Status-bar text (errors are shown in the inline error strip, never
    /// repeated in the status line).
    pub fn status(&self) -> String {
        match (&self.model, &self.diagram) {
            (None, _) if self.models.is_empty() => "No block diagrams are loaded".into(),
            (None, _) => format!("{} block diagrams loaded", self.models.len()),
            (Some(m), None) => format!("Reading {m}..."),
            (Some(_), Some(d)) => {
                let parent = self.parent();
                let n = bd_canvas::system_blocks(d, &parent).len();
                // The file with its ending: a model can lie beside its own
                // copy in the other format.
                let file = d.file.as_ref().and_then(|f| f.file_name());
                let mut path = self.crumbs();
                if let (Some(file), Some(top)) = (file, path.first_mut()) {
                    *top = file.to_string_lossy().into_owned();
                }
                let saved = self.saved && !d.dirty;
                let mut text = format!(
                    "{}{} \u{b7} {n} block{}",
                    if saved { "Saved " } else { "" },
                    path.join(" > "),
                    if n == 1 { "" } else { "s" }
                );
                if !self.run_warnings.is_empty() {
                    let has_alg_loop = self
                        .run_warnings
                        .iter()
                        .any(|w| w.to_ascii_lowercase().contains("algebraic loop"));
                    if has_alg_loop {
                        text.push_str(" \u{b7} algebraic loop warning");
                    } else {
                        text.push_str(" \u{b7} warning");
                    }
                }
                if self.error.is_none() && self.run.has_finished() && !shows_results(d) {
                    text.push_str(
                        " \u{b7} the results are in the Workspace; add a Scope to see a curve",
                    );
                }
                text
            }
        }
    }

    fn selected_block_indices(&self, d: &Diagram, parent: &str) -> Vec<usize> {
        d.blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                b.parent == parent && self.selected_blocks.contains(&b.handle.to_bits())
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn selected_branch_refs(&self, d: &Diagram, parent: &str) -> Vec<(PortRef, PortRef)> {
        let mut out = Vec::new();
        for &(sh, dh) in &self.selected_lines {
            let Some(src) = d.port_by_handle(f64::from_bits(sh)) else {
                continue;
            };
            let Some(dst) = d.port_by_handle(f64::from_bits(dh)) else {
                continue;
            };
            if d.blocks[src.block].parent == parent {
                out.push((src, dst));
            }
        }
        out
    }

    fn select_line_hit(&mut self, d: &Diagram, hit: bd_canvas::LineHit, shift: bool) {
        let branches: Vec<(u64, u64)> = match hit.dst {
            Some(dst) => vec![(
                d.port_handle(hit.src).to_bits(),
                d.port_handle(dst).to_bits(),
            )],
            None => d.lines[hit.line]
                .dsts
                .iter()
                .map(|&dst| {
                    (
                        d.port_handle(hit.src).to_bits(),
                        d.port_handle(dst).to_bits(),
                    )
                })
                .collect(),
        };
        if !shift {
            self.selected_blocks.clear();
            self.selected_lines = branches;
            return;
        }
        let all_in = branches.iter().all(|b| self.selected_lines.contains(b));
        if all_in {
            self.selected_lines.retain(|b| !branches.contains(b));
        } else {
            for b in branches {
                if !self.selected_lines.contains(&b) {
                    self.selected_lines.push(b);
                }
            }
        }
    }

    fn start_rename(&mut self, d: &Diagram, i: usize) {
        let b = &d.blocks[i];
        self.selected_blocks = vec![b.handle.to_bits()];
        self.selected_lines.clear();
        self.rename = Some(RenameState {
            block_handle: b.handle.to_bits(),
            text: b.name.clone(),
            focus_requested: true,
            armed: false,
        });
    }

    /// The tab's content: breadcrumb + toolbar bar, optional library side
    /// panel, canvas, and optional inline error strip, or the empty state.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let p = tokens::palette(ui.ctx());
        if self.model.is_none() {
            self.canvas_rect = None;
            self.painted = Default::default();
            self.scopes.close_all();
            self.interactive.close_all();
            self.chooser(ui);
            return;
        }
        self.run.poll();
        if let Some(live) = self.run.live() {
            if let Some(d) = &self.diagram {
                self.params.sync_live_tunes(d, live);
            }
            for err in live.take_tune_errors() {
                if let Some(d) = &self.diagram {
                    self.params.on_live_tune_error(d, &err);
                }
                self.error = Some(err);
            }
        }
        if self.run.is_running() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        if !self.renaming() {
            if ui.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::T,
                ) || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::T)
            }) {
                self.request_stop();
            } else if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::T)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::T)
            }) {
                self.request_run();
            } else if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::F)
            }) {
                self.focus_library_search();
            }
        }
        let busy = self.asking || self.in_flight.is_some();
        egui::Panel::top("bd_toolbar")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.set_min_height(tokens::CONTROL);
                let btn_w = |ui: &egui::Ui, text: &str| -> f32 {
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    ui.painter()
                        .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE)
                        .size()
                        .x
                        + 2.0 * ui.spacing().button_padding.x
                };
                let zoom_label = format!("{:.0}%", self.camera.zoom * 100.);
                let zoom_w = {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    ui.painter()
                        .layout_no_wrap(zoom_label.clone(), font, egui::Color32::WHITE)
                        .size()
                        .x
                };
                let sep_w = 6.0;
                let left_fixed_w =
                    btn_w(ui, "Library") + btn_w(ui, "Logged Signals") + 3.0 * tokens::XS + sep_w;
                let right_w = btn_w(ui, "Undo")
                    + btn_w(ui, "Redo")
                    + btn_w(ui, "Open\u{2026}")
                    + btn_w(ui, "Save")
                    + btn_w(ui, "Save As")
                    + btn_w(ui, "Close")
                    + btn_w(ui, "Fit")
                    + zoom_w
                    + sep_w
                    + 8.0 * tokens::XS;
                let avail_w = ui.available_width();
                let crumb_min_w = 96.0;
                let single_row = avail_w >= left_fixed_w + crumb_min_w + right_w + tokens::XS;

                let mut toggle_lib = false;
                let mut toggle_logs = false;
                let mut nav_up: Option<usize> = None;
                let mut switch_model: Option<String> = None;
                let mut do_fit = false;
                let mut do_close = false;
                let mut do_save_as = false;
                let mut do_save = false;
                let mut do_open = false;
                let mut do_redo = false;
                let mut do_undo = false;
                let can_redo = !busy && self.can_redo();
                let can_undo = !busy && self.can_undo();
                let crumbs = self.crumbs();
                let last = crumbs.len().saturating_sub(1);
                let lib_open = self.library.open;
                let logs_open = self.logs.open;
                let model_choices: Vec<(String, bool)> = self
                    .models
                    .iter()
                    .map(|m| (m.clone(), self.model_is_dirty(m)))
                    .collect();
                let current_model = self.model.clone().unwrap_or_default();

                let render_left =
                    |ui: &mut egui::Ui,
                     crumb_max_w: f32,
                     toggle_lib: &mut bool,
                     toggle_logs: &mut bool,
                     nav_up: &mut Option<usize>,
                     switch_model: &mut Option<String>| {
                        ui.spacing_mut().item_spacing.x = tokens::XS;
                        if tokens::toggle(ui, lib_open, "Library")
                            .on_hover_text("Toggle block library browser (Ctrl+F to search)")
                            .clicked()
                        {
                            *toggle_lib = true;
                        }
                        if tokens::toggle(ui, logs_open, "Logged Signals")
                            .on_hover_text("Toggle Logged Signals viewer")
                            .clicked()
                        {
                            *toggle_logs = true;
                        }
                        ui.separator();
                        ui.allocate_ui_with_layout(
                            egui::vec2(crumb_max_w.max(40.0), tokens::CONTROL),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_max_width(crumb_max_w.max(40.0));
                                ui.spacing_mut().item_spacing.x = tokens::XS;
                                if crumbs.len() == 1 {
                                    let selected = &crumbs[0];
                                    let combo_w = (crumb_max_w.max(48.0) - 2.0).min(360.0);
                                    let mut chosen = current_model.clone();
                                    egui::ComboBox::from_id_salt("bd_model_switcher")
                                        .width(combo_w)
                                        .truncate()
                                        .selected_text(
                                            RichText::new(selected).color(p.text).strong(),
                                        )
                                        .show_ui(ui, |ui| {
                                            if model_choices.is_empty() {
                                                ui.label(
                                                    RichText::new(selected).color(p.text).strong(),
                                                );
                                            } else {
                                                for (m, dirty) in &model_choices {
                                                    let item_label = if *dirty {
                                                        format!("{m} *")
                                                    } else {
                                                        m.clone()
                                                    };
                                                    if ui
                                                        .selectable_value(
                                                            &mut chosen,
                                                            m.clone(),
                                                            item_label,
                                                        )
                                                        .clicked()
                                                        && *m != current_model
                                                    {
                                                        *switch_model = Some(m.clone());
                                                    }
                                                }
                                            }
                                        })
                                        .response
                                        .on_hover_text(format!("Switch loaded model ({selected})"));
                                } else {
                                    for (k, c) in crumbs.iter().enumerate() {
                                        if k > 0 {
                                            ui.label(RichText::new(">").color(p.text_muted));
                                        }
                                        if k == last {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(c).color(p.text).strong(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(c);
                                        } else {
                                            let font = egui::TextStyle::Button.resolve(ui.style());
                                            let galley = ui.painter().layout_no_wrap(
                                                c.clone(),
                                                font.clone(),
                                                p.accent,
                                            );
                                            let size = egui::vec2(
                                                galley.size().x + tokens::S,
                                                (galley.size().y + tokens::XS)
                                                    .max(tokens::INTERACT_HEIGHT),
                                            );
                                            let (rect, resp) =
                                                ui.allocate_exact_size(size, egui::Sense::click());
                                            let hovered = resp.hovered() || resp.has_focus();
                                            let text_color =
                                                if hovered { p.accent_text } else { p.accent };
                                            if hovered {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    tokens::CHIP_RADIUS as f32,
                                                    p.accent_soft,
                                                );
                                            }
                                            let text_galley = ui.painter().layout_no_wrap(
                                                c.clone(),
                                                font,
                                                text_color,
                                            );
                                            let text_pos = egui::pos2(
                                                rect.center().x - text_galley.size().x * 0.5,
                                                rect.center().y - text_galley.size().y * 0.5,
                                            );
                                            ui.painter().galley(
                                                text_pos,
                                                text_galley.clone(),
                                                text_color,
                                            );
                                            if hovered {
                                                let y = text_pos.y + text_galley.size().y - 1.0;
                                                ui.painter().line_segment(
                                                    [
                                                        egui::pos2(text_pos.x, y),
                                                        egui::pos2(
                                                            text_pos.x + text_galley.size().x,
                                                            y,
                                                        ),
                                                    ],
                                                    egui::Stroke::new(1.0, text_color),
                                                );
                                            }
                                            let resp = resp
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(format!("Go up to {c}"));
                                            if resp.clicked() {
                                                *nav_up = Some(k);
                                            }
                                        }
                                    }
                                }
                            },
                        );
                    };

                if single_row {
                    ui.horizontal(|ui| {
                        let crumb_w =
                            (avail_w - left_fixed_w - right_w - tokens::XS).max(crumb_min_w);
                        render_left(
                            ui,
                            crumb_w,
                            &mut toggle_lib,
                            &mut toggle_logs,
                            &mut nav_up,
                            &mut switch_model,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Fit").on_hover_text("Fit to view").clicked() {
                                do_fit = true;
                            }
                            ui.label(RichText::new(&zoom_label).color(p.text_muted));
                            ui.separator();
                            if ui
                                .add_enabled(!busy, egui::Button::new("Close"))
                                .on_hover_text("Close model (close_system)")
                                .clicked()
                            {
                                do_close = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Save As"))
                                .on_hover_text("Save model under a new file name (Ctrl+Shift+S)")
                                .clicked()
                            {
                                do_save_as = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Save"))
                                .on_hover_text("Save model (Ctrl+S)")
                                .clicked()
                            {
                                do_save = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Open\u{2026}"))
                                .on_hover_text("Open model (.slx, .mrsim, .mdl)")
                                .clicked()
                            {
                                do_open = true;
                            }
                            if ui
                                .add_enabled(can_redo, egui::Button::new("Redo"))
                                .on_hover_text("Redo last undone edit (Ctrl+Y / Ctrl+Shift+Z)")
                                .clicked()
                            {
                                do_redo = true;
                            }
                            if ui
                                .add_enabled(can_undo, egui::Button::new("Undo"))
                                .on_hover_text("Undo last edit (Ctrl+Z)")
                                .clicked()
                            {
                                do_undo = true;
                            }
                        });
                    });
                } else {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = tokens::XS;
                        ui.horizontal(|ui| {
                            let crumb_w = (avail_w - left_fixed_w - tokens::XS).max(40.0);
                            render_left(
                                ui,
                                crumb_w,
                                &mut toggle_lib,
                                &mut toggle_logs,
                                &mut nav_up,
                                &mut switch_model,
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = tokens::XS;
                            if ui
                                .add_enabled(can_undo, egui::Button::new("Undo"))
                                .on_hover_text("Undo last edit (Ctrl+Z)")
                                .clicked()
                            {
                                do_undo = true;
                            }
                            if ui
                                .add_enabled(can_redo, egui::Button::new("Redo"))
                                .on_hover_text("Redo last undone edit (Ctrl+Y / Ctrl+Shift+Z)")
                                .clicked()
                            {
                                do_redo = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Open\u{2026}"))
                                .on_hover_text("Open model (.slx, .mrsim, .mdl)")
                                .clicked()
                            {
                                do_open = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Save"))
                                .on_hover_text("Save model (Ctrl+S)")
                                .clicked()
                            {
                                do_save = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Save As"))
                                .on_hover_text("Save model under a new file name (Ctrl+Shift+S)")
                                .clicked()
                            {
                                do_save_as = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Close"))
                                .on_hover_text("Close model (close_system)")
                                .clicked()
                            {
                                do_close = true;
                            }
                            ui.separator();
                            ui.label(RichText::new(&zoom_label).color(p.text_muted));
                            if ui.button("Fit").on_hover_text("Fit to view").clicked() {
                                do_fit = true;
                            }
                        });
                    });
                }

                if toggle_lib {
                    self.library.open = !self.library.open;
                }
                if toggle_logs {
                    self.logs.open = !self.logs.open;
                }
                if let Some(k) = nav_up {
                    self.up_to(k);
                }
                if let Some(next_model) = switch_model {
                    self.show_model(&next_model);
                }
                if do_fit {
                    self.fit_pending = true;
                }
                if do_close {
                    self.request_close_model();
                }
                if do_save_as {
                    self.request_save_as(None);
                }
                if do_save {
                    self.request_save();
                }
                if do_open {
                    self.pending_open_model = true;
                }
                if do_redo {
                    self.request_redo();
                }
                if do_undo {
                    self.request_undo();
                }
            });

        let mut want_new_model = false;
        let mut want_example: Option<usize> = None;
        let mut want_switch_model: Option<String> = None;
        let inside_sub = !self.path.is_empty();
        let models_for_menu: Vec<(String, bool)> = self
            .models
            .iter()
            .map(|m| (m.clone(), self.model_is_dirty(m)))
            .collect();
        let active_model_name = self.model.clone().unwrap_or_default();
        let run_action = self
            .run
            .toolbar_ui_with_extra(ui, self.diagram.as_ref(), busy, |ui| {
                ui.separator();
                if ui
                    .add_enabled(!busy, egui::Button::new("New model"))
                    .on_hover_text("Create a new empty block diagram")
                    .clicked()
                {
                    want_new_model = true;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    ui.menu_button("Examples", |ui| {
                        ui.set_min_width(240.0);
                        for (idx, ex) in DEMO_EXAMPLES.iter().enumerate() {
                            if ui.button(ex.title).on_hover_text(ex.description).clicked() {
                                want_example = Some(idx);
                                ui.close();
                            }
                        }
                    });
                });
                if inside_sub && models_for_menu.len() > 1 {
                    ui.menu_button("Models", |ui| {
                        for (m, dirty) in &models_for_menu {
                            let label = if *dirty { format!("{m} *") } else { m.clone() };
                            let selected = *m == active_model_name;
                            if ui.selectable_label(selected, label).clicked() {
                                if !selected {
                                    want_switch_model = Some(m.clone());
                                }
                                ui.close();
                            }
                        }
                    });
                }
            });
        if want_new_model {
            self.pending_new_model = true;
        }
        if let Some(idx) = want_example {
            self.pending_example = Some(idx);
        }
        if let Some(next_model) = want_switch_model {
            self.show_model(&next_model);
        }
        self.path_prompt_strip(ui, p);
        // N5: the paused/queued hint and the error and warning strips float
        // over the canvas (see `overlay_strips`) so the canvas never shifts
        // or refits when they appear.
        let queued_n = self.queued_edit_count();
        let paused_hint = (self.run.is_running()
            && (queued_n > 0 || self.run.status_text() == "paused"))
            .then(|| {
                if queued_n > 0 {
                    (
                        format!(
                            "{queued_n} edit{} queued \u{2014} edits apply after the run (Undo cancels the last queued edit)",
                            if queued_n == 1 { "" } else { "s" }
                        ),
                        p.accent_text,
                    )
                } else {
                    (
                        "Paused \u{2014} diagram edits apply after the run".to_string(),
                        p.text_muted,
                    )
                }
            });
        if let Some(active) = self.active_run.clone()
            && self.model.as_deref() != Some(active.model.as_str())
            && (active.in_flight
                || active
                    .live
                    .as_ref()
                    .is_some_and(|l| l.status() != matrust::blocksim::live::Status::Stopped))
        {
            use matrust::blocksim::live::Status;
            use std::sync::atomic::Ordering;
            let status = active
                .live
                .as_ref()
                .map(|l| {
                    if l.status() != Status::Stopped && l.stop.load(Ordering::Acquire) {
                        "terminating"
                    } else {
                        l.status().name()
                    }
                })
                .unwrap_or("initializing");
            let paused = status == "paused";
            let terminating = status == "terminating";
            egui::Panel::top("bd_active_other_run")
                .frame(
                    egui::Frame::new()
                        .fill(p.surface)
                        .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8)),
                )
                .show_separator_line(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Simulation of '{}' is {status}", active.model))
                                .color(p.text),
                        );
                        if ui.button(format!("Switch to {}", active.model)).clicked() {
                            self.show_model(&active.model);
                        }
                        if let Some(live) = &active.live {
                            let label = if paused { "Continue" } else { "Pause" };
                            if ui
                                .add_enabled(!terminating, egui::Button::new(label))
                                .clicked()
                            {
                                match live.status() {
                                    Status::Paused => live.pause.store(false, Ordering::Release),
                                    Status::Running | Status::Initializing => {
                                        live.pause.store(true, Ordering::Release);
                                    }
                                    Status::Stopped => {}
                                }
                            }
                            if ui
                                .add_enabled(!terminating, egui::Button::new("Stop"))
                                .clicked()
                            {
                                live.stop.store(true, Ordering::Release);
                                live.pause.store(false, Ordering::Release);
                            }
                        }
                    });
                });
        }
        match run_action {
            RunAction::None => {}
            RunAction::RunStarted => {
                self.error = None;
                self.run_warnings.clear();
                self.scopes.clear_data();
            }
            RunAction::CommitStopTime(plan) => self.queue_edit(plan),
            RunAction::CommitStopTimeThenRun(plan) => {
                self.error = None;
                self.run_warnings.clear();
                self.scopes.clear_data();
                self.queue_edit(plan);
            }
        }

        if let Some(LogsAction::HighlightSignal { block_path, .. }) =
            self.logs.ui(ui, self.diagram.as_ref())
        {
            self.navigate_to_block_parent(&block_path);
        }

        let lib_action = self.library.ui(ui, !self.renaming());

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.canvas_ui(ui, p, lib_action);
                self.overlay_strips(ui, p, paused_hint);
            });
    }

    /// Draws the paused/queued hint at the top of the canvas and the error and
    /// warning strips at its bottom as floating layers, so showing or hiding
    /// them never moves or rezooms the diagram (N5).
    fn overlay_strips(
        &mut self,
        ui: &mut egui::Ui,
        p: &tokens::Palette,
        paused_hint: Option<(String, egui::Color32)>,
    ) {
        let rect = ui.max_rect();
        // Drawn after the canvas on its layer, so the strips sit on top and
        // their buttons win; last frame's strip areas also swallow pointer
        // input so a click on a strip never reaches the diagram below.
        for (i, r) in std::mem::take(&mut self.strip_rects)
            .into_iter()
            .enumerate()
        {
            ui.interact(
                r,
                ui.id().with(("bd_strip_block", i)),
                egui::Sense::click_and_drag(),
            );
        }
        if let Some((msg, color)) = paused_hint {
            let mut top = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down_justified(egui::Align::Min)),
            );
            let r = egui::Frame::new()
                .fill(p.surface)
                .stroke(egui::Stroke::new(1., p.hairline))
                .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8))
                .show(&mut top, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(msg).color(color));
                    });
                })
                .response
                .rect;
            self.strip_rects.push(r);
        }
        if self.error.is_none() && self.run_warnings.is_empty() && self.active_warnings().is_empty()
        {
            return;
        }
        // Measure the strips in an invisible pass, then draw them top-down
        // in a band that ends at the canvas bottom: the error on top, then
        // the run warnings, then the import warnings.
        fn stack(view: &mut BdView, ui: &mut egui::Ui, p: &tokens::Palette) {
            ui.spacing_mut().item_spacing.y = 0.0;
            view.error_strip(ui, p);
            view.run_warning_strip(ui, p);
            view.warning_strip(ui, p);
        }
        let layout = egui::Layout::top_down_justified(egui::Align::Min);
        let mut probe = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("bd_strips_probe")
                .max_rect(rect)
                .layout(layout)
                .sizing_pass()
                .invisible(),
        );
        stack(self, &mut probe, p);
        let h = probe.min_rect().height().min(rect.height());
        let band = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - h), rect.max);
        let mut bottom = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("bd_strips")
                .max_rect(band)
                .layout(layout),
        );
        stack(self, &mut bottom, p);
        self.strip_rects.push(bottom.min_rect());
    }

    fn canvas_ui(
        &mut self,
        ui: &mut egui::Ui,
        p: &tokens::Palette,
        lib_action: Option<LibraryAction>,
    ) {
        if let Some(mut editor) = self.chart_editor.take()
            && let Some(d) = self.diagram.as_ref().filter(|d| d.name == editor.model)
            && let Some(i) = d.blocks.iter().position(|b| b.handle == editor.handle)
            && let Some(chart) = d.blocks[i].chart.as_deref()
        {
            use super::bd_sf_view::Reply;
            if chart != &editor.original {
                if editor.draft == editor.original || &editor.draft == chart {
                    editor = super::bd_sf_view::Editor::new(&d.name, d.blocks[i].handle, chart);
                } else {
                    editor.error = "Chart changed outside the editor. Copy your edits before leaving this draft.".into();
                }
            }
            let active = self
                .active_run
                .as_ref()
                .filter(|r| r.model == d.name)
                .and_then(|r| r.live.as_ref())
                .map(|live| live.active_chart_state_ids(&d.block_path(i)))
                .unwrap_or_default();
            let editable = !self.has_active_run() && self.queued_edit_count() == 0;
            match editor.show(ui, p, &active, editable) {
                Reply::Back => {}
                Reply::Stay => self.chart_editor = Some(editor),
                Reply::Apply(plan) => {
                    self.queue_edit(plan);
                    self.chart_editor = Some(editor);
                }
            }
            return;
        }
        let avail = ui.available_rect_before_wrap();
        let view = Rect::from_min_size(
            avail.min,
            egui::vec2(avail.width().max(1.), avail.height().max(1.)),
        );
        // Leave a 2 px strip on the left/bottom edges when the library or logs
        // panel is open so their resize handles are not shadowed by the canvas hitbox.
        let grab_inset_left = if self.library.open { 2.0 } else { 0.0 };
        let grab_inset_bottom = if self.logs.open { 2.0 } else { 0.0 };
        let interact_rect = Rect::from_min_max(
            Pos2::new((view.min.x + grab_inset_left).min(view.max.x), view.min.y),
            Pos2::new(view.max.x, (view.max.y - grab_inset_bottom).max(view.min.y)),
        );
        ui.advance_cursor_after_rect(view);
        let response = ui.interact(
            interact_rect,
            ui.id().with("bd_canvas"),
            egui::Sense::click_and_drag(),
        );
        crate::focus_areas::register(ui, &response, crate::focus_areas::Area::BlockDiagram);
        self.canvas_rect = Some(view);
        if !self.fit_pending
            && !self.user_transformed
            && self.diagram.is_some()
            && self.last_fit_camera == Some(self.camera)
            && self
                .last_fit_view_size
                .is_some_and(|prev| (prev - view.size()).abs().max_elem() > 1.0)
        {
            self.fit_pending = true;
        }
        if self.fit_pending && self.diagram.is_some() {
            self.fit(view);
        }
        let Some(mut d) = self.diagram.take() else {
            ui.painter().rect_filled(view, 0., p.surface_sunken);
            self.painted = Default::default();
            return;
        };
        // Save and Save As read `self.diagram`, so their keys wait until it is back.
        let (mut save, mut save_as) = (false, false);
        let queued_moves = self.preview_queued_moves(&mut d);
        let parent = self.parent();
        let blocks = bd_canvas::system_blocks(&d, &parent);
        let lines = bd_canvas::system_lines(&d, &parent);
        let origin = view.min;

        if let Some(action) = lib_action {
            match action {
                LibraryAction::AddAtCenter(lib_idx) => {
                    let center = self.camera.to_model(origin, view.center());
                    let pos = bd_edit::snapped_position_at(center);
                    self.queue_edit(bd_edit::plan_add_block(&d, &parent, &LIBRARY[lib_idx], pos));
                }
                LibraryAction::DropAt {
                    lib_idx,
                    screen_pos,
                } => {
                    if view.contains(screen_pos) {
                        let model_pt = self.camera.to_model(origin, screen_pos);
                        let pos = bd_edit::snapped_position_at(model_pt);
                        self.queue_edit(bd_edit::plan_add_block(
                            &d,
                            &parent,
                            &LIBRARY[lib_idx],
                            pos,
                        ));
                    }
                }
            }
        }

        if response.hovered() {
            // The wheel's own events: smoothing would spread one notch over frames.
            let (scroll, zoom, pointer) = ui.input(|i| {
                let scroll: f32 = i
                    .raw
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, .. } => Some(
                            delta.y
                                * match unit {
                                    egui::MouseWheelUnit::Point => 1.,
                                    egui::MouseWheelUnit::Line => 40.,
                                    egui::MouseWheelUnit::Page => 400.,
                                },
                        ),
                        _ => None,
                    })
                    .sum();
                (scroll, i.zoom_delta(), i.pointer.hover_pos())
            });
            let factor = zoom * (scroll * 0.0015).exp();
            if let Some(pointer) = pointer
                && (factor - 1.).abs() > 1e-4
            {
                self.camera.zoom_at(origin, pointer, factor);
                self.user_transformed = true;
            }
        }

        // Middle-mouse drag pans anywhere on the canvas.
        if response.dragged_by(egui::PointerButton::Middle) {
            let delta = response.drag_delta();
            if delta != egui::Vec2::ZERO {
                self.camera.offset += delta;
                self.user_transformed = true;
            }
        }

        let hit_block = |pos: Option<Pos2>, cam: &Camera| {
            pos.and_then(|q| bd_canvas::block_at(&d, &blocks, cam.to_model(origin, q)))
        };

        // Decide the primary-button gesture once at press time.
        if ui.input(|i| i.pointer.primary_pressed()) {
            let pos = ui.input(|i| {
                i.pointer
                    .press_origin()
                    .or_else(|| i.pointer.interact_pos())
                    .or_else(|| i.pointer.latest_pos())
            });
            let shift = ui.input(|i| {
                i.modifiers.shift
                    || i.raw.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::PointerButton {
                                button: egui::PointerButton::Primary,
                                pressed: true,
                                modifiers,
                                ..
                            } if modifiers.shift
                        )
                    })
            });
            if let Some(q) = pos
                && interact_rect.contains(q)
                && ui.ctx().layer_id_at(q).is_none_or(|l| l == ui.layer_id())
            {
                // Pressing outside an open rename box does not start a new
                // canvas drag until the rename box commits on blur.
                let over_rename = self.rename.as_ref().and_then(|ren| {
                    let i = d
                        .blocks
                        .iter()
                        .position(|b| b.handle.to_bits() == ren.block_handle)?;
                    let shown = bd_canvas::shown_rect(&d, &blocks, i);
                    let to = |pt: Pos2| self.camera.to_screen(origin, [pt.x as f64, pt.y as f64]);
                    let rect = Rect::from_min_max(to(shown.min), to(shown.max));
                    Some(rename_edit_rect(rect, view))
                });
                if over_rename.is_some_and(|r| r.contains(q)) {
                    self.gesture = Gesture::Label;
                } else if let Some(src) =
                    bd_canvas::port_at(origin, &self.camera, &d, &blocks, q, PortFilter::Sources)
                    && let Some(port_model) = bd_canvas::port_model_pos(&d, &blocks, src)
                {
                    self.gesture = Gesture::Connect {
                        src,
                        press_screen: q,
                        origin_model: port_model,
                        current_model: port_model,
                        from_line: false,
                        dragged: false,
                    };
                } else if let Some(i) = hit_block(Some(q), &self.camera) {
                    let h = d.blocks[i].handle.to_bits();
                    if shift {
                        if let Some(pos) = self.selected_blocks.iter().position(|&x| x == h) {
                            self.selected_blocks.remove(pos);
                        } else {
                            self.selected_blocks.push(h);
                        }
                    } else if !self.selected_blocks.contains(&h) {
                        self.selected_blocks = vec![h];
                        self.selected_lines.clear();
                    }
                    let press_model = self.camera.to_model(origin, q);
                    let moved: Vec<(u64, [f64; 4])> = self
                        .selected_block_indices(&d, &parent)
                        .into_iter()
                        .map(|idx| {
                            let r = bd_canvas::shown_rect(&d, &blocks, idx);
                            (
                                d.blocks[idx].handle.to_bits(),
                                [
                                    r.left() as f64,
                                    r.top() as f64,
                                    r.right() as f64,
                                    r.bottom() as f64,
                                ],
                            )
                        })
                        .collect();
                    self.gesture = Gesture::Move {
                        press_screen: q,
                        press_model,
                        delta: [0., 0.],
                        dragged: false,
                        blocks: moved,
                    };
                } else if let Some(hit) =
                    bd_canvas::line_at(origin, &self.camera, &d, &blocks, &lines, q)
                {
                    self.select_line_hit(&d, hit, shift);
                    self.gesture = Gesture::Connect {
                        src: hit.src,
                        press_screen: q,
                        origin_model: hit.model_point,
                        current_model: hit.model_point,
                        from_line: true,
                        dragged: false,
                    };
                } else if let Some(i) =
                    bd_canvas::label_at(ui, origin, &self.camera, &d, &blocks, q)
                {
                    let h = d.blocks[i].handle.to_bits();
                    if !shift {
                        self.selected_blocks = vec![h];
                        self.selected_lines.clear();
                    }
                    self.gesture = Gesture::Label;
                } else if shift {
                    self.gesture = Gesture::RubberBand {
                        start: q,
                        current: q,
                        additive: !self.selected_blocks.is_empty(),
                    };
                } else {
                    self.selected_blocks.clear();
                    self.selected_lines.clear();
                    self.logs.clear_highlight();
                    self.gesture = Gesture::Pan;
                }
            }
        }

        // Advance active pointer gesture.
        let pointer_pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let primary_released = ui.input(|i| i.pointer.primary_released());

        if response.dragged_by(egui::PointerButton::Primary) && self.gesture == Gesture::Pan {
            let delta = response.drag_delta();
            if delta != egui::Vec2::ZERO {
                self.camera.offset += delta;
                self.user_transformed = true;
            }
        }
        if (primary_down || primary_released)
            && let Some(cur) = pointer_pos
        {
            match &mut self.gesture {
                Gesture::Move {
                    press_screen,
                    press_model,
                    delta,
                    dragged,
                    ..
                } => {
                    let cur_model = self.camera.to_model(origin, cur);
                    *delta = [cur_model[0] - press_model[0], cur_model[1] - press_model[1]];
                    if (cur - *press_screen).length() >= 3.0 {
                        *dragged = true;
                    }
                }
                Gesture::Connect {
                    press_screen,
                    current_model,
                    dragged,
                    ..
                } => {
                    let m = self.camera.to_model(origin, cur);
                    *current_model = Pos2::new(m[0] as f32, m[1] as f32);
                    if (cur - *press_screen).length() >= 4.0 {
                        *dragged = true;
                    }
                }
                Gesture::RubberBand { current, .. } => {
                    *current = cur;
                }
                Gesture::None | Gesture::Pan | Gesture::Label => {}
            }
        }

        // Escape cancels an active drag/connect/rubber-band gesture before
        // release without mutating the model or clearing the selection.
        if self.gesture != Gesture::None
            && !self.renaming()
            && !self.params.is_open()
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.gesture = Gesture::None;
        }

        // Complete gesture on release.
        if primary_released || !primary_down {
            let ended = std::mem::take(&mut self.gesture);
            if primary_released {
                match ended {
                    Gesture::Move {
                        delta,
                        dragged: true,
                        blocks: moved,
                        ..
                    } => {
                        let moves: Vec<(usize, [f64; 4])> = moved
                            .into_iter()
                            .filter_map(|(h, start_rect)| {
                                let idx = d.blocks.iter().position(|b| b.handle.to_bits() == h)?;
                                let pos = bd_edit::snapped_moved_position(start_rect, delta);
                                Some((idx, pos))
                            })
                            .collect();
                        let moves = bd_canvas::moves_with_places(&d, &blocks, moves);
                        if let Some(plan) = bd_edit::plan_move(&d, &moves) {
                            self.queue_move(&d, plan, &moves);
                        }
                    }
                    Gesture::Connect {
                        src,
                        from_line,
                        dragged,
                        ..
                    } => {
                        if dragged || !from_line {
                            let drop_pos = pointer_pos;
                            if let Some(q) = drop_pos
                                && let Some(dst) = bd_canvas::port_at(
                                    origin,
                                    &self.camera,
                                    &d,
                                    &blocks,
                                    q,
                                    PortFilter::Inputs,
                                )
                                && let Some(plan) = bd_edit::plan_connect(&d, src, dst)
                            {
                                self.queue_edit(plan);
                            }
                        }
                    }
                    Gesture::RubberBand {
                        start,
                        current,
                        additive,
                    } => {
                        let band = Rect::from_two_pos(start, current);
                        if band.width() >= 3.0 || band.height() >= 3.0 {
                            let hit = bd_canvas::blocks_in_screen_rect(
                                origin,
                                &self.camera,
                                &d,
                                &blocks,
                                band,
                            );
                            if !additive {
                                self.selected_blocks.clear();
                                self.selected_lines.clear();
                            }
                            for i in hit {
                                let h = d.blocks[i].handle.to_bits();
                                if !self.selected_blocks.contains(&h) {
                                    self.selected_blocks.push(h);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // Double-click: name label starts inline rename; masked subsystem opens
        // its mask dialog (Look under mask is in the context menu); ModelReference
        // with a modifier opens the referenced model; unmasked subsystem opens its
        // contents; sinks/interactive blocks open their widgets; other blocks open
        // Block Parameters.
        let mut enter = None;
        let mut open_params = None;
        let mut open_sink = None;
        let mut open_slider = None;
        let mut toggle_switch = None;
        let mut open_ref_model: Option<String> = None;
        if response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            if let Some(i) = bd_canvas::label_at(ui, origin, &self.camera, &d, &blocks, pos) {
                self.start_rename(&d, i);
            } else if let Some(i) = hit_block(Some(pos), &self.camera) {
                let has_mod = ui.input(|inp| {
                    let m = inp.modifiers;
                    let ev_mod = inp.raw.events.iter().any(|ev| {
                        matches!(
                            ev,
                            egui::Event::PointerButton { modifiers, .. }
                                if modifiers.ctrl
                                    || modifiers.command
                                    || modifiers.shift
                                    || modifiers.alt
                        )
                    });
                    m.ctrl || m.command || m.shift || m.alt || ev_mod
                });
                if let Some(chart) = d.blocks[i].chart.as_deref() {
                    self.chart_editor = Some(super::bd_sf_view::Editor::new(
                        &d.name,
                        d.blocks[i].handle,
                        chart,
                    ));
                } else if bd_canvas::is_user_masked(&d.blocks[i]) {
                    open_params = Some(i);
                } else if has_mod
                    && let Some(ref_m) = bd_canvas::referenced_model_name(&d.blocks[i])
                {
                    open_ref_model = Some(ref_m);
                } else if bd_canvas::opens(&d, i) {
                    enter = Some(i);
                } else if bd_scope::sink_kind(&d.blocks[i]).is_some() {
                    open_sink = Some(i);
                } else if bd_interactive::is_slider_gain(&d.blocks[i]) {
                    open_slider = Some(i);
                } else if bd_interactive::is_manual_switch(&d.blocks[i]) {
                    toggle_switch = Some(i);
                } else {
                    open_params = Some(i);
                }
            }
        }

        // Right-click context menu on a block or signal line.
        if response.secondary_clicked() {
            let pos = response
                .interact_pointer_pos()
                .or_else(|| ui.input(|i| i.pointer.latest_pos()));
            if let Some(i) = hit_block(pos, &self.camera) {
                let h = d.blocks[i].handle.to_bits();
                if !self.selected_blocks.contains(&h) {
                    self.selected_blocks = vec![h];
                    self.selected_lines.clear();
                }
                self.context_block = Some(h);
                self.context_line_src = None;
            } else if let Some(hit) =
                pos.and_then(|q| bd_canvas::line_at(origin, &self.camera, &d, &blocks, &lines, q))
            {
                let src_h = d.port_handle(hit.src).to_bits();
                let already_selected = self.selected_lines.iter().any(|&(sh, _)| sh == src_h);
                if !already_selected {
                    self.select_line_hit(&d, hit, false);
                }
                self.context_block = None;
                self.context_line_src = Some(src_h);
            } else {
                self.context_block = None;
                self.context_line_src = None;
            }
        }
        let ctx_block_idx = self.context_block.and_then(|h| {
            d.blocks
                .iter()
                .position(|b| b.parent == parent && b.handle.to_bits() == h)
        });
        let ctx_line_src = self.context_line_src.and_then(|h| {
            let src = d.port_by_handle(f64::from_bits(h))?;
            (d.blocks.get(src.block)?.parent == parent).then_some(src)
        });
        if let Some(ctx_idx) = ctx_block_idx {
            let (mut ctx_act, has_clip) = (0u8, self.has_clipboard());
            let ref_name = bd_canvas::referenced_model_name(&d.blocks[ctx_idx]);
            let masked_sub =
                bd_canvas::is_user_masked(&d.blocks[ctx_idx]) && bd_canvas::opens(&d, ctx_idx);
            response.context_menu(|ui| {
                if let Some(ref name) = ref_name
                    && ui.button(format!("Open model '{name}'")).clicked()
                {
                    open_ref_model = Some(name.clone());
                    self.context_block = None;
                    ui.close();
                }
                if let Some(kind) = bd_scope::sink_kind(&d.blocks[ctx_idx])
                    && ui.button(format!("Open {}", kind.label())).clicked()
                {
                    open_sink = Some(ctx_idx);
                    self.context_block = None;
                    ui.close();
                }
                if bd_interactive::is_slider_gain(&d.blocks[ctx_idx])
                    && ui.button("Open Slider Gain").clicked()
                {
                    open_slider = Some(ctx_idx);
                    self.context_block = None;
                    ui.close();
                }
                if bd_interactive::is_manual_switch(&d.blocks[ctx_idx])
                    && ui.button("Toggle Switch").clicked()
                {
                    toggle_switch = Some(ctx_idx);
                    self.context_block = None;
                    ui.close();
                }
                if ui.button("Block Parameters").clicked() {
                    open_params = Some(ctx_idx);
                    self.context_block = None;
                    ui.close();
                }
                if masked_sub && ui.button("Look under mask").clicked() {
                    enter = Some(ctx_idx);
                    self.context_block = None;
                    ui.close();
                }
                ui.separator();
                for (code, label, enabled) in [
                    (1, "Copy", true),
                    (2, "Cut", true),
                    (3, "Paste", has_clip),
                    (4, "Delete Block", true),
                ] {
                    if code == 4 {
                        ui.separator();
                    }
                    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                        ctx_act = code;
                        self.context_block = None;
                        ui.close();
                    }
                }
            });
            let mut targets = self.selected_block_indices(&d, &parent);
            if !targets.contains(&ctx_idx) {
                targets = vec![ctx_idx];
            }
            match ctx_act {
                1 => {
                    if self.copy_blocks(&d, &targets) {
                        ui.ctx().copy_text(BD_CLIPBOARD_MARKER.to_string());
                    }
                }
                2 => {
                    if self.cut_blocks(&d, &targets) {
                        ui.ctx().copy_text(BD_CLIPBOARD_MARKER.to_string());
                    }
                }
                3 => {
                    self.paste_into(&d, &parent, view);
                }
                4 => {
                    if let Some(plan) = bd_edit::plan_delete(&d, &targets, &[]) {
                        self.selected_blocks.clear();
                        self.selected_lines.clear();
                        self.queue_edit(plan);
                    }
                }
                _ => {}
            }
        } else if let Some(src) = ctx_line_src {
            let currently_logged = d.signal(src).logged;
            let mut toggle_log = None;
            let mut disconnect_line = false;
            let menu_shown = response
                .context_menu(|ui| {
                    let mut checked = currently_logged;
                    if crate::tokens::menu_checkbox(ui, &mut checked, "Log Signal").changed() {
                        toggle_log = Some(checked);
                        self.context_line_src = None;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Disconnect").clicked() {
                        disconnect_line = true;
                        self.context_line_src = None;
                        ui.close();
                    }
                })
                .is_some();
            if !menu_shown && !response.secondary_clicked() {
                self.context_line_src = None;
            }
            if let Some(on) = toggle_log
                && let Some(plan) = bd_logs::plan_set_data_logging(&d, src, on)
            {
                self.queue_edit(plan);
            } else if disconnect_line {
                let sel_lines = self.selected_branch_refs(&d, &parent);
                let targets: Vec<(PortRef, PortRef)> = if !sel_lines.is_empty() {
                    sel_lines
                } else {
                    d.lines
                        .iter()
                        .filter(|l| l.src == src)
                        .flat_map(|l| l.dsts.iter().map(move |&dst| (l.src, dst)))
                        .collect()
                };
                if let Some(plan) = bd_edit::plan_delete(&d, &[], &targets) {
                    self.selected_lines.clear();
                    self.queue_edit(plan);
                }
            }
        } else {
            let mut paste_ctx = false;
            let has_clip = self.has_clipboard();
            response.context_menu(|ui| {
                if ui
                    .add_enabled(has_clip, egui::Button::new("Paste"))
                    .clicked()
                {
                    paste_ctx = true;
                    ui.close();
                }
            });
            if paste_ctx {
                self.paste_into(&d, &parent, view);
            }
        }

        // Keyboard shortcuts when not editing a text field.
        if !self.renaming() && !ui.ctx().egui_wants_keyboard_input() {
            if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
            }) {
                let sel_blocks = self.selected_block_indices(&d, &parent);
                let sel_lines = self.selected_branch_refs(&d, &parent);
                if let Some(plan) = bd_edit::plan_delete(&d, &sel_blocks, &sel_lines) {
                    self.selected_blocks.clear();
                    self.selected_lines.clear();
                    self.queue_edit(plan);
                }
            } else if ui
                .input_mut(|i| consume_clip(i, egui::Key::C, |e| matches!(e, egui::Event::Copy)))
            {
                let sel = self.selected_block_indices(&d, &parent);
                if self.copy_blocks(&d, &sel) {
                    ui.ctx().copy_text(BD_CLIPBOARD_MARKER.to_string());
                }
            } else if ui
                .input_mut(|i| consume_clip(i, egui::Key::X, |e| matches!(e, egui::Event::Cut)))
            {
                let sel = self.selected_block_indices(&d, &parent);
                if self.cut_blocks(&d, &sel) {
                    ui.ctx().copy_text(BD_CLIPBOARD_MARKER.to_string());
                }
            } else if ui.input_mut(|i| {
                consume_clip(i, egui::Key::V, |e| matches!(e, egui::Event::Paste(_)))
            }) {
                self.paste_into(&d, &parent, view);
            } else if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::A)
            }) {
                self.selected_blocks = blocks
                    .iter()
                    .map(|&i| d.blocks[i].handle.to_bits())
                    .collect();
                self.selected_lines.clear();
            } else if ui.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Z,
                ) || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::Y)
            }) {
                self.request_redo();
            } else if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::Z)
            }) {
                self.request_undo();
            } else if ui.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::S,
                )
            }) {
                save_as = true;
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
                save = true;
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
                let sel = self.selected_block_indices(&d, &parent);
                if sel.len() == 1 {
                    self.start_rename(&d, sel[0]);
                }
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                let sel = self.selected_block_indices(&d, &parent);
                if sel.len() == 1 {
                    open_params = Some(sel[0]);
                }
            } else if !self.params.is_open()
                && !self.selected_blocks.is_empty()
                && let Some(delta) = ui.input_mut(|i| {
                    for (mods, step) in [
                        (egui::Modifiers::SHIFT, bd_edit::GRID * 4.0),
                        (egui::Modifiers::NONE, bd_edit::GRID),
                    ] {
                        for (key, dxy) in [
                            (egui::Key::ArrowLeft, [-step, 0.0]),
                            (egui::Key::ArrowRight, [step, 0.0]),
                            (egui::Key::ArrowUp, [0.0, -step]),
                            (egui::Key::ArrowDown, [0.0, step]),
                        ] {
                            if i.consume_key(mods, key) {
                                return Some(dxy);
                            }
                        }
                    }
                    None
                })
            {
                let moves: Vec<(usize, [f64; 4])> = self
                    .selected_block_indices(&d, &parent)
                    .into_iter()
                    .map(|idx| {
                        let r = bd_canvas::shown_rect(&d, &blocks, idx);
                        let start = [
                            r.left() as f64,
                            r.top() as f64,
                            r.right() as f64,
                            r.bottom() as f64,
                        ];
                        (idx, bd_edit::snapped_moved_position(start, delta))
                    })
                    .collect();
                let moves = bd_canvas::moves_with_places(&d, &blocks, moves);
                if let Some(plan) = bd_edit::plan_move(&d, &moves) {
                    self.queue_move(&d, plan, &moves);
                }
            } else if !self.params.is_open()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.gesture = Gesture::None;
                self.selected_blocks.clear();
                self.selected_lines.clear();
                self.logs.clear_highlight();
            }
        }

        // Build overlays for painting.
        let sel_blocks = self.selected_block_indices(&d, &parent);
        let sel_branches = self.selected_branch_refs(&d, &parent);
        let drag_positions: Vec<(usize, [f64; 4])> = match &self.gesture {
            Gesture::Move {
                delta,
                dragged: true,
                blocks: moved,
                ..
            } => moved
                .iter()
                .filter_map(|&(h, start_rect)| {
                    let idx = d.blocks.iter().position(|b| b.handle.to_bits() == h)?;
                    Some((idx, bd_edit::snapped_moved_position(start_rect, *delta)))
                })
                .collect(),
            _ => Vec::new(),
        };
        let rubber_band = match &self.gesture {
            Gesture::RubberBand { start, current, .. } => {
                Some(Rect::from_two_pos(*start, *current))
            }
            _ => None,
        };
        let wire_preview = match &self.gesture {
            Gesture::Connect {
                origin_model,
                current_model,
                from_line,
                dragged,
                ..
            } if *dragged || !*from_line => {
                let snapped = pointer_pos
                    .and_then(|q| {
                        bd_canvas::port_at(origin, &self.camera, &d, &blocks, q, PortFilter::Inputs)
                    })
                    .and_then(|p| bd_canvas::port_model_pos(&d, &blocks, p));
                Some((*origin_model, *current_model, snapped))
            }
            _ => None,
        };
        let renaming_idx = self.rename.as_ref().and_then(|ren| {
            d.blocks
                .iter()
                .position(|b| b.handle.to_bits() == ren.block_handle)
        });

        let hovered_port = if response.hovered()
            && !self.renaming()
            && let Some(hover_pos) = ui.input(|i| i.pointer.hover_pos())
            && interact_rect.contains(hover_pos)
            && !self.floating_window_contains(hover_pos)
            && ui
                .ctx()
                .layer_id_at(hover_pos)
                .is_none_or(|l| l == ui.layer_id())
        {
            match &self.gesture {
                Gesture::Connect { .. } => bd_canvas::port_at(
                    origin,
                    &self.camera,
                    &d,
                    &blocks,
                    hover_pos,
                    PortFilter::Inputs,
                ),
                Gesture::None => bd_canvas::port_at(
                    origin,
                    &self.camera,
                    &d,
                    &blocks,
                    hover_pos,
                    PortFilter::Sources,
                )
                .or_else(|| {
                    bd_canvas::port_at(
                        origin,
                        &self.camera,
                        &d,
                        &blocks,
                        hover_pos,
                        PortFilter::Inputs,
                    )
                }),
                _ => None,
            }
        } else {
            None
        };
        if hovered_port.is_some() || matches!(self.gesture, Gesture::Connect { .. }) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let error_blocks: Vec<usize> = self
            .error
            .as_deref()
            .map(|err| error_block_indices(&d, &parent, err))
            .unwrap_or_default();
        let warning_blocks: Vec<usize> = if self.run_warnings.is_empty() {
            Vec::new()
        } else {
            let joined = self.run_warnings.join("\n");
            error_block_indices(&d, &parent, &joined)
        };
        let inactive_blocks = bd_canvas::inactive_variant_blocks(&d, &parent, &self.base_vars);
        let active_ctx_line_src = self.context_line_src.and_then(|h| {
            let src = d.port_by_handle(f64::from_bits(h))?;
            (d.blocks.get(src.block)?.parent == parent).then_some(src)
        });

        let overlay = PaintOverlay {
            selected_blocks: &sel_blocks,
            selected_branches: &sel_branches,
            highlighted_line_src: self
                .logs
                .highlighted_port(&d, &parent)
                .or(active_ctx_line_src),
            drag_positions: &drag_positions,
            rubber_band,
            wire_preview,
            renaming: renaming_idx,
            live_switches: self.interactive.live_switches(),
            error_blocks: &error_blocks,
            warning_blocks: &warning_blocks,
            inactive_blocks: &inactive_blocks,
            base_vars: Some(&self.base_vars),
            hovered_port,
        };
        self.painted =
            bd_canvas::paint_with_overlay(ui, view, &self.camera, &d, &blocks, &lines, &overlay);
        self.last_hover_tooltip = None;

        if blocks.is_empty() {
            ui.painter().text(
                view.center(),
                egui::Align2::CENTER_CENTER,
                "This system has no blocks. Drag a block from the Library or add one with add_block.",
                egui::FontId::proportional(tokens::BODY),
                p.text_muted,
            );
        }

        // Inline rename editor rendered over the block's name label.
        if let Some(idx) = renaming_idx {
            let shown = bd_canvas::shown_rect(&d, &blocks, idx);
            let to = |pt: Pos2| self.camera.to_screen(origin, [pt.x as f64, pt.y as f64]);
            let block_screen = Rect::from_min_max(to(shown.min), to(shown.max));
            let edit_rect = rename_edit_rect(block_screen, view);
            let mut commit = false;
            let mut cancel = false;
            if let Some(ren) = &mut self.rename {
                let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let edit_id = egui::Id::new("bd_inline_rename");
                let edit_resp = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(edit_rect), |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut ren.text)
                                .id(edit_id)
                                .desired_width(edit_rect.width()),
                        )
                    })
                    .inner;
                if ren.focus_requested {
                    edit_resp.request_focus();
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                        let len = ren.text.chars().count();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(len),
                            )));
                        state.store(ui.ctx(), edit_id);
                    }
                    ren.focus_requested = false;
                }
                if edit_resp.has_focus() {
                    ren.armed = true;
                }
                if esc_pressed {
                    cancel = true;
                } else if enter_pressed || (ren.armed && edit_resp.lost_focus()) {
                    commit = true;
                }
            }
            if cancel {
                self.rename = None;
            } else if commit
                && let Some(ren) = self.rename.take()
                && let Some(plan) = bd_edit::plan_rename(&d, idx, &ren.text)
            {
                self.queue_edit(plan);
            }
        }

        Self::restore_positions(&mut d, queued_moves);
        self.diagram = Some(d);
        if save_as {
            self.request_save_as(None);
        } else if save {
            self.request_save();
        }
        if let Some(i) = enter {
            self.enter(i);
        }
        if let Some(i) = open_sink
            && let Some(d) = &self.diagram
        {
            self.scopes.open(d, i);
        }
        if let Some(i) = open_slider
            && let Some(d) = &self.diagram
        {
            self.interactive.open_slider(d, i);
        }
        if let Some(i) = toggle_switch
            && let Some(d) = &self.diagram
        {
            let live_for_tune = self.run.is_running().then(|| self.run.live()).flatten();
            if let Some(plan) = self.interactive.toggle_manual_switch(d, i, live_for_tune) {
                self.queue_edit(plan);
            }
        }
        if let Some(ref_m) = open_ref_model {
            self.request_open_referenced_model(&ref_m);
        }
        if let Some(i) = open_params
            && let Some(d) = &self.diagram
        {
            let dirs = self.search_dirs();
            self.params.open_with_dirs(d, i, &dirs);
        }
        // Screen rectangles of the shown system's blocks: floating windows
        // open where they cover the fewest (S10).
        let block_rects: Vec<Rect> = self
            .diagram
            .as_ref()
            .map(|d| {
                let origin = view.min;
                bd_canvas::system_blocks(d, &self.parent())
                    .iter()
                    .map(|&i| {
                        let [l, t, r, b] = d.blocks[i].position;
                        Rect::from_two_pos(
                            self.camera.to_screen(origin, [l, t]),
                            self.camera.to_screen(origin, [r, b]),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(d) = &self.diagram {
            self.scopes.ui_in_rect(
                ui.ctx(),
                view,
                d,
                self.run.visible_live(),
                self.run.is_running(),
                &block_rects,
            );
        }
        if let Some(d) = &self.diagram {
            let live_for_tune = self.run.is_running().then(|| self.run.live()).flatten();
            let plans = self.interactive.ui_in_rect(
                ui.ctx(),
                view,
                d,
                live_for_tune,
                self.run.is_running(),
                self.asking || self.in_flight.is_some(),
            );
            for plan in plans {
                self.queue_edit(plan);
            }
        }
        self.params.anchor = self.diagram.as_ref().and_then(|d| {
            let i = d.block_by_handle(f64::from_bits(self.params.block_handle()?))?;
            let [l, t, r, b] = d.blocks[i].position;
            Some(Rect::from_two_pos(
                self.camera.to_screen(view.min, [l, t]),
                self.camera.to_screen(view.min, [r, b]),
            ))
        });
        if let Some(d) = &self.diagram
            && let Some(action) = self.params.ui_with_context(
                ui.ctx(),
                view,
                d,
                self.asking || self.in_flight.is_some(),
                self.run.is_running(),
                Some(&self.base_vars),
            )
        {
            match action {
                ParamsAction::Submit(plan) => self.queue_params_edit(plan),
                ParamsAction::LiveTune { block_path, pairs } => {
                    if let Some(live) = self.run.live() {
                        for (param, value) in pairs {
                            live.tune(block_path.clone(), param, value);
                        }
                    }
                }
                ParamsAction::LiveError(msg) => {
                    self.error = Some(msg);
                }
                ParamsAction::OpenModel(ref_name) => {
                    self.request_open_referenced_model(&ref_name);
                }
            }
        }

        // Port / signal line hover tooltip after a completed run, or block value tooltip on hover.
        // Rendered after floating windows (Scopes, Slider Gain, Block Parameters) so a dialog that
        // opened on this frame or sits over the canvas immediately suppresses canvas hover tooltips.
        if response.hovered()
            && self.gesture == Gesture::None
            && !self.renaming()
            && enter.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
            && let Some(hover_pos) = ui.input(|i| i.pointer.hover_pos())
            && interact_rect.contains(hover_pos)
            && !self.floating_window_contains(hover_pos)
            && ui
                .ctx()
                .layer_id_at(hover_pos)
                .is_none_or(|l| l == ui.layer_id())
            && let Some(d) = &self.diagram
        {
            let mut showed_signal_tip = false;
            if self.logs.has_run() {
                let hovered_src = bd_canvas::port_at(
                    origin,
                    &self.camera,
                    d,
                    &blocks,
                    hover_pos,
                    PortFilter::Sources,
                )
                .or_else(|| {
                    bd_canvas::line_at(origin, &self.camera, d, &blocks, &lines, hover_pos)
                        .map(|hit| hit.src)
                });
                if let Some(src) = hovered_src {
                    let tip = self.logs.hover_tooltip(d, src);
                    self.last_hover_tooltip = Some(tip.clone());
                    bd_logs::show_hover_tooltip(ui.ctx(), hover_pos, &tip);
                    showed_signal_tip = true;
                }
            }
            if !showed_signal_tip
                && hovered_port.is_none()
                && let Some(bi) =
                    bd_canvas::block_at(d, &blocks, self.camera.to_model(origin, hover_pos))
                && let Some(tip) = block_hover_tooltip(d, bi, &self.base_vars)
            {
                self.last_hover_tooltip = Some(tip.clone());
                bd_logs::show_hover_tooltip(ui.ctx(), hover_pos, &tip);
            }
        }
    }

    fn floating_window_contains(&self, pos: Pos2) -> bool {
        self.params.contains_point(pos)
            || self.scopes.contains_point(pos)
            || self.interactive.contains_point(pos)
    }

    /// Visible warning strip shown at the bottom of the tool when opening a
    /// legacy model dropped or adjusted unmappable content.
    fn warning_strip(&mut self, ui: &mut egui::Ui, p: &tokens::Palette) {
        let warnings = self.active_warnings().to_vec();
        if warnings.is_empty() {
            return;
        }
        let mut dismiss = false;
        egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1., p.hairline))
            .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8))
            .show(ui, |ui| {
                ui.set_min_height(tokens::CONTROL);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Import warning ({} item{}):",
                                warnings.len(),
                                if warnings.len() == 1 { "" } else { "s" }
                            ))
                            .color(p.warning)
                            .strong(),
                        );
                        for item in warnings.iter().take(6) {
                            ui.label(RichText::new(item).color(p.text));
                        }
                        if warnings.len() > 6 {
                            ui.label(
                                RichText::new(format!(
                                    "...and {} more warning(s).",
                                    warnings.len() - 6
                                ))
                                .color(p.text_muted),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("\u{d7}").color(p.text_muted))
                                    .frame(false),
                            )
                            .on_hover_text("Dismiss warnings")
                            .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
            });
        if dismiss {
            self.dismiss_warnings();
        }
    }

    /// Inline warning strip shown at the bottom of the tool for run warnings
    /// (such as algebraic-loop warnings emitted during simulation).
    fn run_warning_strip(&mut self, ui: &mut egui::Ui, p: &tokens::Palette) {
        if self.run_warnings.is_empty() {
            return;
        }
        let warnings = self.run_warnings.clone();
        let mut dismiss = false;
        egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1., p.hairline))
            .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8))
            .show(ui, |ui| {
                ui.set_min_height(tokens::CONTROL);
                let close_w = 24.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    ui.spacing_mut().item_spacing.x = tokens::XS;
                    if ui
                        .add(
                            egui::Button::new(RichText::new("\u{d7}").color(p.text_muted))
                                .min_size(egui::vec2(close_w, tokens::INTERACT_HEIGHT))
                                .frame(false),
                        )
                        .on_hover_text("Dismiss warnings")
                        .clicked()
                    {
                        dismiss = true;
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        let w = ui.available_width().max(40.0);
                        ui.set_max_width(w);
                        for item in warnings.iter().take(4) {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("Warning: {}", item.replace('\n', " ")))
                                        .color(p.warning),
                                )
                                .wrap(),
                            );
                        }
                        if warnings.len() > 4 {
                            ui.label(
                                RichText::new(format!(
                                    "...and {} more warning(s).",
                                    warnings.len() - 4
                                ))
                                .color(p.text_muted),
                            );
                        }
                    });
                });
            });
        if dismiss {
            self.run_warnings.clear();
        }
    }

    /// Inline error strip shown at the bottom of the tool when a run or edit fails.
    fn error_strip(&mut self, ui: &mut egui::Ui, p: &tokens::Palette) {
        let Some(err) = self.error.clone() else {
            return;
        };
        let mut dismiss = false;
        egui::Frame::new()
            .fill(p.surface)
            .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8))
            .show(ui, |ui| {
                ui.set_min_height(tokens::CONTROL);
                let close_w = 24.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    ui.spacing_mut().item_spacing.x = tokens::XS;
                    if ui
                        .add(
                            egui::Button::new(RichText::new("\u{d7}").color(p.text_muted))
                                .min_size(egui::vec2(close_w, tokens::INTERACT_HEIGHT))
                                .frame(false),
                        )
                        .on_hover_text("Dismiss error")
                        .clicked()
                    {
                        dismiss = true;
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        let w = ui.available_width().max(40.0);
                        ui.set_max_width(w);
                        ui.add(egui::Label::new(RichText::new(&err).color(p.error)).wrap());
                    });
                });
            });
        if dismiss {
            self.error = None;
        }
    }

    /// Inline path fallback strip shown when the system file picker cannot open (S8).
    fn path_prompt_strip(&mut self, ui: &mut egui::Ui, p: &tokens::Palette) {
        if self.path_prompt.is_none() {
            return;
        }
        let mut submit = false;
        let mut cancel = false;
        egui::Panel::top("bd_path_prompt")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(tokens::S as i8, tokens::XS as i8)),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                let Some(prompt) = &mut self.path_prompt else {
                    return;
                };
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = tokens::XS;
                    ui.add(
                        egui::Label::new(
                            RichText::new(&prompt.message)
                                .size(tokens::CAPTION)
                                .color(p.warning),
                        )
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = tokens::XS;
                        let (field_label, action_label) = match &prompt.mode {
                            PathPromptMode::Open => ("Open path:", "Open"),
                            PathPromptMode::SaveAs { .. } => ("Save path:", "Save"),
                        };
                        ui.label(RichText::new(field_label).color(p.text));
                        let edit_w = (ui.available_width() - 160.0).max(160.0);
                        let edit_id = egui::Id::new("bd_path_prompt_input");
                        let had_focus_before = ui.memory(|m| m.has_focus(edit_id));
                        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let resp = ui.add(tokens::input(
                            egui::TextEdit::singleline(&mut prompt.path)
                                .id(edit_id)
                                .desired_width(edit_w),
                        ));
                        if prompt.focus_requested {
                            resp.request_focus();
                            prompt.focus_requested = false;
                        }
                        let can_go = !prompt.path.trim().is_empty();
                        if (had_focus_before || resp.has_focus()) && enter_pressed {
                            ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            });
                            if can_go {
                                submit = true;
                            }
                        }
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                        {
                            cancel = true;
                        }
                        let primary = if can_go {
                            egui::Button::new(RichText::new(action_label).color(p.on_accent))
                                .fill(p.accent_fill)
                                .stroke(egui::Stroke::NONE)
                        } else {
                            egui::Button::new(RichText::new(action_label).color(p.text_disabled))
                                .fill(p.surface)
                                .stroke(egui::Stroke::new(1., p.border))
                        }
                        .corner_radius(tokens::CONTROL_RADIUS);
                        if ui.add_enabled(can_go, primary).clicked() {
                            submit = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        if cancel {
            self.path_prompt = None;
        } else if submit && let Some(prompt) = self.path_prompt.take() {
            let trimmed = prompt.path.trim();
            if trimmed.is_empty() {
                return;
            }
            let raw_path = PathBuf::from(trimmed);
            let resolved = if raw_path.is_absolute() {
                raw_path
            } else if let Some(dir) = &self.workspace_folder {
                dir.join(raw_path)
            } else {
                raw_path
            };
            match prompt.mode {
                PathPromptMode::Open => {
                    self.pending_open_path = Some(resolved);
                }
                PathPromptMode::SaveAs { model } => {
                    let final_path = if resolved.extension().is_none() {
                        resolved.with_extension("mrsim")
                    } else {
                        resolved
                    };
                    self.queue_save(model, BdSaveKind::SaveAs(final_path));
                }
            }
        }
    }

    /// No model chosen: the loaded models to pick from, or how to make one.
    fn chooser(&mut self, ui: &mut egui::Ui) {
        let p = tokens::palette(ui.ctx());
        self.path_prompt_strip(ui, p);
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0., p.surface_sunken);
        egui::Frame::new()
            .inner_margin(egui::Margin::same(tokens::XL as i8))
            .show(ui, |ui| {
                ui.set_max_width(560.);
                let heading = ui.label(
                    RichText::new("Block Diagram")
                        .size(tokens::HEADING)
                        .color(p.text),
                );
                let focus_resp = ui.interact(
                    heading.rect,
                    ui.id().with("bd_chooser_focus"),
                    egui::Sense::focusable_noninteractive(),
                );
                crate::focus_areas::register(
                    ui,
                    &focus_resp,
                    crate::focus_areas::Area::BlockDiagram,
                );
                ui.add_space(tokens::S);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = tokens::S;
                    let new_btn = egui::Button::new(RichText::new("New model").color(p.on_accent))
                        .fill(p.accent_fill)
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(tokens::CONTROL_RADIUS)
                        .min_size(egui::vec2(0., tokens::CONTROL));
                    if ui
                        .add(new_btn)
                        .on_hover_text("Create a new empty block diagram")
                        .clicked()
                    {
                        self.pending_new_model = true;
                    }
                    if ui
                        .button("Open\u{2026}")
                        .on_hover_text("Open a block diagram file (.slx, .mrsim, .mdl)")
                        .clicked()
                    {
                        self.pending_open_model = true;
                    }
                    ui.menu_button("Examples", |ui| {
                        ui.set_min_width(240.0);
                        for (idx, ex) in DEMO_EXAMPLES.iter().enumerate() {
                            if ui.button(ex.title).on_hover_text(ex.description).clicked() {
                                self.pending_example = Some(idx);
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_space(tokens::M);
                if self.models.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "No block diagrams are loaded. Create a new model, pick one of the \
                                 examples above, or run new_system('m') in the Command Window.",
                            )
                            .color(p.text_muted),
                        )
                        .wrap(),
                    );
                    return;
                }
                ui.label(RichText::new("Loaded models").color(p.text_muted));
                ui.add_space(tokens::XS);
                let mut chosen = None;
                for m in &self.models {
                    // R9: an unsaved model is marked with '*'.
                    let label = if self.model_is_dirty(m) {
                        format!("{m} *")
                    } else {
                        m.clone()
                    };
                    let button = ui.button(label);
                    let button = if self.model_is_dirty(m) {
                        button.on_hover_text("Unsaved changes")
                    } else {
                        button
                    };
                    if button.clicked() {
                        chosen = Some(m.clone());
                    }
                }
                if let Some(m) = chosen {
                    self.show_model(&m);
                }
            });
    }
}

/// Hover tooltip describing a block's full value/type when hovering its body
/// (so shortened/ellipsized values like `"1/m…"` or `"damp…"` stay readable).
fn block_hover_tooltip(
    d: &Diagram,
    idx: usize,
    base_vars: &BTreeMap<String, matrust::Array>,
) -> Option<String> {
    let b = d.blocks.get(idx)?;
    let kind = bd_canvas::type_label(b);
    let detail: Option<String> = match kind {
        "Gain" => b.param("Gain").map(|v| format!("Gain = {}", v.trim())),
        "Bias" => b.param("Bias").map(|v| format!("Bias = {}", v.trim())),
        "Constant" => b.param("Value").map(|v| format!("Value = {}", v.trim())),
        "Enumerated Constant" => b.param("Value").map(|v| format!("Value = {}", v.trim())),
        "ModelReference" => bd_canvas::referenced_model_name(b).map(|m| format!("Model: {m}")),
        "Sum" => b.param("Inputs").map(|v| format!("Signs: {}", v.trim())),
        _ if bd_canvas::is_variant_subsystem(b) => {
            bd_canvas::active_variant_name(d, idx, base_vars)
                .map(|a| format!("Active variant: {a}"))
                .or_else(|| Some("Variant Subsystem".to_string()))
        }
        _ => None,
    };
    let detail = detail.filter(|s| !s.is_empty())?;
    Some(format!("{} ({kind})\n{detail}", b.name))
}

/// Whether a run of `d` shows its results in this window: a block that draws
/// or shows a signal, or a logged signal.
fn shows_results(d: &Diagram) -> bool {
    d.blocks.iter().any(|b| {
        super::bd_scope::sink_kind(b).is_some()
            || b.ports.signals.iter().any(|(_, signal)| signal.logged)
    })
}

/// Removes the `"Line 1, column 1:"` script-position prefix added by
/// `Engine::execute` when internal toolbar runs or edits fail.
pub fn clean_tool_error(msg: &str) -> String {
    let trimmed = msg.trim();
    if let Some(rest) = trimmed.strip_prefix("Line 1, column 1:") {
        rest.trim_start().to_string()
    } else {
        trimmed.to_string()
    }
}

fn consume_clip(i: &mut egui::InputState, key: egui::Key, pred: fn(&egui::Event) -> bool) -> bool {
    let ev = i.events.iter().any(pred);
    if ev {
        i.events.retain(|e| !pred(e));
    }
    i.consume_key(egui::Modifiers::COMMAND, key) | i.consume_key(egui::Modifiers::CTRL, key) | ev
}

/// Screen rectangle for the inline rename TextEdit positioned below `block_screen`,
/// clamped inside `view`.
fn rename_edit_rect(block_screen: Rect, view: Rect) -> Rect {
    let w = block_screen.width().max(120.).min(view.width().max(40.));
    let h = tokens::CONTROL;
    let min_x =
        (block_screen.center().x - w / 2.).clamp(view.left(), (view.right() - w).max(view.left()));
    let min_y = (block_screen.bottom() + 2.).clamp(view.top(), (view.bottom() - h).max(view.top()));
    Rect::from_min_size(Pos2::new(min_x, min_y), egui::vec2(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, Rect, Vec2};
    use matrust::BlocksimExt;
    use matrust::Engine;

    pub(super) fn engine(script: &str) -> Engine {
        let mut e = Engine::default();
        e.execute(script)
            .unwrap_or_else(|err| panic!("{script}: {err}"));
        e
    }

    /// The view after the engine ran `script`, showing model `m`.
    pub(super) fn view_of(e: &mut Engine, m: &str) -> BdView {
        let mut v = BdView {
            open: true,
            ..Default::default()
        };
        v.show_model(m);
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        v
    }

    pub(super) fn frame(ctx: &egui::Context, v: &mut BdView, events: Vec<egui::Event>, size: Vec2) {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
    }

    pub(super) fn texts(ctx: &egui::Context, v: &mut BdView, size: Vec2) -> Vec<String> {
        let out = crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    const SUB: &str = "new_system('m'); add_block('simulink/Sources/Constant','m/C'); \
        add_block('simulink/Ports & Subsystems/Subsystem','m/Sub'); \
        add_block('simulink/Ports & Subsystems/Subsystem','m/Sub/Inner'); \
        add_block('simulink/Sinks/Scope','m/S');";

    #[test]
    fn bd_b1_snapshot_after_add_block() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Math Operations/Gain','m/G','Position',[200 100 240 140]);",
        );
        let v = view_of(&mut e, "m");
        assert_eq!(v.models, ["m"]);
        let d = v.diagram.as_ref().unwrap();
        let g = d.block_index("G").unwrap();
        assert_eq!(d.blocks[g].block_type, "Gain");
        assert_eq!(d.blocks[g].position, [200., 100., 240., 140.]);
        assert_eq!(bd_canvas::port_counts(&d.blocks[g]), (1, 1, 0));
        assert!(v.revision > 0);
    }

    #[test]
    fn bd_b1_revision_bumps_on_engine_edits() {
        let mut e = engine("new_system('m');");
        let r0 = e.blocksim_snapshot(None, 0).revision;
        assert_eq!(e.blocksim_snapshot(None, 0).revision, r0, "a read keeps it");
        e.execute("add_block('simulink/Math Operations/Gain','m/G');")
            .unwrap();
        let r1 = e.blocksim_snapshot(None, 0).revision;
        assert!(r1 > r0);
        e.execute("set_param('m/G','Position',[10 10 50 50]);")
            .unwrap();
        let r2 = e.blocksim_snapshot(None, 0).revision;
        assert!(r2 > r1);
        // The view asks again only when a finished job reports a new revision.
        let mut v = view_of(&mut e, "m");
        assert!(v.take_wanted().is_none());
        v.note_revision(v.revision);
        assert!(v.take_wanted().is_none());
        e.execute("delete_block('m/G');").unwrap();
        v.note_revision(e.blocksim_snapshot(None, 0).revision);
        let (name, since) = v.take_wanted().expect("a newer revision is fetched");
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        assert!(v.diagram.as_ref().unwrap().blocks.is_empty());
        // An empty registry stays at revision 0: no job after every command.
        assert_eq!(Engine::default().blocksim_snapshot(None, 0).revision, 0);
    }

    #[test]
    fn bd_b1_subsystem_open_and_close() {
        let mut e = engine(SUB);
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let root = bd_canvas::system_blocks(&d, "");
        let names = |d: &Diagram, b: &[usize]| {
            let mut n: Vec<String> = b.iter().map(|&i| d.blocks[i].name.clone()).collect();
            n.sort();
            n
        };
        assert_eq!(names(&d, &root), ["C", "S", "Sub"]);
        let c = d.block_index("C").unwrap();
        assert!(!v.enter(c), "a Constant does not open");
        let sub = d.block_index("Sub").unwrap();
        assert!(v.enter(sub));
        assert_eq!(v.parent(), "Sub");
        let inside = bd_canvas::system_blocks(&d, &v.parent());
        // The library Subsystem holds an In1 -> Out1 pair, plus Inner.
        let inside_names = names(&d, &inside);
        assert!(
            inside_names.contains(&"Inner".to_string()),
            "{inside_names:?}"
        );
        let types: Vec<&str> = inside
            .iter()
            .map(|&i| d.blocks[i].block_type.as_str())
            .collect();
        assert!(
            types.contains(&"Inport") && types.contains(&"Outport"),
            "{types:?}"
        );
        // Double-click on Inner on the canvas opens it.
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let inner = d.block_in("Sub", "Inner").unwrap();
        let rect = v.canvas_rect.unwrap();
        let inside_blocks = bd_canvas::system_blocks(&d, "Sub");
        let at = v.camera.to_screen(rect.min, {
            let c = bd_canvas::shown_rect(&d, &inside_blocks, inner).center();
            [c.x as f64, c.y as f64]
        });
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(at)], size);
        frame(&ctx, &mut v, vec![click(true), click(false)], size);
        frame(&ctx, &mut v, vec![click(true), click(false)], size);
        assert_eq!(v.path, ["Sub", "Inner"]);
        // Closing: the system shown goes back up.
        v.up_to(1);
        assert_eq!(v.parent(), "Sub");
    }

    #[test]
    fn bd_b1_breadcrumb_goes_up() {
        let mut e = engine(SUB);
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        assert!(v.enter(d.block_index("Sub").unwrap()));
        assert!(v.enter(d.block_in("Sub", "Inner").unwrap()));
        assert_eq!(v.crumbs(), ["m", "Sub", "Inner"]);
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        let shown = texts(&ctx, &mut v, size);
        assert!(shown.contains(&"m".to_string()) && shown.contains(&">".to_string()));
        assert!(v.status().starts_with("m > Sub > Inner"), "{}", v.status());
        // Click the "m" crumb: back at the root.
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let at = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "m" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("the model crumb is drawn");
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(at)], size);
        frame(&ctx, &mut v, vec![click(true)], size);
        frame(&ctx, &mut v, vec![click(false)], size);
        assert!(v.path.is_empty(), "{:?}", v.path);
        assert_eq!(v.crumbs(), ["m"]);
    }

    #[test]
    fn bd_b1_zoom_and_fit() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Math Operations/Gain','m/A','Position',[0 0 40 40]); \
             add_block('simulink/Math Operations/Gain','m/B','Position',[960 460 1000 500]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let rect = v.canvas_rect.unwrap();
        // Fit: both blocks inside the canvas, the zoom below 1.
        let d = v.diagram.clone().unwrap();
        for name in ["A", "B"] {
            let r = bd_canvas::block_rect(&d.blocks[d.block_index(name).unwrap()]);
            for c in [r.min, r.max] {
                let s = v.camera.to_screen(rect.min, [c.x as f64, c.y as f64]);
                assert!(rect.contains(s), "{name} {s:?} outside {rect:?}");
            }
        }
        assert!(v.camera.zoom < 1.);
        assert_eq!(v.painted.blocks, 2);
        // Zoom about a point keeps that point fixed.
        let cam = v.camera;
        let pointer = rect.center() + Vec2::new(30., -20.);
        let under = cam.to_model(rect.min, pointer);
        v.camera.zoom_at(rect.min, pointer, 2.);
        assert!((v.camera.zoom - cam.zoom * 2.).abs() < 1e-5);
        let back = v.camera.to_screen(rect.min, under);
        assert!((back - pointer).length() < 1e-3, "{back:?} vs {pointer:?}");
        // The wheel zooms in on the canvas.
        let before = v.camera.zoom;
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., 120.),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
            size,
        );
        assert!(v.camera.zoom > before, "{} vs {before}", v.camera.zoom);
        // Dragging empty space pans.
        let empty = rect.min + Vec2::new(4., rect.height() - 4.);
        let offset = v.camera.offset;
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(empty)], size);
        frame(&ctx, &mut v, vec![press(empty, true)], size);
        let to = empty + Vec2::new(60., -40.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(to)], size);
        frame(&ctx, &mut v, vec![press(to, false)], size);
        assert_ne!(v.camera.offset, offset, "drag pans the view");
        // Zoom stays bounded.
        v.camera.zoom_at(rect.min, pointer, 1e9);
        assert_eq!(v.camera.zoom, bd_canvas::MAX_ZOOM);
    }

    #[test]
    fn bd_b1_empty_state() {
        let mut e = Engine::default();
        let mut v = BdView {
            open: true,
            ..Default::default()
        };
        v.refresh();
        let (name, since) = v.take_wanted().unwrap();
        assert!(!v.receive(e.blocksim_snapshot(name.as_deref(), since)));
        assert!(v.models.is_empty() && v.model.is_none());
        assert_eq!(v.status(), "No block diagrams are loaded");
        let ctx = egui::Context::default();
        for width in [480., 1280.] {
            let shown = texts(&ctx, &mut v, Vec2::new(width, 600.));
            assert!(
                shown
                    .iter()
                    .any(|t| t.contains("No block diagrams are loaded")),
                "{shown:?}"
            );
        }
        // An empty model shows its (empty) root with a hint.
        e.execute("new_system('e');").unwrap();
        v.refresh();
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        assert_eq!(v.model.as_deref(), Some("e"), "the only model is shown");
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        let shown = texts(&ctx, &mut v, Vec2::new(800., 600.));
        assert!(
            shown
                .iter()
                .any(|t| t.contains("This system has no blocks")),
            "{shown:?}"
        );
        assert_eq!(v.painted.blocks, 0);
    }

    #[test]
    fn bd_b1_hundred_blocks_render() {
        let mut script = String::from("new_system('big');");
        for k in 0..120 {
            let (x, y) = ((k % 12) * 80, (k / 12) * 70);
            script.push_str(&format!(
                "add_block('simulink/Math Operations/Gain','big/G{k}','Position',[{x} {y} {} {}]);",
                x + 40,
                y + 40
            ));
        }
        for k in 0..119 {
            if k % 12 != 11 {
                script.push_str(&format!("add_line('big','G{k}/1','G{}/1');", k + 1));
            }
        }
        let mut e = engine(&script);
        let mut v = view_of(&mut e, "big");
        let ctx = egui::Context::default();
        for size in [Vec2::new(640., 480.), Vec2::new(1440., 900.)] {
            v.fit_pending = true;
            frame(&ctx, &mut v, vec![], size);
            let rect = v.canvas_rect.unwrap();
            assert!(rect.width() > 100. && rect.height() > 100., "{rect:?}");
            assert!(rect.max.x <= size.x + 0.5 && rect.max.y <= size.y + 0.5);
            assert_eq!(v.painted.blocks, 120, "every block is in view after fit");
            assert_eq!(v.painted.lines, 110);
            assert_eq!(v.painted.ports, 240);
        }
        assert!(v.status().contains("120 blocks"), "{}", v.status());
    }

    #[test]
    fn bd_b1_block_labels_and_ports_drawn() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Math Operations/Sum','m/Add','Inputs','|++-', \
             'Position',[100 100 140 160]); add_block('simulink/Sinks/Scope','m/Look', \
             'Position',[300 100 330 160]);",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let add = &d.blocks[d.block_index("Add").unwrap()];
        assert_eq!(bd_canvas::port_counts(add), (3, 1, 0));
        // Ports spread down the edges.
        let ys: Vec<f32> = (1..=3)
            .map(|k| bd_canvas::port_point(add, matrust::blocksim::PortKind::Inport, k).y)
            .collect();
        assert_eq!(ys, [110., 130., 150.]);
        let out = bd_canvas::port_point(add, matrust::blocksim::PortKind::Outport, 1);
        assert_eq!(out, Pos2::new(140., 130.));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        let shown = texts(&ctx, &mut v, size);
        for t in ["Add", "Sum", "Look", "Scope", "m"] {
            assert!(shown.contains(&t.to_string()), "{t} not in {shown:?}");
        }
        assert_eq!(v.painted.ports, 5);
    }

    #[test]
    fn bd_b1_line_with_branch() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Sources/Constant','m/C','Position',[0 100 30 130]); \
             add_block('simulink/Sinks/Scope','m/S1','Position',[200 40 230 70]); \
             add_block('simulink/Sinks/Scope','m/S2','Position',[200 160 230 190]); \
             add_line('m','C/1','S1/1'); add_line('m','C/1','S2/1');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        assert_eq!(d.lines.len(), 1, "one signal with two destinations");
        let r = bd_canvas::route(&d, &d.lines[0]).unwrap();
        let b = r.branch.expect("a branch point");
        assert_eq!(b.y, 115.);
        assert!(b.x > 30. && b.x < 200.);
        assert_eq!(r.ends, [Pos2::new(200., 55.), Pos2::new(200., 175.)]);
        // Orthogonal: every segment is horizontal or vertical.
        assert!(r.segments.iter().all(|[a, b]| a.x == b.x || a.y == b.y));
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![], Vec2::new(800., 600.));
        assert_eq!((v.painted.lines, v.painted.branches), (1, 1));
    }

    #[test]
    fn bd_b1_subsystem_deleted_trims_path_and_closed_model_clears() {
        let mut e = engine(SUB);
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        v.enter(d.block_index("Sub").unwrap());
        e.execute("delete_block('m/Sub');").unwrap();
        v.note_revision(e.blocksim_snapshot(None, 0).revision);
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        assert!(v.path.is_empty());
        e.execute("close_system('m', 0);").unwrap();
        v.note_revision(e.blocksim_snapshot(None, 0).revision);
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        assert!(v.model.is_none() && v.diagram.is_none() && v.models.is_empty());
    }

    /// R9 (UI review 2): closing the shown model shows the model used most
    /// recently that is still loaded; the empty-state list marks unsaved
    /// models with '*'.
    #[test]
    fn r9_close_shows_the_recent_model_and_lists_mark_unsaved() {
        let mut e = engine("new_system('a'); new_system('b'); new_system('c');");
        let mut v = view_of(&mut e, "a");
        let sync = |e: &mut Engine, v: &mut BdView| {
            v.note_revision(e.blocksim_snapshot(None, 0).revision);
            if let Some((name, since)) = v.take_wanted() {
                v.receive(e.blocksim_snapshot(name.as_deref(), since));
            }
        };
        v.show_model("c");
        sync(&mut e, &mut v);
        v.show_model("b");
        sync(&mut e, &mut v);
        e.execute("close_system('b', 0);").unwrap();
        sync(&mut e, &mut v);
        sync(&mut e, &mut v);
        assert_eq!(
            v.model.as_deref(),
            Some("c"),
            "the most recent loaded model"
        );
        assert!(v.diagram.as_ref().is_some_and(|d| d.name == "c"));
        // The empty state lists 'a *' for an unsaved model.
        v.model = None;
        v.diagram = None;
        v.note_dirty_models(vec![super::super::worker::DirtyBlockModel {
            name: "a".into(),
            file: None,
        }]);
        let ctx = egui::Context::default();
        let texts = texts(&ctx, &mut v, Vec2::new(800., 600.));
        assert!(texts.iter().any(|t| t == "a *"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "c"), "{texts:?}");
    }

    #[test]
    fn bd_b1_fix_coincident_blocks_cascade_and_hit_topmost() {
        // Overlapping blocks with distinct positions: hit-test topmost-first (paint order).
        let mut e = engine(
            "new_system('ov'); \
             add_block('simulink/Math Operations/Gain','ov/A','Position',[0 0 40 40]); \
             add_block('simulink/Math Operations/Gain','ov/B','Position',[20 0 60 40]);",
        );
        let v = view_of(&mut e, "ov");
        let d = v.diagram.as_ref().unwrap();
        let blocks = bd_canvas::system_blocks(d, "");
        let b = d.block_index("B").unwrap();
        assert_eq!(
            bd_canvas::block_at(d, &blocks, [30., 20.]),
            Some(b),
            "overlap hits the later-painted topmost block"
        );

        // Coincident blocks at the default position cascade so each is visible and clickable,
        // and double-clicking Sub opens it.
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/In1','m/In1'); \
             add_block('simulink/Sinks/Out1','m/Out1'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Sub');",
        );
        let mut v = view_of(&mut e, "m");
        let d = v.diagram.clone().unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let in1 = d.block_index("In1").unwrap();
        let out1 = d.block_index("Out1").unwrap();
        let sub = d.block_index("Sub").unwrap();
        assert_eq!(d.blocks[in1].position, d.blocks[out1].position);
        assert_eq!(d.blocks[in1].position, d.blocks[sub].position);
        let r_in = bd_canvas::shown_rect(&d, &blocks, in1);
        let r_out = bd_canvas::shown_rect(&d, &blocks, out1);
        let r_sub = bd_canvas::shown_rect(&d, &blocks, sub);
        assert_ne!(r_in.min, r_out.min);
        assert_ne!(r_out.min, r_sub.min);
        assert_eq!(
            bd_canvas::block_at(
                &d,
                &blocks,
                [r_in.min.x as f64 + 1., r_in.min.y as f64 + 1.]
            ),
            Some(in1)
        );
        assert_eq!(
            bd_canvas::block_at(
                &d,
                &blocks,
                [r_sub.center().x as f64, r_sub.center().y as f64]
            ),
            Some(sub)
        );
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        assert_eq!(v.painted.blocks, 3);
        let rect = v.canvas_rect.unwrap();
        let at = v
            .camera
            .to_screen(rect.min, [r_sub.center().x as f64, r_sub.center().y as f64]);
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(at)], size);
        frame(&ctx, &mut v, vec![click(true), click(false)], size);
        frame(&ctx, &mut v, vec![click(true), click(false)], size);
        assert_eq!(v.path, ["Sub"]);
    }

    #[test]
    fn bd_b1_fix_revision_tracks_workspace_and_file() {
        let mut e =
            engine("new_system('m'); mw = get_param('m','ModelWorkspace'); assignin(mw,'k',1);");
        let r1 = e.blocksim_snapshot(None, 0).revision;
        assert_eq!(e.blocksim_snapshot(None, 0).revision, r1);
        // Second assignin on an already-dirty model changes the revision.
        e.execute("assignin(mw,'k',2);").unwrap();
        let r2 = e.blocksim_snapshot(None, 0).revision;
        assert!(r2 > r1, "second assignin must bump revision ({r2} vs {r1})");
        e.execute("assignin(mw,'label','two');").unwrap();
        let r3 = e.blocksim_snapshot(None, 0).revision;
        assert!(r3 > r2, "char assignin must bump revision ({r3} vs {r2})");
        e.execute("assignin(mw,'label','three');").unwrap();
        let r4 = e.blocksim_snapshot(None, 0).revision;
        assert!(r4 > r3, "char overwrite must bump revision ({r4} vs {r3})");

        // save_system to another folder under the same model name changes Diagram.file
        // (while name stays 'm' and dirty stays false) and must bump the revision.
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let p1 = dir1
            .path()
            .join("m.mrsim")
            .to_string_lossy()
            .replace('\\', "/");
        let p2 = dir2
            .path()
            .join("m.mrsim")
            .to_string_lossy()
            .replace('\\', "/");
        e.execute(&format!("save_system('m','{p1}');")).unwrap();
        let r5 = e.blocksim_snapshot(None, 0).revision;
        assert!(r5 > r4);
        let snap1 = e.blocksim_snapshot(Some("m"), 0);
        assert_eq!(snap1.revision, r5);
        assert!(!snap1.diagram.as_ref().unwrap().dirty);
        e.execute(&format!("save_system('m','{p2}');")).unwrap();
        let r6 = e.blocksim_snapshot(None, 0).revision;
        assert!(
            r6 > r5,
            "save_system to another folder under the same name must bump revision ({r6} vs {r5})"
        );
    }

    #[test]
    fn bd_b1_fix_pan_gesture_decided_at_press() {
        let mut e = engine(
            "new_system('m'); add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 160 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let rect = v.canvas_rect.unwrap();
        let d = v.diagram.clone().unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let g = d.block_index("G").unwrap();
        let g_rect = bd_canvas::shown_rect(&d, &blocks, g);
        let g_right = v
            .camera
            .to_screen(rect.min, [g_rect.right() as f64, g_rect.center().y as f64]);
        let g_center = v.camera.to_screen(
            rect.min,
            [g_rect.center().x as f64, g_rect.center().y as f64],
        );

        // Press on empty space just right of G.
        let p0 = g_right + Vec2::new(15., 0.);
        assert!(rect.contains(p0));
        assert_eq!(
            bd_canvas::block_at(&d, &blocks, v.camera.to_model(rect.min, p0)),
            None
        );
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let start_offset = v.camera.offset;
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p0)], size);
        frame(&ctx, &mut v, vec![press(p0, true)], size);

        // First drag step slides G right so G now covers the original press point p0.
        let step1 = g_right.x - g_center.x + 15.;
        let p1 = p0 + Vec2::new(step1, 0.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p1)], size);
        assert_eq!(
            bd_canvas::block_at(&d, &blocks, v.camera.to_model(rect.min, p0)),
            Some(g),
            "G must now sit under the original press point"
        );
        let mid_offset = v.camera.offset;
        assert!(mid_offset.x > start_offset.x + step1 - 1.);

        // Continuing the drag must keep panning even though G is under p0.
        let p2 = p1 + Vec2::new(50., 0.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p2)], size);
        frame(&ctx, &mut v, vec![press(p2, false)], size);
        assert!(
            v.camera.offset.x > mid_offset.x + 45.,
            "pan stopped when block slid under press point: {:?} -> {:?}",
            mid_offset,
            v.camera.offset
        );

        // Conversely, pressing directly on G must not pan when dragged.
        let g_now = v.camera.to_screen(
            rect.min,
            [g_rect.center().x as f64, g_rect.center().y as f64],
        );
        let before_block_drag = v.camera.offset;
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(g_now)], size);
        frame(&ctx, &mut v, vec![press(g_now, true)], size);
        let p3 = g_now + Vec2::new(120., 40.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(p3)], size);
        frame(&ctx, &mut v, vec![press(p3, false)], size);
        assert_eq!(
            v.camera.offset, before_block_drag,
            "dragging a block must not pan"
        );
    }

    #[test]
    fn bd_b1_fix_fit_shows_wide_extent() {
        let mut e = engine(
            "new_system('wide'); \
             add_block('simulink/Math Operations/Gain','wide/Left','Position',[0 0 40 40]); \
             add_block('simulink/Math Operations/Gain','wide/Right','Position',[30000 0 30040 40]);",
        );
        let mut v = view_of(&mut e, "wide");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let rect = v.canvas_rect.unwrap();
        assert!(
            v.camera.zoom < bd_canvas::MIN_ZOOM,
            "zoom {} must drop below MIN_ZOOM ({}) for a 30040 px span in 800 pt",
            v.camera.zoom,
            bd_canvas::MIN_ZOOM
        );
        let d = v.diagram.clone().unwrap();
        for name in ["Left", "Right"] {
            let r = bd_canvas::block_rect(&d.blocks[d.block_index(name).unwrap()]);
            for c in [r.min, r.max] {
                let s = v.camera.to_screen(rect.min, [c.x as f64, c.y as f64]);
                assert!(rect.contains(s), "{name} corner {s:?} outside {rect:?}");
            }
        }
        assert_eq!(v.painted.blocks, 2, "both blocks are painted after Fit");
        // Zooming out from an already-fitted ultra-wide view must not jump zoom upward.
        let fitted = v.camera.zoom;
        v.camera.zoom_at(rect.min, rect.center(), 0.9);
        assert!((v.camera.zoom - fitted).abs() < 1e-6);
    }

    /// Runs every pending edit in `v` through `e` and feeds the result back
    /// into `v.receive_edit`, mirroring the worker's `Job::BlockDiagramEdit`.
    pub(super) fn drain_edits(e: &mut Engine, v: &mut BdView) -> usize {
        let mut ran = 0;
        while let Some((model, stmts)) = v.take_pending_edit() {
            let res = crate::worker::run_block_diagram_edit(e, &model, &stmts);
            let rev = e.blocksim_snapshot(None, 0).revision;
            v.receive_edit(res, rev);
            ran += 1;
        }
        ran
    }

    fn pointer_btn(pos: Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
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

    pub(super) fn drag(
        ctx: &egui::Context,
        v: &mut BdView,
        size: Vec2,
        from: Pos2,
        to: Pos2,
        modifiers: egui::Modifiers,
    ) {
        frame(ctx, v, vec![egui::Event::PointerMoved(from)], size);
        frame(ctx, v, vec![pointer_btn(from, true, modifiers)], size);
        frame(ctx, v, vec![egui::Event::PointerMoved(to)], size);
        frame(ctx, v, vec![pointer_btn(to, false, modifiers)], size);
    }

    pub(super) fn block_center(v: &BdView, name: &str) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let rect = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, &v.parent());
        let i = d.block_in(&v.parent(), name).unwrap();
        let c = bd_canvas::shown_rect(d, &blocks, i).center();
        v.camera.to_screen(rect.min, [c.x as f64, c.y as f64])
    }

    pub(super) fn port_screen(
        v: &BdView,
        name: &str,
        kind: matrust::blocksim::PortKind,
        port: usize,
    ) -> Pos2 {
        let d = v.diagram.as_ref().unwrap();
        let rect = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, &v.parent());
        let block = d.block_in(&v.parent(), name).unwrap();
        bd_canvas::port_screen_pos(
            rect.min,
            &v.camera,
            d,
            &blocks,
            PortRef { block, port, kind },
        )
        .unwrap()
    }

    #[test]
    fn bd_b2_move_snaps_and_persists_position() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 140 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Drag G by an off-grid model delta (+37, +29) -> top-left (137, 129) snaps to (136, 128).
        let start = block_center(&v, "G");
        let end = start + Vec2::new(37. * v.camera.zoom, 29. * v.camera.zoom);
        drag(&ctx, &mut v, size, start, end, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        // Persist check via MATLAB get_param('m/G', 'Position').
        e.execute("pos = get_param('m/G','Position');").unwrap();
        let pos = match e.workspace().get("pos").unwrap() {
            matrust::Array::Numeric(m) => m.data().to_vec(),
            other => panic!("expected numeric Position, got {other:?}"),
        };
        assert_eq!(pos, vec![136., 128., 176., 168.]);
        assert_eq!(pos[0] % bd_edit::GRID, 0.);
        assert_eq!(pos[1] % bd_edit::GRID, 0.);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("G").unwrap()].position,
            [136., 128., 176., 168.]
        );
    }

    #[test]
    fn bd_b2_select_click_shift_click_and_rubber_band() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/A','Position',[80 80 120 120]); \
             add_block('simulink/Math Operations/Gain','m/B','Position',[200 80 240 120]); \
             add_block('simulink/Math Operations/Gain','m/C','Position',[400 240 440 280]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let pa = block_center(&v, "A");
        let pb = block_center(&v, "B");
        // Plain click selects A.
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pa)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pa, true, egui::Modifiers::NONE),
                pointer_btn(pa, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert_eq!(v.selected_block_names(), ["A"]);

        // Shift-click adds B.
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pb)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pb, true, egui::Modifiers::SHIFT),
                pointer_btn(pb, false, egui::Modifiers::SHIFT),
            ],
            size,
        );
        assert_eq!(v.selected_block_names(), ["A", "B"]);

        // Shift-click on A toggles A off.
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pa)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pa, true, egui::Modifiers::SHIFT),
                pointer_btn(pa, false, egui::Modifiers::SHIFT),
            ],
            size,
        );
        assert_eq!(v.selected_block_names(), ["B"]);

        // Click empty space clears selection.
        let rect = v.canvas_rect.unwrap();
        let empty = rect.min + Vec2::new(6., 6.);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(empty)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(empty, true, egui::Modifiers::NONE),
                pointer_btn(empty, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert!(v.selected_block_names().is_empty());

        // Shift + drag rubber band covering A and B (not C) selects both.
        let band_start = pa - Vec2::new(40., 40.);
        let band_end = pb + Vec2::new(40., 40.);
        drag(
            &ctx,
            &mut v,
            size,
            band_start,
            band_end,
            egui::Modifiers::SHIFT,
        );
        assert_eq!(v.selected_block_names(), ["A", "B"]);

        // Dragging A moves both selected blocks A and B together; C stays put.
        let delta = Vec2::new(32. * v.camera.zoom, 16. * v.camera.zoom);
        drag(&ctx, &mut v, size, pa, pa + delta, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("A").unwrap()].position,
            [112., 96., 152., 136.]
        );
        assert_eq!(
            d.blocks[d.block_index("B").unwrap()].position,
            [232., 96., 272., 136.]
        );
        assert_eq!(
            d.blocks[d.block_index("C").unwrap()].position,
            [400., 240., 440., 280.]
        );
    }

    #[test]
    fn bd_b2_connect_adds_line_in_line_handles() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[80 100 120 140]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[280 100 320 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let src = port_screen(&v, "C", matrust::blocksim::PortKind::Outport, 1);
        let dst = port_screen(&v, "S", matrust::blocksim::PortKind::Inport, 1);
        drag(&ctx, &mut v, size, src, dst, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        e.execute(
            "lh_c = get_param('m/C','LineHandles'); \
             lh_s = get_param('m/S','LineHandles'); \
             h_out = lh_c.Outport; h_in = lh_s.Inport;",
        )
        .unwrap();
        let h_out = match e.workspace().get("h_out").unwrap() {
            matrust::Array::Numeric(m) => m.data()[0],
            other => panic!("expected scalar handle, got {other:?}"),
        };
        let h_in = match e.workspace().get("h_in").unwrap() {
            matrust::Array::Numeric(m) => m.data()[0],
            other => panic!("expected scalar handle, got {other:?}"),
        };
        assert!(h_out > 0. && h_out == h_in, "out={h_out}, in={h_in}");
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 1);
    }

    #[test]
    fn bd_b2_branch_from_existing_line() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[60 100 100 140]); \
             add_block('simulink/Sinks/Scope','m/S1','Position',[260 40 300 80]); \
             add_block('simulink/Sinks/Scope','m/S2','Position',[260 160 300 200]); \
             add_line('m','C/1','S1/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Pick a point on the first segment of the existing C -> S1 line.
        let d = v.diagram.as_ref().unwrap();
        let route = bd_canvas::route(d, &d.lines[0]).unwrap();
        let [a, b] = route.segments[0];
        let mid = Pos2::new((a.x + b.x) / 2., (a.y + b.y) / 2.);
        let rect = v.canvas_rect.unwrap();
        let line_pt = v.camera.to_screen(rect.min, [mid.x as f64, mid.y as f64]);
        let dst2 = port_screen(&v, "S2", matrust::blocksim::PortKind::Inport, 1);

        drag(&ctx, &mut v, size, line_pt, dst2, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.as_ref().unwrap();
        assert_eq!(d.lines.len(), 1, "branch shares the signal line");
        assert_eq!(
            d.lines[0].dsts.len(),
            2,
            "two destinations on the branched line"
        );
        e.execute(
            "lh1 = get_param('m/S1','LineHandles'); \
             lh2 = get_param('m/S2','LineHandles'); \
             same = double(lh1.Inport == lh2.Inport && lh1.Inport > 0);",
        )
        .unwrap();
        let same = match e.workspace().get("same").unwrap() {
            matrust::Array::Numeric(m) => m.data()[0],
            _ => 0.,
        };
        assert_eq!(same, 1., "both scopes share the branched line handle");
    }

    #[test]
    fn bd_b2_delete_line_disconnects() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[60 100 100 140]); \
             add_block('simulink/Sinks/Scope','m/S1','Position',[260 40 300 80]); \
             add_block('simulink/Sinks/Scope','m/S2','Position',[260 160 300 200]); \
             add_line('m','C/1','S1/1'); add_line('m','C/1','S2/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Click on the horizontal segment entering S2/1 (branch 1, not the shared trunk).
        let d = v.diagram.as_ref().unwrap();
        let route = bd_canvas::route(d, &d.lines[0]).unwrap();
        let branch_seg = route
            .segments
            .iter()
            .zip(&route.segment_dsts)
            .rfind(|(_, dst)| **dst == Some(1))
            .map(|(seg, _)| *seg)
            .unwrap();
        let mid = Pos2::new(
            (branch_seg[0].x + branch_seg[1].x) / 2.,
            (branch_seg[0].y + branch_seg[1].y) / 2.,
        );
        let rect = v.canvas_rect.unwrap();
        let pt = v.camera.to_screen(rect.min, [mid.x as f64, mid.y as f64]);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pt)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pt, true, egui::Modifiers::NONE),
                pointer_btn(pt, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert_eq!(v.selected_line_count(), 1);

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Delete, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.as_ref().unwrap();
        assert_eq!(d.lines.len(), 1);
        assert_eq!(
            d.lines[0].dsts.len(),
            1,
            "only S2 branch removed; S1 stays connected"
        );
        assert_eq!(d.blocks[d.lines[0].dsts[0].block].name, "S1");
    }

    #[test]
    fn bd_b2_delete_block_removes_its_lines() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 100 80 140]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[160 100 200 140]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[280 100 320 140]); \
             add_line('m','C/1','G/1'); add_line('m','G/1','S/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let pg = block_center(&v, "G");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pg)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pg, true, egui::Modifiers::NONE),
                pointer_btn(pg, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert_eq!(v.selected_block_names(), ["G"]);

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Delete, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.as_ref().unwrap();
        assert!(d.block_index("G").is_none());
        assert!(d.lines.is_empty(), "lines attached to G must be removed");
        e.execute(
            "lc = get_param('m/C','LineHandles'); ls = get_param('m/S','LineHandles'); \
             gone = double(lc.Outport == -1 && ls.Inport == -1);",
        )
        .unwrap();
        let gone = match e.workspace().get("gone").unwrap() {
            matrust::Array::Numeric(m) => m.data()[0],
            _ => 0.,
        };
        assert_eq!(gone, 1.);
    }

    #[test]
    fn bd_b2_rename_with_quote_in_name() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[100 100 160 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        // Locate the rendered name label "G" below the block.
        let label_pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "G" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("G label drawn");

        // Double-click the label to start inline rename.
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(label_pos)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(label_pos, true, egui::Modifiers::NONE),
                pointer_btn(label_pos, false, egui::Modifiers::NONE),
            ],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(label_pos, true, egui::Modifiers::NONE),
                pointer_btn(label_pos, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert!(v.renaming(), "double-clicking label opens inline rename");

        // Type a name containing a single quote (selection replaces "G") and press Enter.
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::Text("O'Brien".into())],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
            size,
        );
        assert!(!v.renaming());
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.as_ref().unwrap();
        assert!(d.block_index("O'Brien").is_some());
        assert!(d.block_index("G").is_none());
        e.execute("nm = get_param('m/O''Brien','Name');").unwrap();
        let nm = match e.workspace().get("nm").unwrap() {
            matrust::Array::Character(c) => String::from_utf16_lossy(c.units()),
            other => panic!("expected char array, got {other:?}"),
        };
        assert_eq!(nm, "O'Brien");
    }

    #[test]
    fn bd_b2_undo_move_connect_and_delete() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 100 80 140]); \
             add_block('simulink/Math Operations/Gain','m/G','Gain','7','Position',[160 100 200 140]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[280 100 320 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // 1. Move G and undo with Ctrl+Z.
        let g0 = block_center(&v, "G");
        let g1 = g0 + Vec2::new(40. * v.camera.zoom, 24. * v.camera.zoom);
        drag(&ctx, &mut v, size, g0, g1, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(
            v.diagram.as_ref().unwrap().blocks
                [v.diagram.as_ref().unwrap().block_index("G").unwrap()]
            .position,
            [200., 128., 240., 168.]
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(
            v.diagram.as_ref().unwrap().blocks
                [v.diagram.as_ref().unwrap().block_index("G").unwrap()]
            .position,
            [160., 100., 200., 140.],
            "Ctrl+Z restored G's original position"
        );

        // 2. Connect C -> G and undo with Ctrl+Z.
        frame(&ctx, &mut v, vec![], size);
        let c_out = port_screen(&v, "C", matrust::blocksim::PortKind::Outport, 1);
        let g_in = port_screen(&v, "G", matrust::blocksim::PortKind::Inport, 1);
        drag(&ctx, &mut v, size, c_out, g_in, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 1);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(
            v.diagram.as_ref().unwrap().lines.is_empty(),
            "Ctrl+Z removed line"
        );

        // 3. Connect C -> G -> S, delete G, then undo with Ctrl+Z -> G (Gain='7') + both lines return.
        let g_out = port_screen(&v, "G", matrust::blocksim::PortKind::Outport, 1);
        let s_in = port_screen(&v, "S", matrust::blocksim::PortKind::Inport, 1);
        drag(&ctx, &mut v, size, c_out, g_in, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        drag(&ctx, &mut v, size, g_out, s_in, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 2);

        let pg = block_center(&v, "G");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(pg)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(pg, true, egui::Modifiers::NONE),
                pointer_btn(pg, false, egui::Modifiers::NONE),
            ],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Delete, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("G").is_none());
        assert!(v.diagram.as_ref().unwrap().lines.is_empty());

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        let g = d.block_index("G").expect("Ctrl+Z restored G");
        assert_eq!(d.blocks[g].position, [160., 100., 200., 140.]);
        assert_eq!(d.blocks[g].param("Gain"), Some("7"));
        assert_eq!(
            d.lines.len(),
            2,
            "Ctrl+Z restored both lines connected to G"
        );
    }

    #[test]
    fn bd_h2_escape_cancels_move_and_connect_gestures_without_clearing_selection() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 100 80 140]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[200 100 240 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Start dragging C, press Escape mid-drag, then release: no edit queued, selection kept.
        let c0 = block_center(&v, "C");
        let c1 = c0 + Vec2::new(48. * v.camera.zoom, 24. * v.camera.zoom);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(c0)], size);
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(c0, true, egui::Modifiers::NONE)],
            size,
        );
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(c1)], size);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(c1, false, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 0, "Escape cancelled move");
        assert_eq!(
            v.selected_block_names(),
            vec!["C"],
            "Escape cancelled gesture without clearing selection"
        );
        assert_eq!(
            v.diagram.as_ref().unwrap().blocks[0].position,
            [40., 100., 80., 140.]
        );

        // Start dragging a wire from C/1 toward S/1, press Escape before release: no line added.
        let c_out = port_screen(&v, "C", matrust::blocksim::PortKind::Outport, 1);
        let s_in = port_screen(&v, "S", matrust::blocksim::PortKind::Inport, 1);
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(c_out)], size);
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(c_out, true, egui::Modifiers::NONE)],
            size,
        );
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(s_in)], size);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![pointer_btn(s_in, false, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 0, "Escape cancelled wire drag");
        assert!(v.diagram.as_ref().unwrap().lines.is_empty());

        // Second Escape with no active gesture clears selection.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        assert!(v.selected_block_names().is_empty());
    }

    #[test]
    fn bd_h2_select_all_and_bulk_delete_undo_restores_wiring_and_positions() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Value','3','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/G1','Gain','2','Position',[160 40 200 80]); \
             add_block('simulink/Math Operations/Gain','m/G2','Gain','5','Position',[160 120 200 160]); \
             add_line('m','C/1','G1/1'); \
             add_line('m','C/1','G2/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Ctrl+A selects all blocks in the current system.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::A, egui::Modifiers::COMMAND)],
            size,
        );
        let mut sel = v.selected_block_names();
        sel.sort();
        assert_eq!(sel, vec!["C", "G1", "G2"]);

        // Backspace deletes all selected blocks in one atomic edit.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Backspace, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().blocks.is_empty());
        assert!(v.diagram.as_ref().unwrap().lines.is_empty());

        // Single Ctrl+Z restores every block, its parameters, positions, and fanout wires.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(d.blocks.len(), 3);
        let c = d.block_index("C").unwrap();
        let g1 = d.block_index("G1").unwrap();
        let g2 = d.block_index("G2").unwrap();
        assert_eq!(d.blocks[c].param("Value"), Some("3"));
        assert_eq!(d.blocks[g1].param("Gain"), Some("2"));
        assert_eq!(d.blocks[g2].param("Gain"), Some("5"));
        assert_eq!(d.blocks[g1].position, [160., 40., 200., 80.]);
        assert_eq!(d.blocks[g2].position, [160., 120., 200., 160.]);
        let fanout: usize = d.lines.iter().map(|l| l.dsts.len()).sum();
        assert_eq!(fanout, 2, "fanout branches restored");
    }

    #[test]
    fn bd_h2_arrow_nudge_group_and_shift_step_undo() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/A','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/B','Position',[160 80 200 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Select both blocks via Ctrl+A and nudge right by one GRID (8 px), then Shift+Down by 32 px.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::A, egui::Modifiers::COMMAND)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::ArrowRight, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("A").unwrap()].position,
            [48., 80., 88., 120.]
        );
        assert_eq!(
            d.blocks[d.block_index("B").unwrap()].position,
            [168., 80., 208., 120.]
        );

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::ArrowDown, egui::Modifiers::SHIFT)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("A").unwrap()].position,
            [48., 112., 88., 152.]
        );
        assert_eq!(
            d.blocks[d.block_index("B").unwrap()].position,
            [168., 112., 208., 152.]
        );

        // Two undos restore both positions exactly while preserving relative spacing.
        for _ in 0..2 {
            frame(
                &ctx,
                &mut v,
                vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
                size,
            );
            assert_eq!(drain_edits(&mut e, &mut v), 1);
        }
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("A").unwrap()].position,
            [40., 80., 80., 120.]
        );
        assert_eq!(
            d.blocks[d.block_index("B").unwrap()].position,
            [160., 80., 200., 120.]
        );
    }

    #[test]
    fn bd_h2_context_menu_disconnect_and_delete_block_undo() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 100 80 140]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[180 100 220 140]); \
             add_line('m','C/1','G/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Right-click the line midpoint and click "Disconnect".
        let c_out = port_screen(&v, "C", matrust::blocksim::PortKind::Outport, 1);
        let g_in = port_screen(&v, "G", matrust::blocksim::PortKind::Inport, 1);
        let mid = Pos2::new((c_out.x + g_in.x) * 0.5, (c_out.y + g_in.y) * 0.5);
        let sec = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(mid)], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events: vec![sec(mid, true), sec(mid, false)],
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let _ = out;
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let disc = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Disconnect" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Disconnect context menu item");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(disc)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(disc, true, egui::Modifiers::NONE),
                pointer_btn(disc, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().lines.is_empty());

        // Undo restores the wire.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 1);

        // Right-click block G and click "Delete Block".
        let gp = block_center(&v, "G");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(gp)], size);
        frame(&ctx, &mut v, vec![sec(gp, true), sec(gp, false)], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let del = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Delete Block" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Delete Block context menu item");
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(del)], size);
        frame(
            &ctx,
            &mut v,
            vec![
                pointer_btn(del, true, egui::Modifiers::NONE),
                pointer_btn(del, false, egui::Modifiers::NONE),
            ],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("G").is_none());
    }

    #[test]
    fn bd_h2_undo_stack_is_bounded_at_max_undo() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 80 120]);",
        );
        let mut v = view_of(&mut e, "m");
        for step in 1..=(MAX_UNDO + 10) {
            let x = 40. + (step as f64) * 8.;
            let d = v.diagram.as_ref().unwrap().clone();
            let plan = bd_edit::plan_move(&d, &[(0, [x, 80., x + 40., 120.])]).unwrap();
            v.queue_edit(plan);
            assert_eq!(drain_edits(&mut e, &mut v), 1);
        }
        assert_eq!(v.undo_stack.len(), MAX_UNDO);
        let mut undone = 0;
        while v.request_undo() {
            assert_eq!(drain_edits(&mut e, &mut v), 1);
            undone += 1;
        }
        assert_eq!(undone, MAX_UNDO);
        assert!(!v.can_undo());
    }

    #[test]
    fn bd_h2_large_diagram_culls_offscreen_blocks_and_ports() {
        let mut code = String::from("new_system('m');");
        for i in 0..200 {
            let col = i % 20;
            let row = i / 20;
            let x = col * 200;
            let y = row * 120;
            code.push_str(&format!(
                "add_block('simulink/Math Operations/Gain','m/G{i}','Position',[{x} {y} {} {}]);",
                x + 60,
                y + 40
            ));
        }
        let mut e = engine(&code);
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        // Zoom in to 100% at the origin so only a small corner of the 20x10 grid is on screen.
        v.fit_pending = false;
        v.camera = bd_canvas::Camera {
            zoom: 1.0,
            offset: Vec2::ZERO,
        };
        frame(&ctx, &mut v, vec![], size);
        assert!(
            v.painted.blocks > 0 && v.painted.blocks < 40,
            "expected viewport culling on 200 blocks, painted {}",
            v.painted.blocks
        );
        assert!(
            v.painted.ports < 80,
            "ports of offscreen blocks must be culled, painted {}",
            v.painted.ports
        );
    }

    #[test]
    fn bd_h2_wheel_zoom_anchors_pointer_and_middle_drag_pans() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[100 100 160 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        let origin = v.canvas_rect.unwrap().min;
        let anchor = v.canvas_rect.unwrap().center() + Vec2::new(60., -40.);
        let before_model = v.camera.to_model(origin, anchor);
        let before_zoom = v.camera.zoom;

        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(anchor),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(0., 4.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        assert!(v.camera.zoom > before_zoom);
        let after_model = v.camera.to_model(origin, anchor);
        assert!(
            (after_model[0] - before_model[0]).abs() < 1e-2
                && (after_model[1] - before_model[1]).abs() < 1e-2,
            "pointer zoom drifted: {before_model:?} -> {after_model:?}"
        );

        // Middle-drag over block C pans the camera without moving C.
        let c_pos = block_center(&v, "C");
        let offset_before = v.camera.offset;
        let mid_btn = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut v, vec![egui::Event::PointerMoved(c_pos)], size);
        frame(&ctx, &mut v, vec![mid_btn(c_pos, true)], size);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(c_pos + Vec2::new(50., 30.))],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![mid_btn(c_pos + Vec2::new(50., 30.), false)],
            size,
        );
        assert!((v.camera.offset - offset_before - Vec2::new(50., 30.)).length() < 1.0);
        assert_eq!(
            drain_edits(&mut e, &mut v),
            0,
            "middle pan does not move blocks"
        );
    }

    #[test]
    fn bd_h2_zoomed_group_drag_and_marquee_use_model_coordinates() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/A','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/B','Position',[160 80 200 120]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[400 80 440 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        v.fit_pending = false;
        v.camera = bd_canvas::Camera {
            zoom: 2.0,
            offset: Vec2::new(20., 20.),
        };
        frame(&ctx, &mut v, vec![], size);
        let origin = v.canvas_rect.unwrap().min;

        // Shift+drag marquee over A and B in zoomed coordinates.
        let p0 = v.camera.to_screen(origin, [20., 60.]);
        let p1 = v.camera.to_screen(origin, [220., 140.]);
        drag(&ctx, &mut v, size, p0, p1, egui::Modifiers::SHIFT);
        let mut sel = v.selected_block_names();
        sel.sort();
        assert_eq!(sel, vec!["A", "B"]);

        // Drag the selected group by (32, 16) model pixels at 2x zoom (= 64, 32 screen px).
        let a_mid = block_center(&v, "A");
        drag(
            &ctx,
            &mut v,
            size,
            a_mid,
            a_mid + Vec2::new(64., 32.),
            egui::Modifiers::NONE,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            d.blocks[d.block_index("A").unwrap()].position,
            [72., 96., 112., 136.]
        );
        assert_eq!(
            d.blocks[d.block_index("B").unwrap()].position,
            [192., 96., 232., 136.]
        );
        assert_eq!(
            d.blocks[d.block_index("S").unwrap()].position,
            [400., 80., 440., 120.]
        );
    }

    #[test]
    fn bd_h2_sum_and_product_multi_port_wiring_and_fanout() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C1','Value','2','Position',[40 40 80 80]); \
             add_block('simulink/Sources/Constant','m/C2','Value','3','Position',[40 120 80 160]); \
             add_block('simulink/Math Operations/Sum','m/S','IconShape','rectangular','Inputs','++','Position',[180 60 220 120]); \
             add_block('simulink/Math Operations/Product','m/P','Inputs','**','Position',[180 160 220 220]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Wire C1/1 -> S/1, C2/1 -> S/2, and fanout C1/1 -> P/1 and C2/1 -> P/2.
        let c1_out = port_screen(&v, "C1", matrust::blocksim::PortKind::Outport, 1);
        let c2_out = port_screen(&v, "C2", matrust::blocksim::PortKind::Outport, 1);
        let s_in1 = port_screen(&v, "S", matrust::blocksim::PortKind::Inport, 1);
        let s_in2 = port_screen(&v, "S", matrust::blocksim::PortKind::Inport, 2);
        let p_in1 = port_screen(&v, "P", matrust::blocksim::PortKind::Inport, 1);
        let p_in2 = port_screen(&v, "P", matrust::blocksim::PortKind::Inport, 2);
        for (src, dst) in [
            (c1_out, s_in1),
            (c2_out, s_in2),
            (c1_out, p_in1),
            (c2_out, p_in2),
        ] {
            drag(&ctx, &mut v, size, src, dst, egui::Modifiers::NONE);
            assert_eq!(drain_edits(&mut e, &mut v), 1);
        }
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(d.lines.len(), 2, "two source signals fanning out");
        for l in &d.lines {
            assert_eq!(l.dsts.len(), 2, "each constant fans out to Sum and Product");
        }
    }

    #[test]
    fn bd_h2_rename_text_edit_keeps_delete_and_undo_out_of_diagram() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 100 80 140]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[160 100 200 140]);",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Move G so undo_stack has 1 entry, then open inline rename with F2.
        let g0 = block_center(&v, "G");
        let g1 = g0 + Vec2::new(32. * v.camera.zoom, 0.);
        drag(&ctx, &mut v, size, g0, g1, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.can_undo());

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::F2, egui::Modifiers::NONE)],
            size,
        );
        assert!(v.renaming());

        // Delete and Ctrl+Z while renaming must NOT delete G or pop diagram undo.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Delete, egui::Modifiers::NONE)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 0);
        assert!(v.can_undo());
        assert_eq!(v.diagram.as_ref().unwrap().blocks.len(), 2);

        // Escape cancels rename with no-op; undo stack stays intact.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        assert!(!v.renaming());
        assert_eq!(drain_edits(&mut e, &mut v), 0);
        assert!(v.can_undo());
    }

    #[test]
    fn bd_h2_model_switch_clears_undo_history() {
        let mut e = engine(
            "new_system('m1'); \
             add_block('simulink/Sources/Constant','m1/C','Position',[40 80 80 120]); \
             new_system('m2'); \
             add_block('simulink/Sources/Constant','m2/C','Position',[40 80 80 120]);",
        );
        let mut v = view_of(&mut e, "m1");
        let d = v.diagram.as_ref().unwrap().clone();
        v.queue_edit(bd_edit::plan_move(&d, &[(0, [80., 80., 120., 120.])]).unwrap());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.can_undo());

        // Switching to m2 clears m1's undo stack so Undo cannot mutate the previous model.
        v.show_model("m2");
        assert!(!v.can_undo());
        assert!(!v.request_undo());
    }

    pub(super) fn find_label_pos(
        ctx: &egui::Context,
        v: &mut BdView,
        size: Vec2,
        label: &str,
    ) -> Option<Pos2> {
        let out = crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        out.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                Some(t.galley.rect.translate(t.pos.to_vec2()).center())
            }
            _ => None,
        })
    }

    #[test]
    fn bd_s5k_double_click_chart_opens_editor() {
        let mut e = engine("new_system('m'); add_block('sflib/Chart','m/C');");
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = egui::vec2(1000., 640.);
        frame(&ctx, &mut v, vec![], size);
        let center = block_center(&v, "C");
        click_pos(&ctx, &mut v, size, center);
        click_pos(&ctx, &mut v, size, center);
        assert!(v.chart_editor.is_some());
        let labels = texts(&ctx, &mut v, size);
        assert!(labels.iter().any(|t| t == "Chart objects"), "{labels:?}");
    }

    pub(super) fn click_pos(ctx: &egui::Context, v: &mut BdView, size: Vec2, pos: Pos2) {
        let ev = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, v, vec![egui::Event::PointerMoved(pos), ev(true)], size);
        frame(
            ctx,
            v,
            vec![egui::Event::PointerMoved(pos), ev(false)],
            size,
        );
    }

    #[test]
    fn bd_fx4_redo_ctrl_y_ctrl_shift_z_and_toolbar_button() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[200 80 240 120]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Toolbar Redo button starts disabled when redo stack is empty.
        assert!(!v.can_redo());
        let redo_pos = find_label_pos(&ctx, &mut v, size, "Redo").expect("Redo button in toolbar");
        click_pos(&ctx, &mut v, size, redo_pos);
        assert_eq!(drain_edits(&mut e, &mut v), 0);

        // 1) Move G, 2) Connect C->G, 3) Delete G.
        let d = v.diagram.clone().unwrap();
        let c = d.block_index("C").unwrap();
        let g = d.block_index("G").unwrap();
        v.queue_edit(bd_edit::plan_move(&d, &[(g, [232., 112., 272., 152.])]).unwrap());
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.clone().unwrap();
        v.queue_edit(
            bd_edit::plan_connect(
                &d,
                PortRef {
                    block: c,
                    port: 1,
                    kind: matrust::blocksim::PortKind::Outport,
                },
                PortRef {
                    block: g,
                    port: 1,
                    kind: matrust::blocksim::PortKind::Inport,
                },
            )
            .unwrap(),
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d = v.diagram.clone().unwrap();
        v.queue_edit(bd_edit::plan_delete(&d, &[g], &[]).unwrap());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("G").is_none());

        // Undo all three edits.
        for _ in 0..3 {
            frame(
                &ctx,
                &mut v,
                vec![key_press(egui::Key::Z, egui::Modifiers::COMMAND)],
                size,
            );
            assert_eq!(drain_edits(&mut e, &mut v), 1);
        }
        assert!(!v.can_undo());
        assert!(v.can_redo());
        let d0 = v.diagram.as_ref().unwrap();
        assert_eq!(
            d0.blocks[d0.block_index("G").unwrap()].position,
            [200., 80., 240., 120.]
        );
        assert!(d0.lines.is_empty());

        // Redo 1 (Move) via Ctrl+Y.
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Y, egui::Modifiers::CTRL)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d1 = v.diagram.as_ref().unwrap();
        assert_eq!(
            d1.blocks[d1.block_index("G").unwrap()].position,
            [232., 112., 272., 152.]
        );
        assert!(d1.lines.is_empty());

        // Redo 2 (Connect) via Ctrl+Shift+Z.
        frame(
            &ctx,
            &mut v,
            vec![key_press(
                egui::Key::Z,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            )],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 1);

        // Redo 3 (Delete) via toolbar Redo button.
        let redo_pos = find_label_pos(&ctx, &mut v, size, "Redo").expect("Redo button");
        click_pos(&ctx, &mut v, size, redo_pos);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("G").is_none());
        assert!(!v.can_redo());
        assert!(v.can_undo());
    }

    #[test]
    fn bd_fx4_redo_cleared_by_new_edit_and_model_switch() {
        let mut e = engine(
            "new_system('m1'); \
             add_block('simulink/Sources/Constant','m1/C','Position',[40 80 80 120]); \
             new_system('m2'); \
             add_block('simulink/Sources/Constant','m2/C','Position',[40 80 80 120]);",
        );
        let mut v = view_of(&mut e, "m1");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Edit -> Undo -> redo available -> new edit clears redo stack.
        let d = v.diagram.clone().unwrap();
        v.queue_edit(bd_edit::plan_move(&d, &[(0, [80., 80., 120., 120.])]).unwrap());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.request_undo());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.can_redo());

        let d = v.diagram.clone().unwrap();
        v.queue_edit(bd_edit::plan_move(&d, &[(0, [40., 120., 80., 160.])]).unwrap());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(!v.can_redo(), "a new edit must clear the redo stack");

        // Undo again -> switch to m2 -> redo stack cleared.
        assert!(v.request_undo());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.can_redo());
        v.show_model("m2");
        assert!(!v.can_redo(), "model switch must clear the redo stack");
        assert!(!v.request_redo());
    }

    fn right_click_pos(ctx: &egui::Context, v: &mut BdView, size: Vec2, pos: Pos2) {
        let ev = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(ctx, v, vec![egui::Event::PointerMoved(pos)], size);
        frame(ctx, v, vec![ev(true), ev(false)], size);
    }

    #[test]
    fn bd_fx4_clipboard_copy_paste_within_model_offset_params_lines_and_undo() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Value','7','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m/G','Gain','5','Position',[160 80 200 120]); \
             add_block('simulink/Sinks/Scope','m/S','Position',[280 80 320 120]); \
             add_line('m','C/1','G/1'); \
             add_line('m','G/1','S/1');",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Select C and G (not S), then Ctrl+C and Ctrl+V.
        let d0 = v.diagram.clone().unwrap();
        v.selected_blocks = vec![
            d0.blocks[d0.block_index("C").unwrap()].handle.to_bits(),
            d0.blocks[d0.block_index("G").unwrap()].handle.to_bits(),
        ];
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::C, egui::Modifiers::CTRL)],
            size,
        );
        assert!(v.has_clipboard());
        assert_eq!(drain_edits(&mut e, &mut v), 0);

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::V, egui::Modifiers::CTRL)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d1 = v.diagram.as_ref().unwrap();
        assert_eq!(d1.blocks.len(), 5, "C1 and G1 added");
        let c1 = d1.block_index("C1").expect("unique name C1");
        let g1 = d1.block_index("G1").expect("unique name G1");
        assert_eq!(d1.blocks[c1].param("Value"), Some("7"));
        assert_eq!(d1.blocks[g1].param("Gain"), Some("5"));
        assert_eq!(d1.blocks[c1].position, [72., 144., 112., 184.]);
        assert_eq!(d1.blocks[g1].position, [192., 144., 232., 184.]);
        assert_eq!(
            d1.lines.len(),
            3,
            "original 2 lines + 1 internal line C1->G1 (no external line to S)"
        );
        assert!(
            d1.lines
                .iter()
                .any(|l| { l.src.block == c1 && l.dsts.iter().any(|dst| dst.block == g1) })
        );
        assert_eq!(
            v.selected_block_names(),
            vec!["C1", "G1"],
            "pasted blocks must be selected"
        );

        // One undo step removes both pasted blocks and their internal line.
        assert!(v.request_undo());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d2 = v.diagram.as_ref().unwrap();
        assert_eq!(d2.blocks.len(), 3);
        assert_eq!(d2.lines.len(), 2);

        // Redo restores the pasted blocks and internal line in one step.
        assert!(v.request_redo());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d3 = v.diagram.as_ref().unwrap();
        assert_eq!(d3.blocks.len(), 5);
        assert_eq!(d3.lines.len(), 3);
    }

    #[test]
    fn bd_fx4_clipboard_cut_cross_model_paste_context_menu_and_focus_guard() {
        let mut e = engine(
            "new_system('m1'); \
             add_block('simulink/Sources/Constant','m1/C','Value','9','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Gain','m1/G','Gain','4','Position',[160 80 200 120]); \
             add_line('m1','C/1','G/1'); \
             new_system('m2');",
        );
        let mut v = view_of(&mut e, "m1");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);

        // Focus guard: while inline rename is active, Ctrl+X / Ctrl+V must not mutate diagram.
        let c_pos = block_center(&v, "C");
        click_pos(&ctx, &mut v, size, c_pos);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::F2, egui::Modifiers::NONE)],
            size,
        );
        assert!(v.renaming());
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::X, egui::Modifiers::CTRL)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 0);
        assert!(!v.has_clipboard());
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Escape, egui::Modifiers::NONE)],
            size,
        );
        assert!(!v.renaming());

        // Select all in m1 and Cut via Ctrl+X (one undoable removal).
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::A, egui::Modifiers::CTRL)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::X, egui::Modifiers::CTRL)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().blocks.is_empty());
        assert!(v.has_clipboard());

        // Undo in m1 restores both cut blocks and their wire.
        assert!(v.request_undo());
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert_eq!(v.diagram.as_ref().unwrap().blocks.len(), 2);
        assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 1);

        // Switch to empty model m2; clipboard persists and empty-canvas context menu Paste pastes into m2.
        v.show_model("m2");
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let empty_pos = v.canvas_rect.unwrap().center();
        right_click_pos(&ctx, &mut v, size, empty_pos);
        let paste_pos = find_label_pos(&ctx, &mut v, size, "Paste").expect("Paste in context menu");
        click_pos(&ctx, &mut v, size, paste_pos);
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d2 = v.diagram.as_ref().unwrap();
        assert_eq!(d2.blocks.len(), 2);
        assert_eq!(d2.lines.len(), 1);
        assert_eq!(
            d2.blocks[d2.block_index("C").unwrap()].param("Value"),
            Some("9")
        );
        assert_eq!(
            d2.blocks[d2.block_index("G").unwrap()].param("Gain"),
            Some("4")
        );

        // Block context-menu Copy + Paste duplicates inside m2.
        let c2_pos = block_center(&v, "C");
        right_click_pos(&ctx, &mut v, size, c2_pos);
        let copy_pos = find_label_pos(&ctx, &mut v, size, "Copy").expect("Copy in block menu");
        click_pos(&ctx, &mut v, size, copy_pos);
        right_click_pos(&ctx, &mut v, size, c2_pos);
        let paste2_pos = find_label_pos(&ctx, &mut v, size, "Paste").expect("Paste in block menu");
        click_pos(&ctx, &mut v, size, paste2_pos);
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        assert!(v.diagram.as_ref().unwrap().block_index("C1").is_some());
    }

    #[test]
    fn bd_fxr_a_15_late_edit_reply_does_not_pollute_switched_model_undo() {
        let mut e = engine(
            "new_system('A'); \
             add_block('simulink/Sources/Constant','A/C','Position',[40 80 80 120]); \
             new_system('B'); \
             add_block('simulink/Sources/Constant','B/C','Position',[40 80 80 120]);",
        );
        let mut v = view_of(&mut e, "A");
        let da = v.diagram.clone().unwrap();
        let c_idx = da.block_index("C").unwrap();
        v.queue_edit(bd_edit::plan_move(&da, &[(c_idx, [96., 80., 136., 120.])]).unwrap());
        let (edit_model, stmts) = v.take_pending_edit().expect("edit in flight for A");
        assert_eq!(edit_model, "A");

        // Switch to B while A's edit is still in flight on the worker.
        v.show_model("B");

        // Now A's edit finishes on the worker and its late reply arrives.
        for s in &stmts {
            e.execute(s).unwrap();
        }
        let snap_a = e.blocksim_snapshot(Some("A"), 0);
        let rev = snap_a.revision;
        v.receive_edit(Ok(snap_a), rev);

        // B's snapshot arrives.
        if let Some((name, since)) = v.take_wanted() {
            v.receive(e.blocksim_snapshot(name.as_deref(), since));
        }
        assert_eq!(v.model.as_deref(), Some("B"));
        assert!(
            !v.can_undo(),
            "late edit reply for A must not pollute B's undo stack"
        );
        assert!(!v.request_undo());
        let a_after = e.blocksim_snapshot(Some("A"), 0).diagram.unwrap();
        assert_eq!(
            a_after.blocks[a_after.block_index("C").unwrap()].position,
            [96., 80., 136., 120.]
        );
    }

    #[test]
    fn bd_u1_m3_n3_block_text_fits_and_wires_avoid_blocks_and_names_without_stray_ticks() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/One','Position',[40 160 80 200]); \
             add_block('simulink/Math Operations/Sum','m/Accel','Position',[140 80 170 120]); \
             add_block('simulink/Continuous/Integrator','m/X2','Position',[240 80 280 120]); \
             add_block('simulink/Continuous/Integrator','m/X1','Position',[340 80 380 120]); \
             add_block('simulink/Continuous/Transfer Fcn','m/Plant','Position',[440 80 480 120]); \
             add_block('simulink/Sources/Pulse Generator','m/Pulse','Position',[40 240 80 280]); \
             add_block('simulink/Discrete/Discrete Transfer Fcn','m/DTF','Position',[140 240 180 280]); \
             add_block('simulink/Sinks/Out1','m/Out','Position',[540 80 570 100]); \
             add_line('m','Accel/1','X2/1'); \
             add_line('m','X2/1','X1/1'); \
             add_line('m','X1/1','Accel/2'); \
             add_line('m','X1/1','Plant/1'); \
             add_line('m','Plant/1','Out/1');",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 640.);
        frame(&ctx, &mut v, vec![], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let d = v.diagram.as_ref().unwrap();
        let canvas = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, "");

        // 1) Every block's body text shape must stay strictly inside its block screen rect.
        let mut checked_bodies = 0usize;
        for &i in &blocks {
            let b = &d.blocks[i];
            let shown = bd_canvas::shown_rect(d, &blocks, i);
            let srect = Rect::from_min_max(
                v.camera
                    .to_screen(canvas.min, [shown.min.x as f64, shown.min.y as f64]),
                v.camera
                    .to_screen(canvas.min, [shown.max.x as f64, shown.max.y as f64]),
            );
            let want = bd_canvas::body_label(b);
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text() == want
                {
                    let tr = t.visual_bounding_rect();
                    if srect.expand(4.0).contains(tr.center()) {
                        checked_bodies += 1;
                        assert!(
                            tr.left() >= srect.left() - 1.0 && tr.right() <= srect.right() + 1.0,
                            "body text '{want}' ({tr:?}) must fit inside block '{}' ({srect:?})",
                            b.name
                        );
                    }
                }
            }
        }
        assert!(
            checked_bodies >= 6,
            "expected body labels checked for blocks, got {checked_bodies}"
        );

        // 2) Straight wires have NO zero-length segments (N3), and feedback wire
        //    X1 -> Accel clears all block bodies and name labels (M3).
        for line in &d.lines {
            let r = bd_canvas::route(d, line).expect("route");
            for &[a, b] in &r.segments {
                assert!(
                    (b - a).length_sq() >= 1e-4,
                    "route must not emit zero-length stray tick segment: [{a:?}, {b:?}]"
                );
                assert!(
                    (a.x - b.x).abs() < 1e-3 || (a.y - b.y).abs() < 1e-3,
                    "route must remain orthogonal: [{a:?}, {b:?}]"
                );
            }
        }
        let x1 = d.block_index("X1").unwrap();
        let accel = d.block_index("Accel").unwrap();
        let fb_line = d
            .lines
            .iter()
            .find(|l| l.src.block == x1 && l.dsts.iter().any(|dst| dst.block == accel))
            .expect("feedback line X1 -> Accel");
        let fb_route = bd_canvas::route(d, fb_line).expect("feedback route");
        for &bi in &[
            d.block_index("Accel").unwrap(),
            d.block_index("X2").unwrap(),
            d.block_index("X1").unwrap(),
        ] {
            let b = &d.blocks[bi];
            let br = bd_canvas::block_rect(b);
            let name_r = bd_canvas::model_name_rect(b, br).expect("name rect");
            for (&[a, c], &dst_idx) in fb_route.segments.iter().zip(&fb_route.segment_dsts) {
                if dst_idx.is_none() {
                    continue;
                }
                // Check interior of the name label rect is never crossed by any wire segment.
                let hit_name = if (a.y - c.y).abs() < 1e-3 {
                    let y = a.y;
                    y > name_r.top() + 0.5
                        && y < name_r.bottom() - 0.5
                        && a.x.max(c.x) > name_r.left() + 0.5
                        && a.x.min(c.x) < name_r.right() - 0.5
                } else {
                    let x = a.x;
                    x > name_r.left() + 0.5
                        && x < name_r.right() - 0.5
                        && a.y.max(c.y) > name_r.top() + 0.5
                        && a.y.min(c.y) < name_r.bottom() - 0.5
                };
                assert!(
                    !hit_name,
                    "feedback wire segment [{a:?}, {c:?}] must not cross '{}' name label {name_r:?}",
                    b.name
                );
            }
        }
    }

    #[test]
    fn bd_u1_m4_s4_s5_error_strip_wraps_cleans_prefix_keeps_close_and_not_in_status() {
        assert_eq!(
            clean_tool_error("Line 1, column 1: Invalid setting 'abc' for parameter 'StopTime'"),
            "Invalid setting 'abc' for parameter 'StopTime'"
        );
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[40 80 100 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let long_err = "Line 1, column 1: The run of 'demo4_van_der_pol' from 0 to 100000 with step 0.001 needs more than 50000000 steps; raise FixedStep or lower StopTime to stay within limits.";
        v.receive_run("m", None, Some(long_err), 1);

        // S4: prefix stripped
        let stored = v.error.as_deref().expect("error stored");
        assert!(
            !stored.starts_with("Line 1, column 1:"),
            "Line 1, column 1 prefix must be stripped: {stored}"
        );
        assert!(stored.starts_with("The run of 'demo4_van_der_pol'"));

        // S5: status line must NOT repeat the error
        assert!(
            !v.status().contains("50000000") && !v.status().contains("Line 1"),
            "status() must not repeat error strip text: {}",
            v.status()
        );
        assert!(v.status().contains("1 block"), "{}", v.status());

        // M4: at narrow 500 px width, error wraps inside viewport and close '×' is visible and clickable
        let ctx = egui::Context::default();
        let size = Vec2::new(500., 600.);
        frame(&ctx, &mut v, vec![], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let mut close_rect = None;
        let mut err_galley_rect = None;
        let mut err_rows = 0usize;
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                let txt = t.galley.text();
                if txt == "\u{d7}" && t.visual_bounding_rect().top() > 400.0 {
                    close_rect = Some(t.visual_bounding_rect());
                } else if txt.contains("50000000") {
                    err_galley_rect = Some(t.visual_bounding_rect());
                    err_rows = t.galley.rows.len();
                }
            }
        }
        let close_r = close_rect.expect("dismiss × must be drawn in error strip");
        let err_r = err_galley_rect.expect("wrapped error text must be drawn");
        assert!(
            err_rows >= 2,
            "long error must wrap into multiple rows at 500 px width, got {err_rows}"
        );
        assert!(
            err_r.right() <= size.x + 1.0,
            "wrapped error text ({err_r:?}) must stay inside 500 px window"
        );
        assert!(
            close_r.right() <= size.x + 1.0 && close_r.left() >= err_r.right() - 2.0,
            "dismiss × ({close_r:?}) must stay visible inside window and not overlap error text ({err_r:?})"
        );

        // Clicking × dismisses the error strip.
        click_pos(&ctx, &mut v, size, close_r.center());
        assert!(v.error.is_none(), "clicking × must dismiss error");
    }

    #[test]
    fn bd_u1_m6_toolbar_wraps_without_overlap_at_500_and_640_width() {
        let mut e = engine(
            "new_system('demo2_mass_spring_damper'); \
             add_block('simulink/Sources/Constant','demo2_mass_spring_damper/C','Position',[40 80 100 120]);",
        );
        let mut v = view_of(&mut e, "demo2_mass_spring_damper");
        let ctx = egui::Context::default();
        let labels = [
            "Library",
            "Logged Signals",
            "Undo",
            "Redo",
            "Save",
            "Save As",
            "Close",
            "Fit",
            "Run",
            "Pause",
            "Stop",
        ];
        for width in [500.0_f32, 640.0] {
            let size = Vec2::new(width, 600.);
            frame(&ctx, &mut v, vec![], size);
            let out = crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| v.ui(ui),
            );
            let canvas_top = v.canvas_rect.expect("canvas_rect").top();
            let mut rects: Vec<(&str, Rect)> = Vec::new();
            for &lbl in &labels {
                let r = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == lbl => {
                            let r = t.visual_bounding_rect();
                            (r.bottom() <= canvas_top + 2.0).then_some(r)
                        }
                        _ => None,
                    })
                    .min_by(|a, b| a.top().total_cmp(&b.top()))
                    .unwrap_or_else(|| panic!("toolbar label '{lbl}' missing at {width} px"));
                assert!(
                    r.left() >= 0.0 && r.right() <= width + 1.0,
                    "at {width} px toolbar label '{lbl}' ({r:?}) overflows viewport"
                );
                rects.push((lbl, r));
            }
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    let (la, ra) = rects[i];
                    let (lb, rb) = rects[j];
                    assert!(
                        !ra.intersects(rb),
                        "at {width} px toolbar controls '{la}' ({ra:?}) and '{lb}' ({rb:?}) overlap"
                    );
                }
            }
        }
    }

    #[test]
    fn bd_u1_s8_paste_offset_clears_original_block_and_name() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/Constant','Position',[80 80 144 120]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        let d0 = v.diagram.clone().unwrap();
        let orig_idx = d0.block_index("Constant").unwrap();
        let orig_rect = bd_canvas::block_rect(&d0.blocks[orig_idx]);
        let orig_name_rect = bd_canvas::model_name_rect(&d0.blocks[orig_idx], orig_rect)
            .expect("original block name rect");
        v.selected_blocks = vec![d0.blocks[orig_idx].handle.to_bits()];

        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::C, egui::Modifiers::CTRL)],
            size,
        );
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::V, egui::Modifiers::CTRL)],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);

        let d1 = v.diagram.as_ref().unwrap();
        let pasted_idx = d1.block_index("Constant1").expect("Constant1 pasted");
        let pasted_rect = bd_canvas::block_rect(&d1.blocks[pasted_idx]);
        assert!(
            !pasted_rect.intersects(orig_rect),
            "pasted block {pasted_rect:?} must not overlap original block {orig_rect:?}"
        );
        assert!(
            !pasted_rect.intersects(orig_name_rect),
            "pasted block {pasted_rect:?} must not cover original name label {orig_name_rect:?}"
        );
    }

    #[test]
    fn bd_u2_s3_run_error_highlights_named_blocks_and_shows_algloop_warning() {
        let mut e = engine(
            "new_system('loop1'); \
             add_block('simulink/Sources/Constant','loop1/C','Value','1','Position',[40 80 100 120]); \
             add_block('simulink/Math Operations/Sum','loop1/S','Inputs','|++','Position',[160 80 220 120]); \
             add_block('simulink/Math Operations/Gain','loop1/G','Gain','1','Position',[280 80 340 120]); \
             add_block('simulink/Sinks/Out1','loop1/Out','Position',[400 80 440 120]); \
             add_line('loop1','C/1','S/1'); \
             add_line('loop1','S/1','G/1'); \
             add_line('loop1','G/1','S/2'); \
             add_line('loop1','G/1','Out/1'); \
             set_param('loop1','StopTime','1');",
        );
        let mut v = view_of(&mut e, "loop1");
        let ctx = egui::Context::default();
        let size = Vec2::new(1000., 700.);

        // Run the singular algebraic-loop model directly and feed error + warning into BdView.
        let res = e.execute("set_param('loop1','SimulationCommand','start');");
        let err = res.expect_err("singular algebraic loop must error");
        let warnings: Vec<String> = e
            .failed_output
            .output
            .iter()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix("Warning:")
                    .map(|s| s.trim().to_string())
            })
            .collect();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("contains 1 algebraic loop")),
            "expected algebraic loop warning in failed_output: {warnings:?}"
        );
        let rev = e.blocksim_snapshot(None, 0).revision;
        v.receive_run_finished(
            crate::bd_run::RunFinished {
                model: "loop1".into(),
                live: None,
                logs: None,
                warnings,
                error: Some(err.clone()),
                stopped: false,
            },
            Some(&err),
            rev,
        );

        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        assert_eq!(
            v.painted.error_blocks, 2,
            "both blocks named in the algebraic-loop error (loop1/S and loop1/G) must highlight"
        );
        let p = tokens::palette(&ctx);
        let has_red_block_stroke = out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => r.stroke.color == p.error && r.stroke.width >= 1.5,
            _ => false,
        });
        assert!(
            has_red_block_stroke,
            "error blocks must be outlined in error red"
        );
        let rendered: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            rendered
                .iter()
                .any(|t| t.contains("contains 1 algebraic loop")),
            "algebraic-loop warning must render in the tool warning strip: {rendered:?}"
        );
        assert!(
            v.status().contains("algebraic loop warning"),
            "tool status must reflect the algebraic-loop warning: {}",
            v.status()
        );
    }

    #[test]
    fn bd_u2_s7_ctrl_c_writes_clipboard_marker_and_ctrl_v_pastes() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[80 80 144 120]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        let d0 = v.diagram.clone().unwrap();
        let c_idx = d0.block_index("C").unwrap();
        v.selected_blocks = vec![d0.blocks[c_idx].handle.to_bits()];

        // Ctrl+C must emit OutputCommand::CopyText with our marker so egui-winit sees non-empty clipboard text.
        let copy_out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events: vec![key_press(egui::Key::C, egui::Modifiers::CTRL)],
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let copied_marker = copy_out.platform_output.commands.iter().any(|cmd| {
            matches!(
                cmd,
                egui::OutputCommand::CopyText(txt) if txt == BD_CLIPBOARD_MARKER
            )
        });
        assert!(
            copied_marker,
            "Ctrl+C must write non-empty clipboard marker to OS clipboard: {:?}",
            copy_out.platform_output.commands
        );

        // Simulating egui-winit sending Event::Paste(marker) on Ctrl+V pastes the block.
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::Paste(BD_CLIPBOARD_MARKER.to_string())],
            size,
        );
        assert_eq!(drain_edits(&mut e, &mut v), 1);
        let d1 = v.diagram.as_ref().unwrap();
        assert!(d1.block_index("C1").is_some(), "pasted block C1 must exist");
    }

    #[test]
    fn bd_u2_s10_paused_edit_shows_hint_and_undo_cancels_queued_edit() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[80 80 144 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let live = e.blocksim_live("m").unwrap();
        live.set_status(matrust::blocksim::live::Status::Paused);
        v.attach_live("m", live);

        let ctx = egui::Context::default();
        let size = Vec2::new(1000., 700.);
        let paused_texts = texts(&ctx, &mut v, size);
        assert!(
            paused_texts
                .iter()
                .any(|t| t.contains("edits apply after the run")),
            "paused state must show 'edits apply after the run' hint: {paused_texts:?}"
        );

        // Queue a move edit while paused -> hint updates and Undo becomes enabled.
        let d = v.diagram.clone().unwrap();
        let c_idx = d.block_index("C").unwrap();
        v.queue_edit(bd_edit::plan_move(&d, &[(c_idx, [160., 80., 224., 120.])]).unwrap());
        assert_eq!(v.queued_edit_count(), 1);
        assert!(
            v.can_undo(),
            "Undo must be usable for queued edits while paused"
        );

        let queued_texts = texts(&ctx, &mut v, size);
        assert!(
            queued_texts
                .iter()
                .any(|t| t.contains("1 edit queued") && t.contains("edits apply after the run")),
            "queued edit hint must render while paused: {queued_texts:?}"
        );

        // Undo cancels the queued edit immediately without touching the worker.
        assert!(v.request_undo());
        assert_eq!(v.queued_edit_count(), 0);
        assert!(v.take_pending_edit().is_none());
        assert!(!v.can_undo());
    }

    #[test]
    fn n10_queued_move_is_drawn_where_it_was_dropped() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/C','Position',[80 80 144 120]);",
        );
        let mut v = view_of(&mut e, "m");
        let live = e.blocksim_live("m").unwrap();
        live.set_status(matrust::blocksim::live::Status::Paused);
        v.attach_live("m", live);
        let ctx = egui::Context::default();
        let size = Vec2::new(1000., 700.);
        let d = v.diagram.clone().unwrap();
        let c = d.block_index("C").unwrap();
        let moves = [(c, [160., 80., 224., 120.])];
        v.queue_move(&d, bd_edit::plan_move(&d, &moves).unwrap(), &moves);
        texts(&ctx, &mut v, size);
        let mut shown = v.diagram.clone().unwrap();
        assert_eq!(
            shown.blocks[c].position,
            [80., 80., 144., 120.],
            "model copy untouched"
        );
        let old = v.preview_queued_moves(&mut shown);
        assert_eq!(
            shown.blocks[c].position,
            [160., 80., 224., 120.],
            "drawn at the drop"
        );
        BdView::restore_positions(&mut shown, old);
        assert_eq!(shown.blocks[c].position, [80., 80., 144., 120.]);
        assert!(v.request_undo());
        let mut shown = v.diagram.clone().unwrap();
        assert!(
            v.preview_queued_moves(&mut shown).is_empty(),
            "Undo drops the preview"
        );
    }

    #[test]
    fn bd_u2_s12_unpositioned_model_gets_layered_left_to_right_layout() {
        // Demo 5 has 6 blocks all created without Position (every block starts at [100 100 130 130]).
        let (_, model5, script5) = demo_build_script(4).expect("demo5");
        let mut e5 = engine(&script5);
        let v5 = view_of(&mut e5, model5);
        let d5 = v5.diagram.as_ref().unwrap();
        let blocks5 = bd_canvas::system_blocks(d5, "");
        let rects5 = bd_canvas::layout_rects(d5, &blocks5);
        assert_eq!(rects5.len(), 6);
        for a in 0..rects5.len() {
            for b in (a + 1)..rects5.len() {
                assert!(
                    !rects5[a].intersects(rects5[b]),
                    "auto-laid-out demo5 blocks {} ({:?}) and {} ({:?}) must not overlap",
                    d5.blocks[blocks5[a]].name,
                    rects5[a],
                    d5.blocks[blocks5[b]].name,
                    rects5[b]
                );
            }
        }
        let rect_of_name = |d: &Diagram, blocks: &[usize], rects: &[Rect], name: &str| {
            let bi = d
                .block_index(name)
                .unwrap_or_else(|| panic!("missing {name}"));
            let local = blocks.iter().position(|&i| i == bi).unwrap();
            rects[local]
        };
        let r_sine = rect_of_name(d5, &blocks5, &rects5, "Sine");
        let r_fast = rect_of_name(d5, &blocks5, &rects5, "Fast filter");
        let r_rt = rect_of_name(d5, &blocks5, &rects5, "RT");
        let r_slow = rect_of_name(d5, &blocks5, &rects5, "Slow filter");
        let r_y = rect_of_name(d5, &blocks5, &rects5, "y");
        assert!(r_sine.right() < r_fast.left());
        assert!(r_fast.right() < r_rt.left());
        assert!(r_rt.right() < r_slow.left());
        assert!(r_slow.right() < r_y.left());

        // Demo 6 root also has no positions -> strictly non-overlapping left-to-right layers.
        let (_, model6, script6) = demo_build_script(5).expect("demo6");
        let mut e6 = engine(&script6);
        let v6 = view_of(&mut e6, model6);
        let d6 = v6.diagram.as_ref().unwrap();
        let blocks6 = bd_canvas::system_blocks(d6, "");
        let rects6 = bd_canvas::layout_rects(d6, &blocks6);
        for a in 0..rects6.len() {
            for b in (a + 1)..rects6.len() {
                assert!(
                    !rects6[a].intersects(rects6[b]),
                    "auto-laid-out demo6 blocks must not overlap"
                );
            }
        }
        let r_rate = rect_of_name(d6, &blocks6, &rects6, "Rate");
        let r_sub = rect_of_name(d6, &blocks6, &rects6, "Sub");
        let r_out = rect_of_name(d6, &blocks6, &rects6, "y");
        assert!(r_rate.right() < r_sub.left());
        assert!(r_sub.right() < r_out.left());
    }

    #[test]
    fn bd_u2_s15_port_hover_enlarges_highlights_and_sets_crosshair() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/G','Position',[120 100 184 140]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);
        frame(&ctx, &mut v, vec![], size);
        let canvas = v.canvas_rect.expect("canvas_rect");
        let d = v.diagram.clone().unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let g = d.block_index("G").unwrap();
        let out_port = bd_canvas::port_screen_pos(
            canvas.min,
            &v.camera,
            &d,
            &blocks,
            PortRef {
                block: g,
                port: 1,
                kind: matrust::blocksim::diagram::PortKind::Outport,
            },
        )
        .expect("outport pos");

        // Hover directly over output port -> enlarges/highlights port and sets Crosshair cursor.
        let out_hover = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events: vec![egui::Event::PointerMoved(out_port)],
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        assert_eq!(
            v.painted.hovered_ports, 1,
            "hovered output port must highlight"
        );
        assert_eq!(
            out_hover.platform_output.cursor_icon,
            egui::CursorIcon::Crosshair,
            "hovering a port must set Crosshair cursor"
        );

        // Hover empty space far from ports -> no port highlighted and cursor returns to Default.
        let away = canvas.min + Vec2::new(16.0, 16.0);
        let out_away = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events: vec![egui::Event::PointerMoved(away)],
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        assert_eq!(v.painted.hovered_ports, 0);
        assert_ne!(
            out_away.platform_output.cursor_icon,
            egui::CursorIcon::Crosshair
        );
    }

    #[test]
    fn bd_u2_n1_block_body_shows_short_key_values() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/InvMass','Gain','1/mass','Position',[40 80 110 120]); \
             add_block('simulink/Math Operations/Gain','m/LongGain','Gain','very_long_expression_name_123','Position',[140 80 210 120]); \
             add_block('simulink/Sources/Constant','m/Grav','Value','-g','Position',[240 80 300 120]); \
             add_block('simulink/Sources/In1','m/InA','Position',[340 80 390 120]); \
             add_block('simulink/Sinks/Out1','m/OutA','Position',[420 80 470 120]); \
             add_block('simulink/Sinks/Out1','m/OutB','Position',[500 80 550 120]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("InvMass").unwrap()]),
            "1/mass"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("LongGain").unwrap()]),
            "very_long_expression_name_123"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("Grav").unwrap()]),
            "-g"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("InA").unwrap()]),
            "1"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("OutA").unwrap()]),
            "1"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("OutB").unwrap()]),
            "2"
        );

        let ctx = egui::Context::default();
        let rendered = texts(&ctx, &mut v, Vec2::new(1000., 600.));
        assert!(rendered.iter().any(|t| t == "1/mass"), "{rendered:?}");
        assert!(rendered.iter().any(|t| t == "-g"), "{rendered:?}");
        assert!(rendered.iter().any(|t| t == "2"), "{rendered:?}");
    }

    #[test]
    fn bd_u2_n6_breadcrumb_link_has_hover_state() {
        let mut e = engine(SUB);
        let mut v = view_of(&mut e, "m");
        let sub = v.diagram.as_ref().unwrap().block_index("Sub").unwrap();
        assert!(v.enter(sub));
        assert_eq!(v.crumbs(), vec!["m", "Sub"]);

        let ctx = egui::Context::default();
        let size = Vec2::new(1000., 600.);
        let out0 = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let parent_pos = out0
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "m" => {
                    Some(s.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("parent breadcrumb 'm' rendered");

        // Hover over parent breadcrumb 'm' -> pointing hand cursor + accent_soft pill fill.
        let out_hover = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events: vec![egui::Event::PointerMoved(parent_pos)],
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        assert_eq!(
            out_hover.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand,
            "hovered breadcrumb link must show pointing-hand cursor"
        );
        let p = tokens::palette(&ctx);
        let has_hover_fill = out_hover.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => r.fill == p.accent_soft && r.rect.contains(parent_pos),
            _ => false,
        });
        assert!(
            has_hover_fill,
            "hovered breadcrumb link must render hover background fill"
        );

        // Clicking the parent breadcrumb navigates back up to root.
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerButton {
                    pos: parent_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: parent_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        assert_eq!(v.crumbs(), vec!["m"]);
    }

    #[test]
    fn bd_u2_n8_resize_refits_until_user_pans_or_zooms() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/A','Position',[40 100 100 140]); \
             add_block('simulink/Sinks/Scope','m/B','Position',[900 100 960 140]); \
             add_line('m','A/1','B/1');",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();

        // Initial fit at 1280x800.
        frame(&ctx, &mut v, vec![], Vec2::new(1280., 800.));
        let zoom_wide = v.camera.zoom;

        // Resize to narrow 600x500 without user pan/zoom -> automatically refits (zoom shrinks).
        frame(&ctx, &mut v, vec![], Vec2::new(600., 500.));
        let zoom_narrow = v.camera.zoom;
        assert!(
            zoom_narrow < zoom_wide * 0.75,
            "resizing narrower must auto-refit zoom ({zoom_wide} -> {zoom_narrow})"
        );
        let canvas_narrow = v.canvas_rect.unwrap();
        let b_right_screen = v.camera.to_screen(canvas_narrow.min, [960.0, 120.0]).x;
        assert!(
            b_right_screen <= canvas_narrow.right(),
            "rightmost block must stay on screen after resize refit ({b_right_screen} <= {})",
            canvas_narrow.right()
        );

        // Once the user manually zooms, subsequent window resizes must NOT override the camera.
        let center = canvas_narrow.center();
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: Vec2::new(0., 3.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            Vec2::new(600., 500.),
        );
        let user_cam = v.camera;
        assert!(v.user_transformed);
        frame(&ctx, &mut v, vec![], Vec2::new(1200., 700.));
        assert_eq!(
            v.camera, user_cam,
            "window resize must not override camera after user zoomed"
        );
    }

    #[test]
    fn n5_error_and_warning_strips_do_not_move_the_canvas() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/A','Position',[40 100 100 140]); \
             add_block('simulink/Sinks/Scope','m/B','Position',[300 100 360 140]); \
             add_line('m','A/1','B/1');",
        );
        let mut v = view_of(&mut e, "m");
        let ctx = egui::Context::default();
        let size = Vec2::new(1024., 700.);
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        let (rect, cam) = (v.canvas_rect.unwrap(), v.camera);
        v.error = Some("Simulation failed: something went wrong".into());
        v.run_warnings = vec!["Algebraic loop".into()];
        frame(&ctx, &mut v, vec![], size);
        frame(&ctx, &mut v, vec![], size);
        assert_eq!(
            v.canvas_rect.unwrap(),
            rect,
            "strips must not resize the canvas"
        );
        assert_eq!(v.camera, cam, "strips must not refit the zoom");
    }

    fn seg_collinear_overlap(a1: Pos2, b1: Pos2, a2: Pos2, b2: Pos2) -> bool {
        let h1 = (a1.y - b1.y).abs() <= 1e-3;
        let h2 = (a2.y - b2.y).abs() <= 1e-3;
        let v1 = (a1.x - b1.x).abs() <= 1e-3;
        let v2 = (a2.x - b2.x).abs() <= 1e-3;
        if h1 && h2 && (a1.y - a2.y).abs() < 0.5 {
            let overlap = a1.x.max(b1.x).min(a2.x.max(b2.x)) - a1.x.min(b1.x).max(a2.x.min(b2.x));
            return overlap > 0.5;
        }
        if v1 && v2 && (a1.x - a2.x).abs() < 0.5 {
            let overlap = a1.y.max(b1.y).min(a2.y.max(b2.y)) - a1.y.min(b1.y).max(a2.y.min(b2.y));
            return overlap > 0.5;
        }
        false
    }

    fn point_seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
        let ab = b - a;
        let len_sq = ab.length_sq();
        if len_sq <= 1e-6 {
            return (p - a).length();
        }
        let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
        (p - (a + ab * t)).length()
    }

    #[test]
    fn bd_u3_m1_demo2_and_demo4_wires_no_overlap_and_clear_dots() {
        for demo_idx in [1usize, 3usize] {
            let (title, model, script) = demo_build_script(demo_idx).unwrap();
            let mut e = engine(&script);
            let d = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
            let routed = bd_canvas::route_all(&d, "");
            assert!(
                routed.len() >= 6,
                "{title}: expected multiple routed nets, got {}",
                routed.len()
            );

            // No two different nets share a collinear overlapping segment, and no wire
            // passes through another net's branch junction dot.
            for (i, (li, ri)) in routed.iter().enumerate() {
                for &[a, b] in &ri.segments {
                    assert!(
                        (a.x - b.x).abs() < 1e-3 || (a.y - b.y).abs() < 1e-3,
                        "{title}: line {li} segment not orthogonal: [{a:?}, {b:?}]"
                    );
                }
                for (lj, rj) in &routed[i + 1..] {
                    assert_ne!(
                        d.lines[*li].src, d.lines[*lj].src,
                        "{title}: distinct lines must have distinct sources"
                    );
                    for &[a1, b1] in &ri.segments {
                        for &[a2, b2] in &rj.segments {
                            assert!(
                                !seg_collinear_overlap(a1, b1, a2, b2),
                                "{title}: nets {li} and {lj} share collinear overlapping segment: [{a1:?}, {b1:?}] vs [{a2:?}, {b2:?}]"
                            );
                        }
                    }
                    if let Some(dot) = ri.branch {
                        for &[a2, b2] in &rj.segments {
                            let dist = point_seg_dist(dot, a2, b2);
                            assert!(
                                dist >= 3.5,
                                "{title}: net {lj} segment [{a2:?}, {b2:?}] passes through net {li} dot {dot:?} (dist={dist})"
                            );
                        }
                    }
                    if let Some(dot) = rj.branch {
                        for &[a1, b1] in &ri.segments {
                            let dist = point_seg_dist(dot, a1, b1);
                            assert!(
                                dist >= 3.5,
                                "{title}: net {li} segment [{a1:?}, {b1:?}] passes through net {lj} dot {dot:?} (dist={dist})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bd_u3_s1_block_glyphs_sum_enum_model_and_min_font_size() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Sum','m/S1','Inputs','+-','Position',[40 40 60 80]); \
             add_block('simulink/Math Operations/Sum','m/S2','Inputs','+--','Position',[80 40 110 80]); \
             add_block('simulink/Math Operations/Sum','m/S3','Inputs','2','Position',[130 40 155 80]); \
             add_block('simulink/Sources/Enumerated Constant','m/EC','OutDataTypeStr','Enum: TrafficLight','Value','TrafficLight.Green','Position',[180 40 250 80]); \
             add_block('simulink/Ports & Subsystems/Model','m/MR','ModelName','plant.slx','Position',[280 40 360 80]); \
             add_block('simulink/Math Operations/Gain','m/G','Gain','1/mass','Position',[40 120 75 150]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let d = v.diagram.as_ref().unwrap();
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("S1").unwrap()]),
            "+-"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("S2").unwrap()]),
            "+--"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("S3").unwrap()]),
            "+"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("EC").unwrap()]),
            "Green"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[d.block_index("MR").unwrap()]),
            "plant"
        );
        assert!(
            bd_canvas::body_font_min(1.0) >= tokens::CAPTION,
            "minimum body font size at 100% zoom must be >= CAPTION ({}), got {}",
            tokens::CAPTION,
            bd_canvas::body_font_min(1.0)
        );

        let ctx = egui::Context::default();
        let size = Vec2::new(800., 500.);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let rendered: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            rendered.iter().any(|t| t == "+-"),
            "Sum signs missing: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|t| t == "Green"),
            "Enum value missing: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|t| t == "plant"),
            "Model name missing: {rendered:?}"
        );

        // Hover over narrow Gain block -> tooltip exposes full expression.
        let canvas = v.canvas_rect.unwrap();
        let d = v.diagram.as_ref().unwrap();
        let g = d.block_index("G").unwrap();
        let blocks = bd_canvas::system_blocks(d, "");
        let g_center = bd_canvas::shown_rect(d, &blocks, g).center();
        let g_screen = v
            .camera
            .to_screen(canvas.min, [g_center.x as f64, g_center.y as f64]);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(g_screen)],
            size,
        );
        assert!(
            v.last_hover_tooltip
                .as_deref()
                .is_some_and(|t| t.contains("1/mass")),
            "hovering Gain must show full value tooltip, got {:?}",
            v.last_hover_tooltip
        );
    }

    #[test]
    fn bd_u3_s4_variant_subsystem_dialog_canvas_and_dimming() {
        let mut e = engine(
            "new_system('vmod'); \
             add_block('simulink/Ports & Subsystems/Variant Subsystem','vmod/VS','Position',[100 80 180 130]); \
             add_block('simulink/Ports & Subsystems/Subsystem','vmod/VS/Choice1','Position',[100 140 160 180]); \
             set_param('vmod/VS/Choice1','VariantControl','MODE == 1'); \
             add_block('simulink/Ports & Subsystems/Subsystem','vmod/VS/Choice2','Position',[100 220 160 260]); \
             set_param('vmod/VS/Choice2','VariantControl','MODE == 2');",
        );
        let mut v = view_of(&mut e, "vmod");
        v.library.open = false;
        v.base_vars.insert(
            "MODE".into(),
            matrust::Array::Numeric(matrust::Matrix::scalar(1.0)),
        );
        let d = v.diagram.clone().unwrap();
        let vs_idx = d.block_index("VS").unwrap();

        // Canvas body label on Variant Subsystem shows the active choice.
        assert_eq!(
            bd_canvas::body_label_in(&d, vs_idx, Some(&v.base_vars)),
            "Choice1"
        );

        // Dialog lists choices with conditions and marks Choice1 Active, Choice2 Inactive,
        // and LabelModeActiveChoice is a Choice dropdown.
        v.params.open(&d, vs_idx);
        let label_field = v
            .params
            .fields()
            .iter()
            .find(|f| f.name == "LabelModeActiveChoice")
            .unwrap();
        assert!(matches!(
            label_field.kind,
            crate::bd_params::FieldKind::Choice(_)
        ));
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 700.);
        frame(&ctx, &mut v, vec![], size);
        let out_dlg = texts(&ctx, &mut v, size);
        assert!(out_dlg.iter().any(|t| t == "Choice1"), "{out_dlg:?}");
        assert!(out_dlg.iter().any(|t| t == "MODE == 1"), "{out_dlg:?}");
        assert!(out_dlg.iter().any(|t| t == "Choice2"), "{out_dlg:?}");
        assert!(out_dlg.iter().any(|t| t == "MODE == 2"), "{out_dlg:?}");
        assert!(out_dlg.iter().any(|t| t == "Active"), "{out_dlg:?}");
        assert!(out_dlg.iter().any(|t| t == "Inactive"), "{out_dlg:?}");
        v.params.close();

        // Entering VS draws the inactive Choice2 dimmed.
        assert!(v.enter(vs_idx));
        frame(&ctx, &mut v, vec![], size);
        let inactive = bd_canvas::inactive_variant_blocks(&d, &v.parent(), &v.base_vars);
        assert_eq!(inactive.len(), 1);
        assert_eq!(d.blocks[inactive[0]].name, "Choice2");
        assert_eq!(v.painted.dimmed_blocks, 1);
    }

    #[test]
    fn bd_u3_s5_model_block_open_model_dialog_and_mod_dclick() {
        let mut e = engine(
            "new_system('plant'); \
             add_block('simulink/Sources/In1','plant/u','Position',[40 40 70 60]); \
             add_block('simulink/Sinks/Out1','plant/y','Position',[140 40 170 60]); \
             add_line('plant','u/1','y/1'); \
             new_system('top'); \
             add_block('simulink/Ports & Subsystems/Model','top/PlantRef','ModelName','plant','Position',[100 80 180 120]);",
        );
        let mut v = view_of(&mut e, "top");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 650.);
        frame(&ctx, &mut v, vec![], size);

        // 1) "Open model" button inside the Model block parameters dialog switches to 'plant'.
        let d = v.diagram.clone().unwrap();
        let ref_idx = d.block_index("PlantRef").unwrap();
        v.params.open(&d, ref_idx);
        frame(&ctx, &mut v, vec![], size);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let btn_pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Open model" => {
                    Some(s.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Open model button in ModelReference dialog");
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(btn_pos),
                egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: btn_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        assert_eq!(v.model.as_deref(), Some("plant"));

        // 2) Ctrl+double-click on ModelReference opens 'plant'.
        let ctx2 = egui::Context::default();
        v.show_model("top");
        let (name, since) = v.take_wanted().unwrap();
        v.receive(e.blocksim_snapshot(name.as_deref(), since));
        frame(&ctx2, &mut v, vec![], size);
        let canvas = v.canvas_rect.unwrap();
        let d = v.diagram.as_ref().unwrap();
        let blocks = bd_canvas::system_blocks(d, "");
        let c = bd_canvas::shown_rect(d, &blocks, d.block_index("PlantRef").unwrap()).center();
        let pos = v.camera.to_screen(canvas.min, [c.x as f64, c.y as f64]);
        let click_ctrl = |p: Pos2| {
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::CTRL,
                },
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::CTRL,
                },
            ]
        };
        frame(&ctx2, &mut v, click_ctrl(pos), size);
        frame(&ctx2, &mut v, click_ctrl(pos), size);
        assert_eq!(v.model.as_deref(), Some("plant"));
    }

    #[test]
    fn bd_u3_s6_masked_subsystem_dclick_dialog_header_and_look_under_mask() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Affine','Position',[100 80 180 130]); \
             set_param('m/Affine','Mask','on','MaskType','AffineBlock','MaskVariables','k=@1;','MaskValueString','3','MaskPromptString','Parameter k');",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 650.);
        frame(&ctx, &mut v, vec![], size);

        // Body label shows MaskType "AffineBlock".
        let d = v.diagram.as_ref().unwrap();
        let idx = d.block_index("Affine").unwrap();
        assert_eq!(bd_canvas::type_label(&d.blocks[idx]), "AffineBlock");
        assert_eq!(bd_canvas::body_label(&d.blocks[idx]), "AffineBlock");

        // Double-clicking Affine opens the mask dialog (NOT looking under mask),
        // and the dialog header shows "AffineBlock".
        let canvas = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(d, "");
        let c = bd_canvas::shown_rect(d, &blocks, idx).center();
        let pos = v.camera.to_screen(canvas.min, [c.x as f64, c.y as f64]);
        let click = |p: Pos2| {
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(&ctx, &mut v, click(pos), size);
        frame(&ctx, &mut v, click(pos), size);
        assert!(
            v.path.is_empty(),
            "double-click on masked subsystem must not look under mask"
        );
        assert!(
            v.params.is_open(),
            "double-click on masked subsystem must open mask dialog"
        );
        let dlg_texts = texts(&ctx, &mut v, size);
        assert!(
            dlg_texts.iter().any(|t| t == "AffineBlock"),
            "mask dialog header must show MaskType: {dlg_texts:?}"
        );
        assert!(
            dlg_texts.iter().any(|t| t == "Parameter k"),
            "mask dialog must show mask prompt: {dlg_texts:?}"
        );
        v.params.close();

        // Right-clicking Affine offers "Look under mask" and clicking it enters Affine.
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        let out_menu = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let look_pos = out_menu
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Look under mask" => {
                    Some(s.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Look under mask context menu item");
        frame(&ctx, &mut v, click(look_pos), size);
        assert_eq!(v.crumbs(), vec!["m", "Affine"]);
    }

    #[test]
    fn bd_u3_s7_toolbar_model_switcher_new_and_examples_when_open() {
        let mut e = engine(
            "new_system('m1'); add_block('simulink/Sources/Constant','m1/C'); \
             new_system('m2'); add_block('simulink/Math Operations/Gain','m2/G');",
        );
        let mut v = view_of(&mut e, "m1");
        let ctx = egui::Context::default();
        let size = Vec2::new(960., 600.);
        let rendered = texts(&ctx, &mut v, size);
        assert!(rendered.iter().any(|t| t == "New model"), "{rendered:?}");
        assert!(rendered.iter().any(|t| t == "Examples"), "{rendered:?}");
        assert!(rendered.iter().any(|t| t == "m1"), "{rendered:?}");

        // Clicking "New model" sets pending_new_model.
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let new_pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "New model" => {
                    Some(s.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("New model button in open-model toolbar");
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(new_pos),
                egui::Event::PointerButton {
                    pos: new_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: new_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        assert!(v.take_pending_new_model());

        // Clicking the model switcher dropdown exposes loaded model m2.
        let sw_pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "m1" => {
                    Some(s.shape.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("model switcher for m1");
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(sw_pos),
                egui::Event::PointerButton {
                    pos: sw_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: sw_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        let popup_texts = texts(&ctx, &mut v, size);
        assert!(
            popup_texts.iter().any(|t| t.starts_with("m2")),
            "model switcher popup must list m2: {popup_texts:?}"
        );
    }

    #[test]
    fn bd_u3_n1_breadcrumb_gets_full_width_at_800px() {
        let (_, model, script) = demo_build_script(1).unwrap();
        let mut e = engine(&script);
        let mut v = view_of(&mut e, model);
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 600.);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let texts_800: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        // Previously truncated to "demo2_mass_sp…" at 800 px because right_w was overestimated;
        // with exact width calculation, the full model name fits without truncation.
        assert!(
            texts_800.iter().any(|t| t == "demo2_mass_spring_damper"),
            "full demo2 model name must fit at 800 px without premature truncation: {texts_800:?}"
        );
    }

    #[test]
    fn bd_u3_n3_warning_blocks_outlined_in_amber() {
        let mut e = engine(
            "new_system('loop1'); \
             add_block('simulink/Sources/Constant','loop1/C','Position',[40 80 80 120]); \
             add_block('simulink/Math Operations/Sum','loop1/S','Inputs','++','Position',[140 80 180 120]); \
             add_block('simulink/Math Operations/Gain','loop1/G','Gain','0.5','Position',[240 80 280 120]); \
             add_line('loop1','C/1','S/1'); \
             add_line('loop1','S/1','G/1'); \
             add_line('loop1','G/1','S/2');",
        );
        let mut v = view_of(&mut e, "loop1");
        v.library.open = false;
        v.run_warnings.push(
            "Block diagram 'loop1' contains 1 algebraic loop(s). Found algebraic loop containing: 'loop1/S' (algebraic variable) and 'loop1/G'.".into(),
        );
        let ctx = egui::Context::default();
        let p = tokens::palette(&ctx);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 500.))),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        assert_eq!(
            v.painted.warning_blocks, 2,
            "S and G must be outlined as warning blocks"
        );
        let amber_rects = out
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == p.warning))
            .count();
        assert!(
            amber_rects >= 2,
            "expected amber warning outlines, got {amber_rects}"
        );
    }

    #[test]
    fn bd_u3_n8_n11_wire_context_highlight_and_enable_port_on_top() {
        // N11: Enabled Subsystem Enable port sits on the top edge pointing down.
        let (_, model, script) = demo_build_script(5).unwrap();
        let mut e = engine(&script);
        let d = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
        let sub_idx = d.block_index("Sub").unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let r = bd_canvas::shown_rect(&d, &blocks, sub_idx);
        let (in1_pos, in1_dir) =
            bd_canvas::port_geom_in(&d, sub_idx, r, matrust::blocksim::PortKind::Inport, 1);
        let (en_pos, en_dir) =
            bd_canvas::port_geom_in(&d, sub_idx, r, matrust::blocksim::PortKind::Inport, 2);
        assert!((in1_pos.x - r.left()).abs() < 1e-3);
        assert_eq!(in1_dir, bd_canvas::PortDir::Right);
        assert!(
            (en_pos.y - r.top()).abs() < 1e-3,
            "Enable port must sit on top edge ({}), got {en_pos:?}",
            r.top()
        );
        assert_eq!(en_dir, bd_canvas::PortDir::Down);

        // N8: Right-clicking a wire highlights it while the context menu is open.
        let mut e2 = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/A','Position',[40 80 100 120]); \
             add_block('simulink/Sinks/Out1','m/B','Position',[240 80 300 120]); \
             add_line('m','A/1','B/1');",
        );
        let mut v = view_of(&mut e2, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 500.);
        frame(&ctx, &mut v, vec![], size);
        let canvas = v.canvas_rect.unwrap();
        let d2 = v.diagram.as_ref().unwrap();
        let route = bd_canvas::route(d2, &d2.lines[0]).unwrap();
        let [sa, sb] = route.segments[0];
        let mid = Pos2::new((sa.x + sb.x) * 0.5, (sa.y + sb.y) * 0.5);
        let screen_mid = v.camera.to_screen(canvas.min, [mid.x as f64, mid.y as f64]);
        frame(
            &ctx,
            &mut v,
            vec![
                egui::Event::PointerMoved(screen_mid),
                egui::Event::PointerButton {
                    pos: screen_mid,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: screen_mid,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
        assert_eq!(
            v.painted.highlighted_lines, 1,
            "wire targeted by context menu must be highlighted"
        );
    }

    #[test]
    fn bd_u4_r1_branch_at_dot_leaves_directly_without_hook_or_trunk_crossing() {
        let check_no_trunk_cross_or_upward_hook =
            |model: &str, demo_idx: usize, pairs: &[(&str, &str)]| {
                let (title, _, script) = demo_build_script(demo_idx).unwrap();
                let mut e = engine(&script);
                let d = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
                let routed = bd_canvas::route_all(&d, "");
                for &(src_name, dst_name) in pairs {
                    let src_idx = d.block_index(src_name).unwrap();
                    let dst_idx = d.block_index(dst_name).unwrap();
                    let (li, route) = routed
                        .iter()
                        .find(|(l, _)| d.lines[*l].src.block == src_idx)
                        .unwrap_or_else(|| panic!("{title}: missing route from {src_name}"));
                    let line = &d.lines[*li];
                    let trunk = route
                        .segments
                        .iter()
                        .zip(&route.segment_dsts)
                        .find(|(_, dst)| dst.is_none())
                        .map(|(&seg, _)| seg)
                        .expect("branched line must have a trunk segment");
                    let dot = route.branch.expect("branched line must have a primary dot");
                    let dst_k = line
                        .dsts
                        .iter()
                        .position(|p| p.block == dst_idx)
                        .unwrap_or_else(|| panic!("{title}: {src_name} does not feed {dst_name}"));
                    let branch_segs: Vec<[Pos2; 2]> = route
                        .segments
                        .iter()
                        .zip(&route.segment_dsts)
                        .filter(|(_, dst)| **dst == Some(dst_k))
                        .map(|(&seg, _)| seg)
                        .collect();
                    assert!(
                        !branch_segs.is_empty(),
                        "{title}: {src_name}->{dst_name} must have branch segments"
                    );
                    // Destination is below the dot, so the branch must never hook above the dot.
                    let min_y = branch_segs
                        .iter()
                        .flat_map(|s| [s[0].y, s[1].y])
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        min_y >= dot.y - 0.5,
                        "{title}: {src_name}->{dst_name} hooked upward above dot y={} (min_y={min_y}): {branch_segs:?}",
                        dot.y
                    );
                    // No segment of the branch may cross its own trunk.
                    let [t0, t1] = trunk;
                    let tx0 = t0.x.min(t1.x);
                    let tx1 = t0.x.max(t1.x);
                    let ty = (t0.y + t1.y) * 0.5;
                    for &[a, b] in &branch_segs {
                        if (a.x - b.x).abs() <= 1e-3 {
                            let sx = (a.x + b.x) * 0.5;
                            let sy0 = a.y.min(b.y);
                            let sy1 = a.y.max(b.y);
                            assert!(
                                !(sx > tx0 + 0.25
                                    && sx < tx1 - 0.25
                                    && sy0 < ty - 0.25
                                    && sy1 > ty + 0.25),
                                "{title}: {src_name}->{dst_name} segment [{a:?}, {b:?}] crosses own trunk [{t0:?}, {t1:?}]"
                            );
                        }
                    }
                }
            };

        check_no_trunk_cross_or_upward_hook(
            "demo2_mass_spring_damper",
            1,
            &[("Velocity", "Damper"), ("Displacement", "Spring")],
        );
        check_no_trunk_cross_or_upward_hook(
            "demo4_van_der_pol",
            3,
            &[("X2", "Damping"), ("X1", "Square")],
        );
    }

    #[test]
    fn bd_u4_r2_enter_in_path_box_opens_file_and_does_not_open_params() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/EC','Position',[40 40 100 80]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let d = v.diagram.clone().unwrap();
        let ec_idx = d.block_index("EC").unwrap();
        // Select EC on the canvas so a leaked Enter would open Block Parameters for EC.
        v.selected_blocks.push(d.blocks[ec_idx].handle.to_bits());

        let ctx = egui::Context::default();
        let size = Vec2::new(900., 600.);

        // Open path prompt: focus -> type path -> press Enter.
        v.open_path_prompt_open("Picker unavailable".into(), std::path::Path::new("/tmp"));
        frame(&ctx, &mut v, vec![], size);
        if let Some(prompt) = &mut v.path_prompt {
            prompt.path = "/tmp/r4_test_chain.slx".into();
        }
        frame(&ctx, &mut v, vec![], size);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
            size,
        );
        assert_eq!(
            v.take_pending_open_path(),
            Some(PathBuf::from("/tmp/r4_test_chain.slx")),
            "Enter in Open path box must submit pending open path"
        );
        assert!(
            !v.params.is_open(),
            "Enter in Open path box must not leak to Block Parameters"
        );
        assert!(v.path_prompt.is_none());

        // Save As path prompt: focus -> set path -> press Enter.
        v.open_path_prompt_save_as("m".into(), "Picker unavailable".into(), None);
        frame(&ctx, &mut v, vec![], size);
        if let Some(prompt) = &mut v.path_prompt {
            prompt.path = "/tmp/r4_saved.slx".into();
        }
        frame(&ctx, &mut v, vec![], size);
        frame(
            &ctx,
            &mut v,
            vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)],
            size,
        );
        let saved = v.take_pending_save();
        assert!(
            matches!(
                saved,
                Some((ref m, BdSaveKind::SaveAs(ref p)))
                    if m == "m" && p == std::path::Path::new("/tmp/r4_saved.slx")
            ),
            "Enter in Save path box must queue SaveAs, got {saved:?}"
        );
        assert!(
            !v.params.is_open(),
            "Enter in Save path box must not leak to Block Parameters"
        );
    }

    #[test]
    fn bd_u4_r3_hover_tooltip_suppressed_through_floating_params_dialog() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/Damper','Gain','damping','Position',[40 40 120 90]); \
             add_block('simulink/Math Operations/Gain','m/FarGain','Gain','stiffness','Position',[640 420 720 470]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(900., 650.);
        frame(&ctx, &mut v, vec![], size);

        let canvas = v.canvas_rect.unwrap();
        let d = v.diagram.clone().unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let damper_idx = d.block_index("Damper").unwrap();
        let far_idx = d.block_index("FarGain").unwrap();
        let to_screen = |cam: &Camera, p: Pos2| cam.to_screen(canvas.min, [p.x as f64, p.y as f64]);
        let damper_center = to_screen(
            &v.camera,
            bd_canvas::shown_rect(&d, &blocks, damper_idx).center(),
        );
        let far_center = to_screen(
            &v.camera,
            bd_canvas::shown_rect(&d, &blocks, far_idx).center(),
        );

        // Without dialog: hovering Damper shows its tooltip.
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(damper_center)],
            size,
        );
        assert!(
            v.last_hover_tooltip
                .as_deref()
                .is_some_and(|t| t.contains("damping")),
            "expected Damper tooltip before dialog opens, got {:?}",
            v.last_hover_tooltip
        );

        // Open FarGain's Block Parameters dialog: it opens on the side away
        // from FarGain (S10), over the top-left of the canvas, covering Damper.
        v.params.open(&d, far_idx);
        // Frame 0 (opening frame) AND steady-state Frame 1 with pointer over Damper inside the dialog.
        for step in 0..2 {
            frame(
                &ctx,
                &mut v,
                vec![egui::Event::PointerMoved(damper_center)],
                size,
            );
            let dlg_rect = v.params.last_rect.expect("params dialog rect");
            assert!(
                dlg_rect.contains(damper_center),
                "test setup: dialog {dlg_rect:?} should cover Damper at {damper_center:?}"
            );
            assert!(
                v.last_hover_tooltip.is_none(),
                "frame {step}: hover tooltip must be suppressed over floating params dialog, got {:?}",
                v.last_hover_tooltip
            );
        }

        // Moving pointer to an uncovered block outside the dialog restores the tooltip.
        let dlg_rect = v.params.last_rect.expect("params dialog rect");
        assert!(
            !dlg_rect.contains(far_center),
            "test setup: FarGain at {far_center:?} should be uncovered by {dlg_rect:?}"
        );
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(far_center)],
            size,
        );
        assert!(
            v.last_hover_tooltip
                .as_deref()
                .is_some_and(|t| t.contains("stiffness")),
            "uncovered block outside dialog should still show tooltip, got {:?}",
            v.last_hover_tooltip
        );
    }

    #[test]
    fn bd_u4_m1_oneminussquare_label_avoids_one_block() {
        let (_, model, script) = demo_build_script(3).unwrap();
        let mut e = engine(&script);
        let d = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let rects = bd_canvas::layout_rects(&d, &blocks);
        let oms_local = blocks
            .iter()
            .position(|&bi| d.blocks[bi].name == "OneMinusSquare")
            .expect("OneMinusSquare");
        let one_local = blocks
            .iter()
            .position(|&bi| d.blocks[bi].name == "One")
            .expect("One");

        let ctx = egui::Context::default();
        for zoom in [1.0_f32, 1.16_f32, 1.4_f32] {
            let font = egui::FontId::proportional((tokens::BODY * zoom).clamp(6., 24.));
            let screen_rects: Vec<Rect> = rects
                .iter()
                .map(|r| {
                    Rect::from_min_max(
                        Pos2::new(r.min.x * zoom, r.min.y * zoom),
                        Pos2::new(r.max.x * zoom, r.max.y * zoom),
                    )
                })
                .collect();
            let mut label_sizes: Vec<Vec2> = Vec::new();
            crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 600.))),
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        for &bi in &blocks {
                            let g = ui.painter().layout_no_wrap(
                                d.blocks[bi].name.clone(),
                                font.clone(),
                                egui::Color32::WHITE,
                            );
                            label_sizes.push(g.size());
                        }
                    });
                },
            );
            for (local, &bi) in blocks.iter().enumerate() {
                if !bd_canvas::shows_name(&d.blocks[bi]) {
                    continue;
                }
                let others: Vec<Rect> = screen_rects
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != local)
                    .map(|(_, &r)| r)
                    .collect();
                let pos = bd_canvas::place_block_label(
                    screen_rects[local],
                    label_sizes[local],
                    &others,
                    zoom,
                );
                let backing =
                    Rect::from_min_size(pos, label_sizes[local]).expand2(Vec2::new(2.0, 1.0));
                for (j, &ob) in screen_rects.iter().enumerate() {
                    if j == local {
                        continue;
                    }
                    assert!(
                        !backing.intersects(ob),
                        "zoom={zoom}: label '{}' backing {backing:?} overlaps block '{}' body {ob:?}",
                        d.blocks[bi].name,
                        d.blocks[blocks[j]].name
                    );
                }
                if local == oms_local {
                    assert!(
                        !backing.intersects(screen_rects[one_local]),
                        "zoom={zoom}: OneMinusSquare label must clear One block"
                    );
                }
            }
        }
    }

    #[test]
    fn bd_u4_s4_variant_subsystem_hides_template_in1_out1_line() {
        let mut e = engine(
            "new_system('vmod'); \
             add_block('simulink/Ports & Subsystems/Variant Subsystem','vmod/VS'); \
             add_block('simulink/Ports & Subsystems/Subsystem','vmod/VS/Choice1'); \
             set_param('vmod/VS/Choice1','VariantControl','MODE == 1'); \
             add_block('simulink/Ports & Subsystems/Subsystem','vmod/VS/Choice2'); \
             set_param('vmod/VS/Choice2','VariantControl','MODE == 2'); \
             add_block('simulink/Ports & Subsystems/Subsystem','vmod/PlainSub');",
        );
        let mut v = view_of(&mut e, "vmod");
        v.library.open = false;
        let d = v.diagram.clone().unwrap();
        let vs_idx = d.block_index("VS").unwrap();
        let plain_idx = d.block_index("PlainSub").unwrap();

        // Variant Subsystem interior hides the leftover In1->Out1 template line.
        assert!(
            bd_canvas::system_lines(&d, "VS").is_empty(),
            "Variant Subsystem must not expose leftover In1->Out1 line"
        );
        // Auto-layout inside VS puts In1 on the left, Choices in the middle, Out1 on the right.
        let vs_blocks = bd_canvas::system_blocks(&d, "VS");
        let vs_rects = bd_canvas::layout_rects(&d, &vs_blocks);
        let x_of = |name: &str| {
            let local = vs_blocks
                .iter()
                .position(|&bi| d.blocks[bi].name == name)
                .unwrap();
            vs_rects[local].left()
        };
        assert!(
            x_of("In1") < x_of("Choice1") && x_of("Choice1") < x_of("Out1"),
            "expected In1 < Choice1 < Out1, got In1={}, Choice1={}, Out1={}",
            x_of("In1"),
            x_of("Choice1"),
            x_of("Out1")
        );

        let ctx = egui::Context::default();
        let size = Vec2::new(800., 500.);
        assert!(v.enter(vs_idx));
        frame(&ctx, &mut v, vec![], size);
        assert_eq!(
            v.painted.lines, 0,
            "entering Variant Subsystem must paint 0 leftover pass-through lines"
        );

        // A regular non-Variant Subsystem still displays its In1->Out1 line.
        v.up_to(0);
        assert_eq!(bd_canvas::system_lines(&d, "PlainSub").len(), 1);
        assert!(v.enter(plain_idx));
        frame(&ctx, &mut v, vec![], size);
        assert_eq!(v.painted.lines, 1);
    }

    #[test]
    fn bd_u4_r4_secondary_splits_get_branch_dots() {
        // Demo 4: X1 feeds x1, Square/1, Square/2, Accel/2 -> at least 2 junction dots
        // (primary split + Square/1 vs Square/2 secondary T-junction).
        let (_, model4, script4) = demo_build_script(3).unwrap();
        let mut e4 = engine(&script4);
        let d4 = e4.blocksim_snapshot(Some(model4), 0).diagram.unwrap();
        let routed4 = bd_canvas::route_all(&d4, "");
        let x1_idx = d4.block_index("X1").unwrap();
        let (_, x1_route) = routed4
            .iter()
            .find(|(l, _)| d4.lines[*l].src.block == x1_idx)
            .expect("X1 route");
        assert!(
            x1_route.branches.len() >= 2,
            "Demo 4 X1 net must mark secondary splits with branch dots, got {:?}",
            x1_route.branches
        );

        // Demo 2: Displacement feeds x, LogX, Spring -> every T-junction on the net has a dot.
        let (_, model2, script2) = demo_build_script(1).unwrap();
        let mut e2 = engine(&script2);
        let d2 = e2.blocksim_snapshot(Some(model2), 0).diagram.unwrap();
        let routed2 = bd_canvas::route_all(&d2, "");
        let disp_idx = d2.block_index("Displacement").unwrap();
        let (_, disp_route) = routed2
            .iter()
            .find(|(l, _)| d2.lines[*l].src.block == disp_idx)
            .expect("Displacement route");
        assert!(
            disp_route.branches.len() >= 2,
            "Demo 2 Displacement net must mark secondary LogX split with a dot, got {:?}",
            disp_route.branches
        );

        // Synthetic 3-way split with a clear secondary T-junction paints 2 dots.
        let mut es = engine(
            "new_system('m'); \
             add_block('simulink/Sources/Constant','m/Src','Position',[40 100 80 130]); \
             add_block('simulink/Sinks/Out1','m/A','Position',[260 105 290 125]); \
             add_block('simulink/Sinks/Out1','m/B','Position',[260 180 290 200]); \
             add_block('simulink/Sinks/Out1','m/C','Position',[260 250 290 270]); \
             add_line('m','Src/1','A/1'); \
             add_line('m','Src/1','B/1'); \
             add_line('m','Src/1','C/1');",
        );
        let mut v = view_of(&mut es, "m");
        v.library.open = false;
        let ds = v.diagram.clone().unwrap();
        let r = bd_canvas::route(&ds, &ds.lines[0]).unwrap();
        assert!(
            r.branches.len() >= 2,
            "expected primary + secondary dot on 3-way split, got {:?}",
            r.branches
        );
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![], Vec2::new(800., 500.));
        assert_eq!(v.painted.branches, r.branches.len());
    }

    #[test]
    fn bd_u4_r6_block_glyphs_keep_inner_padding() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Ports & Subsystems/Subsystem','m/Affine','Position',[40 40 100 80]); \
             set_param('m/Affine','Mask','on','MaskType','AffineBlock','MaskVariables','k=@1;','MaskValueString','2'); \
             add_block('simulink/Sinks/Scope','m/Output','Position',[160 45 190 75]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let ctx = egui::Context::default();
        let size = Vec2::new(800., 500.);
        let out = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| v.ui(ui));
            },
        );
        let canvas = v.canvas_rect.unwrap();
        let d = v.diagram.as_ref().unwrap();
        let blocks = bd_canvas::system_blocks(d, "");
        let zoom = v.camera.zoom;

        for (block_name, expected_text) in [("Affine", "AffineBlock"), ("Output", "Scope")] {
            let bi = d.block_index(block_name).unwrap();
            let shown = bd_canvas::shown_rect(d, &blocks, bi);
            let screen_rect = Rect::from_min_max(
                v.camera
                    .to_screen(canvas.min, [shown.min.x as f64, shown.min.y as f64]),
                v.camera
                    .to_screen(canvas.min, [shown.max.x as f64, shown.max.y as f64]),
            );
            let inner = bd_canvas::body_inner_rect(screen_rect, zoom);
            let left_pad = inner.left() - screen_rect.left();
            let right_pad = screen_rect.right() - inner.right();
            assert!(
                left_pad >= 4.0 && right_pad >= 4.0,
                "{block_name}: inner rect must leave >= 4 px padding inside {screen_rect:?}, got ({left_pad}, {right_pad})"
            );
            let glyph_shape = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t)
                        if t.galley.text() == expected_text && screen_rect.contains(t.pos) =>
                    {
                        Some((t.pos, t.galley.size(), t.galley.text().to_string()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| {
                    panic!("{block_name}: painted glyph '{expected_text}' not found")
                });
            let (pos, sz, txt) = glyph_shape;
            assert!(
                pos.x >= screen_rect.left() + 3.5 && pos.x + sz.x <= screen_rect.right() - 3.5,
                "{block_name} ('{txt}'): glyph [{}, {}] touches border [{}, {}]",
                pos.x,
                pos.x + sz.x,
                screen_rect.left(),
                screen_rect.right()
            );
        }
    }

    #[test]
    fn bd_u4_r7_long_gain_value_and_bias_body_labels() {
        let mut e = engine(
            "new_system('m'); \
             add_block('simulink/Math Operations/Gain','m/Damper','Gain','nosuch_damping','Position',[40 40 80 70]); \
             add_block('simulink/Math Operations/Bias','m/B','Bias','bias_val','Position',[140 40 200 70]);",
        );
        let mut v = view_of(&mut e, "m");
        v.library.open = false;
        let d = v.diagram.clone().unwrap();
        let damper_idx = d.block_index("Damper").unwrap();
        let bias_idx = d.block_index("B").unwrap();

        assert_eq!(
            bd_canvas::body_label(&d.blocks[damper_idx]),
            "nosuch_damping",
            "long Gain expression must not fall back to 'Gain'"
        );
        assert_eq!(
            bd_canvas::body_label(&d.blocks[bias_idx]),
            "bias_val",
            "Bias block must show its Bias parameter value"
        );

        let ctx = egui::Context::default();
        let size = Vec2::new(800., 500.);
        v.camera = Camera {
            zoom: 1.0,
            offset: Vec2::new(20., 20.),
        };
        v.fit_pending = false;
        v.user_transformed = true;
        let rendered = texts(&ctx, &mut v, size);
        assert!(
            !rendered.iter().any(|t| t == "Gain"),
            "Damper must render shortened expression, not 'Gain': {rendered:?}"
        );
        assert!(
            rendered.iter().any(|t| t.starts_with("nos")),
            "Damper must render prefix of 'nosuch_damping': {rendered:?}"
        );
        assert!(
            rendered.iter().any(|t| t == "bias_val"),
            "Bias block must render 'bias_val': {rendered:?}"
        );

        // Hovering Bias block exposes full Bias value tooltip.
        let canvas = v.canvas_rect.unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        let b_center = bd_canvas::shown_rect(&d, &blocks, bias_idx).center();
        let b_screen = v
            .camera
            .to_screen(canvas.min, [b_center.x as f64, b_center.y as f64]);
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(b_screen)],
            size,
        );
        assert!(
            v.last_hover_tooltip
                .as_deref()
                .is_some_and(|t| t.contains("Bias = bias_val")),
            "hovering Bias block must show full Bias tooltip, got {:?}",
            v.last_hover_tooltip
        );
    }
}
#[cfg(test)]
#[path = "bd_view_course_tests.rs"]
mod course_tests;
