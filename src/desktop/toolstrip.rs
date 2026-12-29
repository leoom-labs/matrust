use super::*;
use matrust::session::ToolstripTab;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    NewScript,
    OpenScript,
    SaveScript,
    SaveScriptAs,
    ReloadScript,
    RunScript,
    RunSelection,
    LoadWorkspace,
    SaveWorkspace,
    SaveWorkspaceV73,
    ImportData,
    InspectVariable,
    NewFigure,
    PlotData,
    OpenImage,
    OpenFigure,
    SaveFigure,
    ReloadFigure,
    ExportFigure,
    CopyFigure,
    Properties,
    Undo,
    Redo,
    Grid,
    Vertical,
    FilterDesigner,
    Simulation,
    FilteringExample,
    PlottingExample,
    Split,
    EditorOnly,
    FigureOnly,
    ResetLayout,
    CommandOnly,
    /// Opens the layout presets menu; not a command of its own.
    LayoutMenu,
    /// Opens the example scripts menu; not a command of its own.
    ExamplesMenu,
    DebugContinue,
    DebugStep,
    DebugStepIn,
    DebugStepOut,
    DebugRunToCursor,
    DebugQuit,
    /// A built framework app; listed after `ALL` from `AppKind::built()`.
    App(apps::AppKind),
}
impl Action {
    pub(super) const ALL: [Self; 34] = [
        Self::NewScript,
        Self::OpenScript,
        Self::SaveScript,
        Self::SaveScriptAs,
        Self::ReloadScript,
        Self::RunScript,
        Self::RunSelection,
        Self::LoadWorkspace,
        Self::SaveWorkspace,
        Self::SaveWorkspaceV73,
        Self::ImportData,
        Self::InspectVariable,
        Self::NewFigure,
        Self::PlotData,
        Self::OpenImage,
        Self::OpenFigure,
        Self::SaveFigure,
        Self::ReloadFigure,
        Self::ExportFigure,
        Self::CopyFigure,
        Self::Properties,
        Self::Undo,
        Self::Redo,
        Self::Grid,
        Self::Vertical,
        Self::FilterDesigner,
        Self::Simulation,
        Self::FilteringExample,
        Self::PlottingExample,
        Self::Split,
        Self::EditorOnly,
        Self::FigureOnly,
        Self::ResetLayout,
        Self::CommandOnly,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::NewScript => "New script",
            Self::OpenScript => "Open script",
            Self::SaveScript => "Save script",
            Self::SaveScriptAs => "Save script as",
            Self::ReloadScript => "Reload script",
            Self::RunScript => "Run script",
            Self::RunSelection => "Run selection",
            Self::LoadWorkspace => "Load workspace",
            Self::SaveWorkspace => "Save workspace",
            Self::SaveWorkspaceV73 => "MATLAB v7.3 (HDF5)",
            Self::ImportData => "Import data",
            Self::InspectVariable => "Inspect variable",
            Self::NewFigure => "New figure",
            Self::PlotData => "Plot workspace data",
            Self::OpenImage => "Open plot image",
            Self::OpenFigure => "Open figure",
            Self::SaveFigure => "Save figure",
            Self::ReloadFigure => "Reload figure",
            Self::ExportFigure => "Export figure",
            Self::CopyFigure => "Copy figure",
            Self::Properties => "Figure properties",
            Self::Undo => "Undo figure edit",
            Self::Redo => "Redo figure edit",
            Self::Grid => "2 by 2 layout",
            Self::Vertical => "Vertical layout",
            Self::FilterDesigner => "Filter Designer",
            Self::Simulation => "Block Diagram",
            Self::FilteringExample => "Filtering example",
            Self::PlottingExample => "Plotting example",
            Self::Split => "Editor and figure",
            Self::EditorOnly => "Editor only",
            Self::FigureOnly => "Figure only",
            Self::ResetLayout => "Reset layout",
            Self::CommandOnly => "Command Window only",
            Self::LayoutMenu => "Layout",
            Self::ExamplesMenu => "Examples",
            Self::DebugContinue => "Continue",
            Self::DebugStep => "Step",
            Self::DebugStepIn => "Step In",
            Self::DebugStepOut => "Step Out",
            Self::DebugRunToCursor => "Run to Cursor",
            Self::DebugQuit => "Quit Debugging",
            Self::App(kind) => kind.label(),
        }
    }
    fn is_debug(self) -> bool {
        matches!(
            self,
            Self::DebugContinue
                | Self::DebugStep
                | Self::DebugStepIn
                | Self::DebugStepOut
                | Self::DebugRunToCursor
                | Self::DebugQuit
        )
    }
    /// Toolstrip tile caption: short, never wrapped or cut.
    fn strip_label(self) -> &'static str {
        match self {
            Self::OpenScript => "Open",
            Self::SaveScript => "Save",
            Self::RunScript => "Run",
            Self::RunSelection => "Run section",
            Self::PlotData => "Plot",
            other => other.label(),
        }
    }
    fn icon(self) -> shell::Icon {
        use shell::Icon;
        match self {
            Self::NewScript
            | Self::FilteringExample
            | Self::PlottingExample
            | Self::ExamplesMenu => Icon::Document,
            Self::OpenScript | Self::OpenImage | Self::OpenFigure | Self::LoadWorkspace => {
                Icon::Folder
            }
            Self::SaveScript
            | Self::SaveScriptAs
            | Self::SaveWorkspace
            | Self::SaveWorkspaceV73
            | Self::SaveFigure => Icon::Save,
            Self::ExportFigure | Self::DebugQuit => Icon::Export,
            Self::RunScript | Self::RunSelection | Self::DebugContinue | Self::DebugRunToCursor => {
                Icon::Run
            }
            Self::ImportData | Self::InspectVariable => Icon::Table,
            Self::NewFigure | Self::PlotData => Icon::Plot,
            Self::CopyFigure => Icon::Copy,
            Self::Undo | Self::DebugStepOut => Icon::Undo,
            Self::Redo | Self::DebugStep => Icon::Redo,
            Self::ReloadFigure | Self::ReloadScript => Icon::Refresh,
            Self::Properties => Icon::Properties,
            Self::FilterDesigner => Icon::Filter,
            Self::Simulation | Self::DebugStepIn | Self::App(_) => Icon::Simulation,
            Self::Grid
            | Self::Vertical
            | Self::Split
            | Self::EditorOnly
            | Self::FigureOnly
            | Self::ResetLayout
            | Self::CommandOnly
            | Self::LayoutMenu => Icon::Layout,
        }
    }
    pub(super) fn enabled(self, w: &Workspace) -> bool {
        self.enabled_with_pending(w, w.file_action_pending())
    }
    pub(super) fn enabled_for_search(self, w: &Workspace) -> bool {
        self.enabled_with_pending(w, w.file_action_pending_without_global_search())
    }
    fn enabled_with_pending(self, w: &Workspace, pending: bool) -> bool {
        if self.is_debug() {
            return w.debug_ui.paused
                && w.answer.waiting()
                && !pending
                && (self != Self::DebugRunToCursor || w.debug_ui.current_location.is_some());
        }
        !w.main_busy() && self.enabled_when_idle(w, pending)
    }
    /// Whether the action is enabled once running work ends; the action row
    /// keeps these in place (disabled) while a script runs.
    fn enabled_when_idle(self, w: &Workspace, pending: bool) -> bool {
        match self {
            Self::SaveScript | Self::SaveScriptAs | Self::ReloadScript => {
                w.layout.center.is_none_or(|c| c.editor_revealed)
                    && (!matches!(self, Self::ReloadScript)
                        || w.can_reload_script_with_pending(pending))
            }
            Self::SaveWorkspace | Self::SaveWorkspaceV73 => {
                !pending && !w.allow_close && !w.recovering_session && !w.recovery_blocked
            }
            Self::PlotData => !w.variables.is_empty(),
            Self::ReloadFigure => w.can_reload_figure_with_pending(pending),

            Self::RunScript => !w.has_startup_placeholder(),
            Self::RunSelection => {
                !w.has_startup_placeholder()
                    && w.selection
                        .as_ref()
                        .is_some_and(|(i, r)| *i == w.active && !r.is_empty())
            }
            Self::InspectVariable => w
                .selected
                .as_ref()
                .is_some_and(|n| w.variables.contains_key(n)),
            Self::SaveFigure => {
                !pending
                    && !w.allow_close
                    && !w.recovering_session
                    && !w.recovery_blocked
                    && w.figure.is_some()
            }
            Self::ExportFigure | Self::CopyFigure | Self::Properties => w.figure.is_some(),
            Self::Undo => w
                .figure_history
                .get(&w.current_figure)
                .is_some_and(|(n, _)| *n > 0),
            Self::Redo => w
                .figure_history
                .get(&w.current_figure)
                .is_some_and(|(_, n)| *n > 0),
            _ => true,
        }
    }
    pub(super) fn invoke(self, w: &mut Workspace, ctx: &egui::Context) {
        if w.bd_run_active()
            && matches!(
                self,
                Self::PlotData
                    | Self::RunScript
                    | Self::RunSelection
                    | Self::LoadWorkspace
                    | Self::SaveWorkspace
                    | Self::SaveWorkspaceV73
                    | Self::ImportData
                    | Self::InspectVariable
                    | Self::NewFigure
                    | Self::ReloadFigure
                    | Self::ExportFigure
                    | Self::Undo
                    | Self::Redo
                    | Self::Grid
                    | Self::Vertical
            )
        {
            w.status = "Stop the Block Diagram run first".into();
            return;
        }
        match self {
            Self::PlotData => w.begin_plot_data(),
            Self::OpenImage => w.queue_root_open(ctx, open_files::PickerKind::Image),
            Self::NewScript => w.new_document(""),
            Self::OpenScript => w.queue_root_open(ctx, open_files::PickerKind::Supported),
            Self::SaveScript => {
                w.save_document(w.active, false);
            }
            Self::SaveScriptAs => {
                w.save_document(w.active, true);
            }
            Self::ReloadScript => w.request_script_reload(),
            Self::RunScript => w.request_script_run(ctx, false),
            Self::RunSelection => w.request_script_run(ctx, true),
            Self::LoadWorkspace => {
                w.queue_root_open(ctx, open_files::PickerKind::WorkspaceCurrentFolder)
            }
            Self::SaveWorkspace | Self::SaveWorkspaceV73 => {
                w.queue_workspace_mat_save(ctx, self);
            }
            Self::ImportData => w.request_import_data(),
            Self::InspectVariable => {
                if let Some(name) = w.selected.clone() {
                    w.inspect_variable(name);
                }
            }
            Self::NewFigure => {
                w.show_plot_pane();
                w.run("figure".into());
            }
            Self::OpenFigure => w.queue_root_open(ctx, open_files::PickerKind::Figure),
            Self::SaveFigure => {
                w.queue_root_figure_save(ctx, false);
            }
            Self::ReloadFigure => w.request_figure_reload(),
            Self::ExportFigure => w.begin_figure_export(),
            Self::CopyFigure => w.copy_figure(),
            Self::Properties => {
                if let Some(f) = &w.figure {
                    w.figure_editor = Some(figure_editor::Editor::new(
                        w.current_figure,
                        f,
                        w.view_bounds.or_else(|| w.subplot_canvas.active_bounds(f)),
                    ));
                }
            }
            Self::Undo => w.submit(Job::UndoFigure(
                w.current_figure,
                w.view_bounds.map(|v| (v, w.view_auto)),
            )),
            Self::Redo => w.submit(Job::RedoFigure(
                w.current_figure,
                w.view_bounds.map(|v| (v, w.view_auto)),
            )),
            Self::Grid | Self::Vertical => {
                use matrust::plot::{Arrangement, TileGrid};
                let grid = match self {
                    Self::Grid => TileGrid::new(Arrangement::Fixed, 2, 2),
                    _ => TileGrid::new(Arrangement::Vertical, 1, 1),
                }
                .unwrap();
                w.show_plot_pane();
                w.submit(Job::NewLayout(grid));
            }
            Self::FilterDesigner => w.toolkits.open_tool(toolkits::Tool::Designer),
            Self::Simulation => {
                w.toolkits.bd.refresh();
                w.bd_open_tab();
            }
            Self::App(kind) => w.toolkits.open_tool(toolkits::Tool::App(kind)),
            Self::FilteringExample => {
                w.new_document(include_str!("../../examples/streaming_filter.m"))
            }
            Self::PlottingExample => w.new_document(include_str!("../../examples/tiled_layout.m")),
            Self::CommandOnly => w.choose_layout_preset(None),
            Self::Split => w.select_document_layout(layout::PaneMode::Split),
            Self::EditorOnly => {
                w.choose_layout_preset(Some(layout::PaneMode::Editor));
                w.document_save.activate(document_save::Pane::Script);
            }
            Self::FigureOnly => {
                w.select_document_layout(layout::PaneMode::Figure);
                w.document_save.activate(document_save::Pane::Figure);
            }
            Self::ResetLayout => w.reset_layout(ctx),
            Self::DebugContinue => {
                w.send_debug_command("dbcont");
            }
            Self::DebugStep => {
                w.send_debug_command("dbstep");
            }
            Self::DebugStepIn => {
                w.send_debug_command("dbstep in");
            }
            Self::DebugStepOut => {
                w.send_debug_command("dbstep out");
            }
            Self::DebugRunToCursor => {
                w.debug_run_to_cursor(ctx);
            }
            Self::DebugQuit => {
                w.send_debug_command("dbquit");
            }
            // Their buttons open a menu; there is nothing to run.
            Self::LayoutMenu | Self::ExamplesMenu => {}
        }
    }
}
/// How a row action draws: icon and label, or icon only with the label on
/// hover (the debug group in a short row).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StripFit {
    Full,
    Icon,
}

const DEBUG_ACTIONS: &[Action] = &[
    Action::DebugContinue,
    Action::DebugStep,
    Action::DebugStepIn,
    Action::DebugStepOut,
    Action::DebugRunToCursor,
    Action::DebugQuit,
];
/// Which debug icons stay inline when the row is too short for all six:
/// Continue and Quit Debugging stay longest, the trailing steps leave first.
const DEBUG_KEEP_ORDER: [Action; 6] = [
    Action::DebugContinue,
    Action::DebugQuit,
    Action::DebugStep,
    Action::DebugStepIn,
    Action::DebugStepOut,
    Action::DebugRunToCursor,
];
/// Splits the paused debug group into the icons that fit in `room` (at
/// `icon` each, row order) and the actions listed in "More".
fn debug_icon_split(actions: &[Action], room: f32, icon: f32) -> (Vec<Action>, Vec<Action>) {
    let fit = if icon > 0. {
        (room / icon).floor().max(0.) as usize
    } else {
        actions.len()
    };
    let kept: Vec<Action> = DEBUG_KEEP_ORDER
        .iter()
        .copied()
        .filter(|a| actions.contains(a))
        .take(fit)
        .collect();
    actions.iter().copied().partition(|a| kept.contains(a))
}
/// Editor mode's action row (plan section 5): New, Open, Save, Run section;
/// Run is the top-bar primary and Find sits in the editor pane header (Ctrl+F).
const EDITOR_GROUPS: &[(&str, &[Action])] = &[
    (
        "SCRIPTS",
        &[Action::NewScript, Action::OpenScript, Action::SaveScript],
    ),
    ("EXECUTION", &[Action::RunSelection]),
    ("DEBUG", DEBUG_ACTIONS),
];
fn groups(tab: ToolstripTab) -> &'static [(&'static str, &'static [Action])] {
    use Action::*;
    match tab {
        ToolstripTab::Home => &[
            ("SCRIPTS", &[NewScript, OpenScript, SaveScript]),
            ("EXECUTION", &[RunSelection]),
            ("WORKSPACE", &[PlotData, ImportData, SaveWorkspace]),
            ("DESKTOP", &[LayoutMenu]),
            ("DEBUG", DEBUG_ACTIONS),
        ],
        ToolstripTab::Plots => &[
            ("WORKSPACE DATA", &[PlotData]),
            (
                "FIGURES",
                &[NewFigure, OpenFigure, SaveFigure, ExportFigure],
            ),
            ("EDIT", &[Properties, Undo, Redo, ReloadFigure]),
            ("LAYOUTS", &[Grid, Vertical]),
            ("IMAGES", &[OpenImage, CopyFigure]),
        ],
        ToolstripTab::Apps => &[
            ("SIGNAL PROCESSING", &[FilterDesigner, FilteringExample]),
            ("SIMULATION", &[Simulation]),
            ("EXAMPLES", &[PlottingExample, ExamplesMenu]),
        ],
    }
}

impl Workspace {
    fn workspace_save_formats(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        for (label, action) in [
            ("MATLAB v7 (Level-5)", Action::SaveWorkspace),
            ("MATLAB v7.3 (HDF5)", Action::SaveWorkspaceV73),
        ] {
            let response = ui.add_enabled(action.enabled(self), egui::Button::new(label));
            if response.clicked() {
                ui.close();
                action.invoke(self, ctx);
            }
        }
    }

    pub(super) fn show_plot_pane(&mut self) {
        self.figure_hidden = false;
        if self.layout.center.is_some() {
            if self.docked_tool().is_none()
                && (self.central_command() || self.layout.mode == layout::PaneMode::Editor)
            {
                // The figure takes its own right column; the work stays put.
                self.document_save.activate(document_save::Pane::Figure);
                return;
            }
            self.select_document_layout(layout::PaneMode::Figure);
            return;
        }
        self.toolkits.deselect_tool();
        self.document_save.activate(document_save::Pane::Figure);
        self.compact_figure = true;
        if self.layout.mode == layout::PaneMode::Editor {
            self.layout.mode = layout::PaneMode::Split;
        }
    }
    fn toolstrip_action_button(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        action: Action,
        fit: StripFit,
    ) {
        let run = matches!(
            action,
            Action::RunScript | Action::RunSelection | Action::DebugContinue
        );
        let enabled = self.action_enabled(action);
        let response = ui
            .add_enabled_ui(enabled, |ui| match fit {
                StripFit::Full => {
                    panels::strip_action(ui, action.strip_label(), action.icon(), run)
                }
                StripFit::Icon => {
                    let response = panels::strip_action(ui, "", action.icon(), run);
                    // Icon-only: keep the action name for screen readers.
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            response.enabled(),
                            action.strip_label(),
                        )
                    });
                    response.on_hover_text(action.strip_label())
                }
            })
            .inner;
        if matches!(action, Action::SaveWorkspace) {
            egui::Popup::menu(&response).show(|ui| self.workspace_save_formats(ui, ctx));
        } else if matches!(action, Action::LayoutMenu) {
            egui::Popup::menu(&response).show(|ui| self.layout_presets_menu(ui));
        } else if matches!(action, Action::ExamplesMenu) {
            egui::Popup::menu(&response).show(|ui| self.examples_menu(ui));
        } else if response.clicked() {
            self.close_search_for_chrome(ctx);
            action.invoke(self, ctx);
        }
    }
    /// The open search palette alone does not disable the chrome: a click on an
    /// action closes the palette (click outside) and performs the action.
    fn action_enabled(&self, action: Action) -> bool {
        if self.global_search.is_open() {
            action.enabled_for_search(self)
        } else {
            action.enabled(self)
        }
    }
    fn close_search_for_chrome(&mut self, ctx: &egui::Context) {
        if self.global_search.is_open() {
            self.global_search.close(ctx);
        }
    }
    /// Menu form of a group's actions (collapsed tabs and the "More" overflow).
    fn toolstrip_menu_actions(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        index: usize,
        actions: &[Action],
    ) {
        egui::Grid::new(("toolstrip_actions", index, true))
            .num_columns(2)
            .show(ui, |ui| {
                for (i, action) in actions.iter().enumerate() {
                    // Labels sit at the left like any menu; submenus show their arrow.
                    let submenu = matches!(
                        action,
                        Action::SaveWorkspace | Action::LayoutMenu | Action::ExamplesMenu
                    );
                    let button =
                        egui::Button::new(RichText::new(action.label()).size(tokens::BODY))
                            .min_size(egui::vec2(112., 24.))
                            .right_text(if submenu {
                                egui::containers::menu::SubMenuButton::RIGHT_ARROW
                            } else {
                                ""
                            });
                    if matches!(action, Action::SaveWorkspace) {
                        ui.add_enabled_ui(self.action_enabled(*action), |ui| {
                            egui::containers::menu::SubMenuButton::from_button(button)
                                .ui(ui, |ui| self.workspace_save_formats(ui, ctx));
                        });
                    } else if matches!(action, Action::LayoutMenu) {
                        egui::containers::menu::SubMenuButton::from_button(button)
                            .ui(ui, |ui| self.layout_presets_menu(ui));
                    } else if matches!(action, Action::ExamplesMenu) {
                        egui::containers::menu::SubMenuButton::from_button(button)
                            .ui(ui, |ui| self.examples_menu(ui));
                    } else if ui
                        .add_enabled(self.action_enabled(*action), button)
                        .clicked()
                    {
                        self.close_search_for_chrome(ctx);
                        action.invoke(self, ctx);
                        ui.close();
                    }
                    if !i.is_multiple_of(2) {
                        ui.end_row();
                    }
                }
            });
    }
    fn toolstrip_actions(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        tab: ToolstripTab,
        popup: bool,
    ) {
        let row_groups = if tab == ToolstripTab::Home && self.mode() == modes::Mode::Editor {
            EDITOR_GROUPS
        } else {
            groups(tab)
        };
        if popup {
            let mut printed = 0usize;
            for (index, (name, actions)) in row_groups.iter().enumerate() {
                if actions.iter().all(|a| a.is_debug()) && !self.debug_ui.paused {
                    continue;
                }
                if printed > 0 {
                    ui.separator();
                }
                ui.label(RichText::new(*name).size(tokens::CAPTION).weak());
                self.toolstrip_menu_actions(ui, ctx, index, actions);
                printed += 1;
            }
            return;
        }
        // Actions that do nothing now are hidden, not greyed; Save stays.
        // While a script runs the row stays fixed: idle actions grey out.
        let pending = self.file_action_pending();
        let mut shown: Vec<(usize, Vec<Action>)> = row_groups
            .iter()
            .enumerate()
            .map(|(index, (_, actions))| {
                let visible = actions
                    .iter()
                    .copied()
                    .filter(|a| {
                        if a.is_debug() {
                            self.debug_ui.paused
                        } else {
                            *a == Action::SaveScript
                                || self.action_enabled(*a)
                                || (self.main_busy() && a.enabled_when_idle(self, pending))
                        }
                    })
                    .collect::<Vec<_>>();
                (index, visible)
            })
            .filter(|(_, actions)| !actions.is_empty())
            .collect();
        // While paused the debug group is taken out of the fit and drawn at
        // the end of the row, after "More"; only a row too short for its
        // icons moves the trailing steps into "More".
        let mut pinned = if self.debug_ui.paused {
            shown
                .iter()
                .position(|(index, _)| row_groups[*index].1.iter().all(|a| a.is_debug()))
                .map(|k| shown.remove(k))
        } else {
            None
        };
        let spacing = ui.spacing().item_spacing.x;
        let divider = 2. * tokens::S + 1. + spacing;
        let group_width = |ui: &egui::Ui, actions: &[Action]| -> f32 {
            actions
                .iter()
                .map(|a| panels::strip_action_width(ui, a.strip_label()) + spacing)
                .sum()
        };
        let widths: Vec<f32> = shown
            .iter()
            .map(|(_, actions)| group_width(ui, actions))
            .collect();
        let more_width = panels::strip_action_width(ui, "More") + divider;
        // A short row keeps the debug group inline as icons, labels on hover.
        // When not even all icons fit after "More", the trailing steps move
        // into "More" (full labels); "More" then leads the row, so the icons
        // get everything after it.
        let mut debug_more: Option<(usize, Vec<Action>)> = None;
        let (pinned_fit, pinned_width) = match pinned.as_mut() {
            None => (StripFit::Full, 0.),
            Some((index, actions)) => {
                let room = ui.available_width() - more_width - divider;
                let full = group_width(ui, actions);
                if full <= room {
                    (StripFit::Full, full + divider)
                } else {
                    let icon = panels::strip_action_width(ui, "") + spacing;
                    let (inline, more) =
                        debug_icon_split(actions, ui.available_width() - more_width, icon);
                    *actions = inline;
                    debug_more = (!more.is_empty()).then_some((*index, more));
                    (StripFit::Icon, actions.len() as f32 * icon + divider)
                }
            }
        };
        let narrow = ui.ctx().content_rect().width() < tokens::OVERFLOW_WIDTH;
        let available = ui.available_width() - more_width - pinned_width;
        // Below the overflow width the last (non-debug) group always moves
        // into "More"; any group that does not fit follows it.
        let mut split = shown.len();
        let mut used = 0.;
        for (k, width) in widths.iter().enumerate() {
            let next = used + width + if k > 0 { divider } else { 0. };
            if next > available || (narrow && k > 0 && k + 1 == shown.len()) {
                split = k;
                break;
            }
            used = next;
        }
        let row = egui::vec2(ui.available_width(), panels::STRIP_TILE);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_height(panels::STRIP_TILE);
                for (k, (_, actions)) in shown[..split].iter().enumerate() {
                    if k > 0 {
                        panels::strip_divider(ui);
                    }
                    for action in actions {
                        self.toolstrip_action_button(ui, ctx, *action, StripFit::Full);
                    }
                }
                // Debug actions that do not fit inline follow the moved
                // groups, as one more group.
                let more_shown = split < shown.len() || debug_more.is_some();
                if more_shown {
                    if split > 0 {
                        panels::strip_divider(ui);
                    }
                    let more = panels::strip_action(ui, "More", shell::Icon::More, false);
                    egui::Popup::menu(&more).show(|ui| {
                        let moved = shown[split..]
                            .iter()
                            .map(|(index, actions)| (*index, actions.as_slice()))
                            .chain(debug_more.as_ref().map(|(i, a)| (*i, a.as_slice())));
                        for (k, (index, actions)) in moved.enumerate() {
                            if k > 0 {
                                ui.separator();
                            }
                            ui.label(
                                RichText::new(row_groups[index].0)
                                    .size(tokens::CAPTION)
                                    .weak(),
                            );
                            self.toolstrip_menu_actions(ui, ctx, index, actions);
                        }
                    });
                }
                if let Some((_, actions)) = pinned.as_ref().filter(|(_, a)| !a.is_empty()) {
                    if split > 0 || more_shown {
                        panels::strip_divider(ui);
                    }
                    for action in actions {
                        self.toolstrip_action_button(ui, ctx, *action, pinned_fit);
                    }
                }
            },
        );
    }

    /// The preset whose panes are the ones shown now; `None` when a tool tab
    /// owns the main area or the panes match no preset.
    pub(super) fn current_layout_preset(&self) -> Option<Option<layout::PaneMode>> {
        if self.docked_tool().is_some() {
            return None;
        }
        if !self.central_command() {
            // The panes the main area really shows, plus the figure column.
            let figureless = self.figure.is_none() && self.image_view.is_none();
            let (editor, figure) = match self.layout.mode {
                layout::PaneMode::Editor => (true, self.figure_column()),
                layout::PaneMode::Figure => (false, true),
                layout::PaneMode::Split if figureless => (true, false),
                layout::PaneMode::Split if self.document_save.is_compact() => {
                    (!self.compact_figure, self.compact_figure)
                }
                layout::PaneMode::Split => (true, true),
            };
            return match (editor, figure) {
                (true, true) => Some(Some(layout::PaneMode::Split)),
                (true, false) => Some(Some(layout::PaneMode::Editor)),
                (false, true) => Some(Some(layout::PaneMode::Figure)),
                (false, false) => None,
            };
        }
        // Above the Command Window an open editor adds its pane; the figure
        // only previews in the Inspector.
        match (self.editor_above_command(), self.figure_column()) {
            (false, _) => Some(None),
            (true, true) => Some(Some(layout::PaneMode::Split)),
            (true, false) => Some(Some(layout::PaneMode::Editor)),
        }
    }

    /// Layout presets: the Layout toolstrip action and Menu > Layout share it.
    pub(super) fn layout_presets_menu(&mut self, ui: &mut egui::Ui) {
        let current = self.current_layout_preset();
        if ui
            .selectable_label(current == Some(None), "Command Window only")
            .clicked()
        {
            self.choose_layout_preset(None);
            ui.close();
        }
        for (mode, name) in [
            (layout::PaneMode::Split, "Editor and figure"),
            (layout::PaneMode::Editor, "Editor only"),
            (layout::PaneMode::Figure, "Figure only"),
        ] {
            if ui
                .selectable_label(current == Some(Some(mode)), name)
                .clicked()
            {
                self.choose_layout_preset(Some(mode));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Reset layout").clicked() {
            self.reset_layout(ui.ctx());
            ui.close();
        }
    }

    /// Example scripts (the former Examples rail pane).
    pub(super) fn examples_menu(&mut self, ui: &mut egui::Ui) {
        for (label, source) in modes::EXAMPLES {
            if ui.button(label).clicked() {
                self.new_document(source);
                ui.close();
            }
        }
    }

    /// The File, Workspace, Tools and Layout menus behind one ghost "Menu".
    fn app_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, expanded: bool) {
        ui.menu_button("Menu", |ui| {
            ui.menu_button("File", |ui| {
                // Up to 15 rows with Block Diagram open. Keep the last
                // actions reachable at the scaled minimum (480 × 325).
                let height = ui.ctx().content_rect().height();
                if height < 440. {
                    ui.spacing_mut().item_spacing.y = 0.;
                    if height < 380. {
                        ui.spacing_mut().interact_size.y = 20.;
                        ui.spacing_mut().button_padding.y = 1.;
                    }
                }
                if ui.button("New script").clicked() {
                    self.new_document("");
                }
                if ui.button("Open…").clicked() {
                    self.queue_root_open(ctx, open_files::PickerKind::Supported);
                    ui.close();
                }
                for (label, kind) in [
                    ("Open figure…", open_files::PickerKind::Figure),
                    ("Open plot image…", open_files::PickerKind::Image),
                ] {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new(label))
                        .clicked()
                    {
                        self.queue_root_open(ctx, kind);
                        ui.close();
                    }
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Load workspace…"))
                    .clicked()
                {
                    self.queue_root_open(ctx, open_files::PickerKind::WorkspaceDefaultDirectory);
                    ui.close();
                }
                if ui
                    .add_enabled(self.can_new_model(), egui::Button::new("New model"))
                    .clicked()
                {
                    self.bd_new_model();
                    ui.close();
                }
                self.generic_save_menu(ui);
                if ui
                    .add_enabled(
                        self.can_reload_script(),
                        egui::Button::new("Reload script from disk..."),
                    )
                    .clicked()
                {
                    self.request_script_reload();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        !self.busy && self.documents.iter().any(|d| d.dirty),
                        egui::Button::new("Save all scripts").shortcut_text("Ctrl+Alt+S"),
                    )
                    .clicked()
                {
                    self.begin_save_all_scripts();
                    ui.close();
                }
                ui.menu_button("Figures", |ui| self.figure_file_menu(ui));
                self.generic_close_menu(ui);
                ui.menu_button("Recent", |ui| {
                    let mut open = None;
                    if self.recent.is_empty() {
                        ui.label("No recent files");
                    }
                    for path in &self.recent {
                        if ui
                            .button(crate::path_label::display(path).to_string())
                            .clicked()
                        {
                            open = Some(path.clone());
                            ui.close();
                        }
                    }
                    if let Some(path) = open {
                        self.open_path(path);
                    }
                });
                if ui
                    .add_enabled(
                        !self.busy
                            && !self.has_startup_placeholder()
                            && self
                                .selection
                                .as_ref()
                                .is_some_and(|(i, r)| *i == self.active && !r.is_empty()),
                        egui::Button::new("Run selection · F9"),
                    )
                    .clicked()
                {
                    self.request_script_run(ctx, true);
                }
            });
            ui.menu_button("Workspace", |ui| {
                let available = !self.busy && !self.file_action_pending();
                let selected = self.workspace_selection_count();
                if ui
                    .add_enabled(
                        available && selected == 1,
                        egui::Button::new("Rename variable..."),
                    )
                    .clicked()
                {
                    self.begin_workspace_action(true, false);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        available && selected > 0,
                        egui::Button::new("Delete selected variables..."),
                    )
                    .clicked()
                {
                    self.begin_workspace_action(false, false);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        available && !self.variables.is_empty(),
                        egui::Button::new("Clear workspace..."),
                    )
                    .clicked()
                {
                    self.begin_workspace_action(false, true);
                    ui.close();
                }
                ui.separator();
                ui.add_enabled_ui(!self.main_busy(), |ui| {
                    ui.menu_button("Save workspace", |ui| self.workspace_save_formats(ui, ctx));
                    if ui.button("Import data\u{2026}").clicked() {
                        self.request_import_data();
                        ui.close();
                    }
                });
            });
            ui.menu_button("Tools", |ui| {
                if ui.button("Filter Designer").clicked() {
                    self.toolkits.open_tool(toolkits::Tool::Designer);
                    ui.close();
                }
                self.bd_tools_menu(ui);
                ui.separator();
                // N14: the app list scrolls inside the window instead of
                // running past the bottom of short screens.
                let max_h =
                    (ui.ctx().content_rect().bottom() - ui.next_widget_position().y - tokens::L)
                        .max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("tools_menu_apps")
                    .max_height(max_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        for kind in apps::AppKind::built() {
                            if ui.button(kind.label()).clicked() {
                                self.toolkits.open_tool(toolkits::Tool::App(kind));
                                ui.close();
                            }
                        }
                    });
            });
            ui.menu_button("Layout", |ui| {
                // The full sheet layout has 18 rows, five separators and
                // the popup frame. Match File's compact rows first, then
                // move the five presets into a submenu on shorter screens.
                let height = ui.ctx().content_rect().height();
                ui.spacing_mut().item_spacing.y = 0.;
                if height < 490. {
                    ui.spacing_mut().interact_size.y = 20.;
                    ui.spacing_mut().button_padding.y = 1.;
                }
                self.named_layout_menu(ui);
                ui.separator();
                self.pane_focus_menu(ui);
                ui.separator();
                self.desktop_scale_menu(ui);
                self.desktop_theme_menu(ui);
                self.workspace_position_menu(ui);
                ui.separator();
                if height < 420. {
                    ui.menu_button("Layout presets", |ui| self.layout_presets_menu(ui));
                } else {
                    self.layout_presets_menu(ui);
                }
                ui.separator();
                if ui
                    .button(if expanded { "Hide tools" } else { "Show tools" })
                    .on_hover_text("Collapse or expand the toolstrip")
                    .clicked()
                {
                    self.layout.toolstrip_collapsed = !self.layout.toolstrip_collapsed;
                    ui.close();
                }
                if workspace_dock::inspector::uses_sheet(self, ctx)
                    && ui
                        .selectable_label(self.navigation.inspector_open, "Workspace Inspector")
                        .clicked()
                {
                    self.navigation.inspector_open = !self.navigation.inspector_open;
                    ui.close();
                }
            });
        });
    }

    /// Right end of the top bar, laid out right to left: Help, Menu, Search
    /// and, when needed, App commands, Stop and the open queue. The queue
    /// note truncates at `floor` (x), the room kept for the mode tabs.
    fn top_bar_right(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        expanded: bool,
        pending: bool,
        floor: f32,
    ) {
        ui.spacing_mut().item_spacing.x = tokens::S;
        ui.add_space(tokens::XS);
        ui.style_mut().override_text_style = None;
        self.help_menu(ui);
        self.app_menu(ui, ctx, expanded);
        self.global_search_launcher(ui);
        // Without the action row the open app's commands live in a menu.
        if !expanded && let Some(tool) = self.docked_tool() {
            let busy = self.busy;
            ui.add_enabled_ui(!pending, |ui| {
                ui.menu_button("App commands", |ui| {
                    self.toolkits.app_commands(ui, tool, busy);
                });
            });
        }
        // Command and Editor show Stop in Run's slot.
        // Without the action row (tools hidden, short window) Stop stays here.
        let stop_in_row =
            expanded && matches!(self.mode(), modes::Mode::Command | modes::Mode::Editor);
        if ((self.busy && !stop_in_row)
            || self.folder_browser.navigating()
            || !self.open_queue.is_empty())
            && ui.button("Stop").clicked()
        {
            self.stop_work();
        }
        // Elided text shows in full on hover.
        let room = ui.available_rect_before_wrap().right() - floor;
        if !self.open_queue.is_empty() && room >= tokens::XL {
            ui.allocate_ui_with_layout(
                egui::vec2(room, tokens::TOP_BAR),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(format!(
                            "{} waiting · Ctrl+Shift+X to clear",
                            super::apps::count(self.open_queue.len(), "file")
                        ))
                        .truncate(),
                    )
                },
            );
        }
    }

    /// Top bar (40 px, surface 3: brand, mode switcher, search, Menu, Help)
    /// and the 36 px action row of the current mode (surface 2).
    pub(super) fn desktop_toolbar(&mut self, root: &mut egui::Ui, pending: bool) {
        let ctx = &root.ctx().clone();
        let expanded = !self.layout.toolstrip_collapsed && !tokens::short(ctx);
        let p = tokens::palette(ctx);
        // The search palette floats over the chrome without dimming or
        // disabling it: a click on a tab or action closes the palette.
        let pending = pending
            && (!self.global_search.is_open() || self.file_action_pending_without_global_search());
        // Over the action row the top bar's edge is a hairline; without the
        // row it borders the panes.
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(p.canvas))
            .exact_size(tokens::TOP_BAR)
            .show_edge(root, !expanded, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                // Chrome uses ghost buttons: no fill or outline until hovered.
                let widgets = &mut ui.visuals_mut().widgets;
                widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                widgets.inactive.bg_stroke = egui::Stroke::NONE;
                let bar = egui::vec2(ui.available_width(), tokens::TOP_BAR);
                ui.allocate_ui_with_layout(
                    bar,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(bar);
                        ui.spacing_mut().item_spacing.x = 0.;
                        let full = ui.max_rect();
                        // The right block (Help, Menu, Search, Stop) is laid out
                        // first; brand and mode tabs get only what it leaves.
                        // It is offered the room the full-width brand and tabs
                        // leave, so the search field shrinks before the tabs
                        // lose their labels; fixed-size items still overflow
                        // to the left and are measured below.
                        let left_full = tokens::M
                            + panels::brand_width(ui, true)
                            + tokens::XL
                            + modes::switcher_width(ui, true)
                            + tokens::S;
                        let right_rect = egui::Rect::from_min_max(
                            egui::pos2((full.left() + left_full).min(full.right()), full.top()),
                            full.right_bottom(),
                        );
                        let mut right = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(right_rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        // The open-queue note never takes the room of one
                        // tab ("More modes" at the narrowest).
                        let floor = full.left() + tokens::M + modes::icon_tab_width(ui) + tokens::S;
                        self.top_bar_right(&mut right, ctx, expanded, pending, floor);
                        let right_left = right.min_rect().left().min(full.right());
                        let left_rect = egui::Rect::from_min_max(
                            full.left_top(),
                            egui::pos2((right_left - tokens::S).max(full.left()), full.bottom()),
                        );
                        // Degrade in order: tab labels go (icons stay, label on
                        // hover), the brand's word mark, then the M; when not
                        // even the icon tabs fit, the last ones move into a
                        // "More modes" tab. No tab is ever clipped.
                        let room = left_rect.width() - tokens::M;
                        let brand_width = |brand: Option<bool>| {
                            brand.map_or(0., |word| panels::brand_width(ui, word) + tokens::XL)
                        };
                        let all = modes::Mode::ALL.len();
                        let (brand, labels, inline) = [
                            (Some(true), true),
                            (Some(true), false),
                            (Some(false), false),
                            (None, false),
                        ]
                        .into_iter()
                        .find(|&(brand, labels)| {
                            brand_width(brand) + modes::switcher_width(ui, labels) <= room
                        })
                        .map_or_else(
                            || (None, false, modes::inline_tabs(ui, room)),
                            |(brand, labels)| (brand, labels, all),
                        );
                        let mut left = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(left_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        // Even if the right block took nearly everything, the
                        // left never paints into it.
                        left.shrink_clip_rect(left_rect);
                        left.add_space(tokens::M);
                        if let Some(word_mark) = brand {
                            panels::brand(&mut left, word_mark);
                            left.add_space(tokens::XL);
                        }
                        left.add_enabled_ui(!pending, |ui| {
                            self.mode_switcher(ui, tokens::TOP_BAR, labels, inline);
                        });
                    },
                );
            });
        if !expanded {
            return;
        }
        egui::Panel::top("action_row")
            .frame(
                egui::Frame::new()
                    .fill(p.surface_sunken)
                    .inner_margin(egui::Margin::symmetric(tokens::S as i8, 0)),
            )
            .exact_size(tokens::ACTION_ROW)
            .show_pane(root, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let widgets = &mut ui.visuals_mut().widgets;
                widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                widgets.inactive.bg_stroke = egui::Stroke::NONE;
                let bar = egui::vec2(ui.available_width(), tokens::ACTION_ROW);
                ui.allocate_ui_with_layout(
                    bar,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(bar);
                        // Run and the folder claim the right end first.
                        let right = ui
                            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = tokens::S;
                                if self.mode() != modes::Mode::Command
                                    && tokens::toggle(
                                        ui,
                                        !self.navigation.drawer_collapsed,
                                        "Command drawer",
                                    )
                                    .clicked()
                                {
                                    self.navigation.drawer_collapsed =
                                        !self.navigation.drawer_collapsed;
                                    ctx.data_mut(|d| {
                                        d.remove::<egui::containers::panel::PanelState>(
                                            egui::Id::new("console"),
                                        )
                                    });
                                }
                                if self.mode() == modes::Mode::Figures && tokens::compact(ctx) {
                                    let key = egui::Id::new("figure_inspector_open");
                                    let open =
                                        ctx.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
                                    if tokens::toggle(ui, open, "Inspector").clicked() {
                                        ctx.data_mut(|d| d.insert_temp(key, !open));
                                    }
                                }
                                // Lit only while the sheet is on screen: the Variable
                                // Editor and file prompts hide it but keep the intent.
                                let sheet_shown = self.navigation.inspector_open
                                    && self.editing_variable.is_none()
                                    && !self.file_action_pending();
                                if workspace_dock::inspector::uses_sheet(self, ctx)
                                    && tokens::toggle(ui, sheet_shown, "Workspace")
                                        .on_hover_text("Inspector: Workspace and figure preview · Ctrl+F6 to focus Workspace")
                                        .clicked()
                                {
                                    self.navigation.inspector_open = !self.navigation.inspector_open;
                                }
                                // An empty script has nothing to run: no accent, no click.
                                let blank = self
                                    .documents
                                    .get(self.active)
                                    .is_none_or(|d| d.text.trim().is_empty());
                                let enabled =
                                    !self.busy && !self.has_startup_placeholder() && !blank;
                                // The one filled primary action of the screen;
                                // while a script runs Stop takes its slot.
                                let run_slot =
                                    matches!(self.mode(), modes::Mode::Command | modes::Mode::Editor);
                                if run_slot && self.busy {
                                    if ui
                                        .add(
                                            // A bordered button in a ghost row.
                                            egui::Button::new("Stop")
                                                .fill(tokens::palette(ctx).surface)
                                                .stroke(egui::Stroke::new(
                                                    1.,
                                                    tokens::palette(ctx).border,
                                                ))
                                                .min_size(egui::vec2(0., tokens::CONTROL)),
                                        )
                                        .on_hover_text("Stop the running script")
                                        .clicked()
                                    {
                                        self.stop_work();
                                    }
                                } else if run_slot
                                    && panels::primary_button(ui, "Run", "F5", enabled).clicked()
                                {
                                    self.request_script_run(ctx, false);
                                }
                                if self.mode() != modes::Mode::Apps
                                    && ctx.content_rect().width() >= tokens::SEARCH_ICON_WIDTH
                                {
                                    let crumb = panels::crumb(ui, &self.folder, self.debug_ui.paused);
                                    if crumb.clicked() && self.folder_browse_context(ctx) {
                                        self.queue_folder_browse(ctx);
                                    }
                                }
                                ui.min_rect().width()
                            })
                            .inner;
                        let left = egui::Rect::from_min_max(
                            ui.max_rect().min,
                            egui::pos2(
                                ui.max_rect().right() - right - tokens::L,
                                ui.max_rect().bottom(),
                            ),
                        );
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(left)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.add_enabled_ui(!pending, |ui| self.mode_actions(ui, ctx));
                            },
                        );
                    },
                );
            });
    }

    /// The action row of the current mode; groups that do not fit move into
    /// "More". Apps shows the open app's name and commands.
    fn mode_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let tab = match self.mode() {
            modes::Mode::Command | modes::Mode::Editor => ToolstripTab::Home,
            modes::Mode::Figures => ToolstripTab::Plots,
            modes::Mode::Apps => {
                let tool = self.docked_tool();
                let name = tool.map_or("Apps".to_owned(), |tool| self.toolkits.tab_label(tool));
                ui.add_space(tokens::XS);
                ui.label(
                    RichText::new(name)
                        .font(panels::semibold_font(ui, tokens::HEADING))
                        .color(tokens::palette(ctx).text),
                );
                ui.add_space(tokens::S);
                let commands = tool.is_some();
                if let Some(tool) = tool.filter(|_| commands) {
                    let busy = self.busy;
                    // "More" keeps its place at the right end of the commands.
                    let more = panels::strip_action_width(ui, "More") + tokens::S;
                    let rect = ui.available_rect_before_wrap();
                    let rect = egui::Rect::from_min_max(
                        rect.min,
                        egui::pos2((rect.right() - more).max(rect.left()), rect.bottom()),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        |ui| {
                            ui.set_clip_rect(ui.clip_rect().intersect(rect));
                            self.toolkits.app_commands(ui, tool, busy);
                        },
                    );
                } else {
                    ui.menu_button("Examples", |ui| self.examples_menu(ui));
                }
                ui.menu_button("More", |ui| {
                    // Commands clipped by a narrow row stay reachable here.
                    if let Some(tool) = tool {
                        let busy = self.busy;
                        ui.menu_button("App commands", |ui| {
                            self.toolkits.app_commands(ui, tool, busy);
                        });
                    }
                    if commands {
                        ui.menu_button("Examples", |ui| self.examples_menu(ui));
                    }
                    // Built apps join the two tools; unbuilt ones stay hidden.
                    let actions: Vec<Action> = [Action::FilterDesigner, Action::Simulation]
                        .into_iter()
                        .chain(apps::AppKind::built().map(Action::App))
                        .chain([
                            Action::FilteringExample,
                            Action::PlottingExample,
                            Action::ExamplesMenu,
                        ])
                        .collect();
                    self.toolstrip_menu_actions(ui, ctx, 0, &actions);
                });
                return;
            }
        };
        self.toolstrip_actions(ui, ctx, tab, false);
    }
}

// The production picker and save submission retain their original behavior.
fn workspace_save_path(folder: &std::path::Path) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(choice) = WORKSPACE_SAVE_CHOICE.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.as_mut().map(|(path, calls)| {
            *calls += 1;
            path.clone()
        })
    }) {
        return choice;
    }
    crate::file_dialogs::FileDialog::new()
        .set_directory(folder)
        .add_filter("MAT workspace", &["mat"])
        .set_file_name("workspace.mat")
        .save_file()
}

#[cfg(test)]
thread_local! {
    static WORKSPACE_SAVE_CHOICE: std::cell::RefCell<Option<(Option<PathBuf>, usize)>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
pub(super) struct WorkspaceSaveChoice;
#[cfg(test)]
impl WorkspaceSaveChoice {
    pub(super) fn calls(&self) -> usize {
        WORKSPACE_SAVE_CHOICE.with(|slot| slot.borrow().as_ref().unwrap().1)
    }
}
#[cfg(test)]
impl Drop for WorkspaceSaveChoice {
    fn drop(&mut self) {
        WORKSPACE_SAVE_CHOICE.with(|slot| *slot.borrow_mut() = None);
    }
}
#[cfg(test)]
pub(super) fn workspace_save_choice_for_test(path: Option<PathBuf>) -> WorkspaceSaveChoice {
    WORKSPACE_SAVE_CHOICE.with(|slot| {
        assert!(slot.borrow().is_none(), "Nested workspace picker override");
        *slot.borrow_mut() = Some((path, 0));
    });
    WorkspaceSaveChoice
}

#[cfg(test)]
mod complex_save_policy_tests {
    use super::*;
    #[test]
    fn whole_workspace_v73_accepts_complex_and_picker_cancel_preserves_workspace() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.variables.insert(
            "Z".into(),
            matrust::ComplexMatrix::from_column_vec(
                0,
                3,
                vec![],
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap()
            .into(),
        );
        assert!(Action::SaveWorkspaceV73.enabled(&app));
        assert!(Action::SaveWorkspace.enabled(&app));
        let before = app.variables["Z"].clone();
        let status = app.status.clone();
        let choice = workspace_save_choice_for_test(None);
        for frame in 0..=MENU_CLOSE_FRAMES {
            assert_eq!(choice.calls(), 0);
            crate::headless::run(&ctx, egui::RawInput::default(), |root| {
                if frame == 0 {
                    Action::SaveWorkspaceV73.invoke(&mut app, root.ctx());
                }
                app.finish_workspace_mat_save(root.ctx());
            });
        }
        assert_eq!(choice.calls(), 1);
        assert_eq!(app.status, status);
        assert!(!app.busy && before.same_snapshot(&app.variables["Z"]));
        app.busy = true;
        assert!(!Action::SaveWorkspace.enabled(&app) && !Action::SaveWorkspaceV73.enabled(&app));
    }
}

// One whole-workspace Save gesture; no workspace values or matrix samples copied.
#[derive(Default)]
pub(super) struct WorkspaceMatSave {
    action: Option<WorkspaceMatSaveAction>,
    finished: Option<(egui::ViewportId, u64)>,
    generation: u64,
    #[cfg(test)]
    pub(super) picker: Option<fn(&mut Workspace) -> Option<PathBuf>>,
    #[cfg(test)]
    pub(super) picker_calls: usize,
}
// The system dialog holds the interface thread. The frame of the click still
// shows the format menu and the next one replaces it on the screen, so the
// dialog opens in the frame after that.
pub(super) const MENU_CLOSE_FRAMES: u8 = 2;
struct WorkspaceMatSaveAction {
    stamp: (egui::ViewportId, u64),
    closing: u8,
    generation: u64,
    format: Action,
    document: u64,
    interaction: u64,
    focus: Option<egui::Id>,
    folder: PathBuf,
}
impl WorkspaceMatSaveAction {
    /// True when an earlier pass of this frame has already counted it: egui lays
    /// a frame out again when something asks for it.
    fn waits_for_next_frame(&self, ctx: &egui::Context) -> bool {
        self.stamp == (ctx.viewport_id(), ctx.cumulative_frame_nr() + 1)
    }
}
impl Workspace {
    fn workspace_mat_save_context(&self, ctx: &egui::Context) -> bool {
        ctx.viewport_id() == egui::ViewportId::ROOT
            && ctx.input(|input| input.focused && !input.viewport().close_requested())
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
            && !self.busy
            && !self.file_action_pending()
            && self.open_queue.is_empty()
            && !self.folder_browser.navigating()
            && !self.recovering_session
            && !self.recovery_blocked
            && !self.allow_close
    }
    fn valid_workspace_mat_save(
        &self,
        ctx: &egui::Context,
        action: &WorkspaceMatSaveAction,
    ) -> bool {
        self.workspace_mat_save_context(ctx)
            && !egui::Popup::is_any_open(ctx)
            && (action.stamp == (ctx.viewport_id(), ctx.cumulative_frame_nr())
                || action.waits_for_next_frame(ctx))
            && action.generation == self.workspace_mat_save.generation
            && action.document == self.documents[self.active].id
            && action.interaction == self.document_save.interaction_generation()
            && ctx.memory(|memory| {
                // A closing menu takes the focus of its own item with it.
                let focused = memory.focused();
                action.focus == focused || focused.is_none()
            })
            && action.folder == self.folder
    }
    fn queue_workspace_mat_save(&mut self, ctx: &egui::Context, format: Action) {
        let stamp = (ctx.viewport_id(), ctx.cumulative_frame_nr());
        // The clicked menu may still be unwinding here. Final admission requires
        // it closed; Global search already closes its own popup before invoking.
        if !matches!(format, Action::SaveWorkspace | Action::SaveWorkspaceV73)
            || !self.workspace_mat_save_context(ctx)
            || self.workspace_mat_save.action.is_some()
            || self.workspace_mat_save.finished == Some(stamp)
        {
            return;
        }
        self.workspace_mat_save.action = Some(WorkspaceMatSaveAction {
            stamp,
            closing: MENU_CLOSE_FRAMES,
            generation: self.workspace_mat_save.generation,
            format,
            document: self.documents[self.active].id,
            interaction: self.document_save.interaction_generation(),
            focus: ctx.memory(|memory| memory.focused()),
            folder: self.folder.clone(),
        });
    }
    pub(super) fn cancel_workspace_mat_save(&mut self) {
        self.workspace_mat_save.generation = self.workspace_mat_save.generation.wrapping_add(1);
        if let Some(action) = self.workspace_mat_save.action.take() {
            self.workspace_mat_save.finished = Some(action.stamp);
        }
    }
    pub(super) fn observe_workspace_mat_save(&mut self, ctx: &egui::Context) {
        // Observe foreign ownership before widget painting can surrender its focus.
        if self
            .workspace_mat_save
            .action
            .as_ref()
            .is_some_and(|action| !self.valid_workspace_mat_save(ctx, action))
        {
            self.cancel_workspace_mat_save();
        }
    }
    fn pick_workspace_mat_save(&mut self) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(picker) = self.workspace_mat_save.picker {
            self.workspace_mat_save.picker_calls += 1;
            return picker(self);
        }
        workspace_save_path(&self.folder)
    }
    pub(super) fn finish_workspace_mat_save(&mut self, ctx: &egui::Context) {
        if ctx.will_discard() {
            return;
        }
        let Some(mut action) = self.workspace_mat_save.action.take() else {
            return;
        };
        if action.waits_for_next_frame(ctx) && self.valid_workspace_mat_save(ctx, &action) {
            self.workspace_mat_save.action = Some(action);
            return;
        }
        if action.closing > 0 && self.valid_workspace_mat_save(ctx, &action) {
            action.closing -= 1;
            action.stamp.1 += 1;
            self.workspace_mat_save.action = Some(action);
            ctx.request_repaint();
            return;
        }
        // Consume before the picker, including Cancel and any later discarded pass.
        self.workspace_mat_save.finished = Some(action.stamp);
        if !self.valid_workspace_mat_save(ctx, &action) {
            return;
        }
        if let Some(path) = self.pick_workspace_mat_save()
            && self.valid_workspace_mat_save(ctx, &action)
        {
            // The sole Engine worker is idle; submit marks busy synchronously.
            // No intervening workspace-mutating job can pass these final guards.
            self.submit(if action.format == Action::SaveWorkspaceV73 {
                Job::SaveWorkspaceV73(path)
            } else {
                Job::SaveWorkspace(path)
            });
        }
    }
}
