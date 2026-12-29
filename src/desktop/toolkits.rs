use super::tokens;
use eframe::egui;
use matrust::simulation::Block;
use std::path::PathBuf;
#[path = "designer_preview.rs"]
mod designer_preview;

pub enum Action {
    Script(String),
    /// App Export: publish only after the complete script succeeds.
    ExportScript(String),
    /// An app's "Apply to figure": the same rule, and the figures change.
    ApplyAppScript(String),
    ExportVolumeSettings(Box<super::apps::volume_viewer::LabelSettingsExport>),
    /// A Filter Designer Apply script, published only if it completes.
    Apply(String),
    /// Add a designed filter block (block, summary) to the Block Diagram tool.
    FilterBlock(Block, String),
    ChooseDesignSave(super::filter_spec::Spec),
    StopWork,
    /// Generate script: the app's saved script (header + script), written
    /// through the Filter Designer's save path once a file is chosen.
    SaveAppScript(super::apps::AppKind, String),
    CloseAppDesigner,
    SaveVolumeScript(
        String,
        Option<matrust::Array>,
        Option<(String, matrust::Array)>,
    ),
}
/// Tone of an app's status-bar text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppStatus {
    Plain,
    Success,
    Error,
}
impl AppStatus {
    pub fn color(self, ctx: &egui::Context) -> egui::Color32 {
        let p = tokens::palette(ctx);
        match self {
            Self::Plain => p.text_muted,
            Self::Success => p.success,
            Self::Error => p.error,
        }
    }
}
/// Tools shown as closable tabs in the main work area: the built-in tools
/// and the framework apps (`apps.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Designer,
    /// The engine's block diagrams (`bd_view.rs`).
    BlockDiagram,
    App(super::apps::AppKind),
}
impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Designer => "Filter Designer",
            Self::BlockDiagram => "Block Diagram",
            Self::App(kind) => kind.label(),
        }
    }
}
/// One toolkit pass: the same-frame edit guard and the action chosen so far.
pub struct Pass {
    node_edit_interactive: bool,
    action: Option<Action>,
}
pub struct Toolkits {
    pub designer_open: bool,
    /// The Block Diagram tab: its open flag and view.
    pub bd: super::bd_view::BdView,
    // Opening order; a reopened tool moves to the end like an editor tab.
    tab_order: Vec<Tool>,
    /// The framework apps: open state, inputs and private runs.
    pub(super) apps: super::apps::Apps,
    selected_tool: Option<Tool>,
    tab_region: Option<(Tool, egui::Rect, egui::LayerId)>,
    spec: super::filter_spec::Spec,
    saving_design: bool,
    /// Workspace signal the Apply buttons filter.
    input: String,
    view: designer_preview::View,
    preview: designer_preview::Cache,
    last_node_edit_frame: Option<u64>,
    // An app command clicked in the Apps action row, handled with this frame's pass.
    row_action: Option<Action>,
    /// Someone asked for an app: its window comes to the front.
    pub raise_window: bool,
    pub message: String,
}

impl Default for Toolkits {
    fn default() -> Self {
        Self {
            designer_open: false,
            bd: Default::default(),
            tab_order: vec![Tool::Designer, Tool::BlockDiagram],
            apps: Default::default(),
            selected_tool: None,
            tab_region: None,
            spec: Default::default(),
            saving_design: false,
            input: "x".into(),
            view: designer_preview::View::Magnitude,
            preview: Default::default(),
            last_node_edit_frame: None,
            row_action: None,
            raise_window: false,
            message: String::new(),
        }
    }
}
impl Toolkits {
    pub fn is_open(&self, tool: Tool) -> bool {
        match tool {
            Tool::Designer => self.designer_open,
            Tool::BlockDiagram => self.bd.open,
            Tool::App(kind) => self.apps.is_open(kind),
        }
    }
    /// Adds the tool's tab if missing and selects it.
    pub fn open_tool(&mut self, tool: Tool) {
        if let Tool::App(kind) = tool
            && !kind.is_built()
        {
            return;
        }
        if !self.is_open(tool) {
            self.tab_order.retain(|t| *t != tool);
            self.tab_order.push(tool);
        }
        match tool {
            Tool::Designer => self.designer_open = true,
            Tool::BlockDiagram => self.bd.open = true,
            Tool::App(kind) => self.apps.open(kind),
        }
        self.selected_tool = Some(tool);
        self.raise_window = true;
    }
    /// Open tabs for the session layout; `None` when no tool is open.
    pub fn tab_layout(&self) -> Option<matrust::session::ToolTabs> {
        let convert = |tool| match tool {
            Tool::Designer => Some(matrust::session::ToolTab::Designer),
            Tool::BlockDiagram => Some(matrust::session::ToolTab::BlockDiagram),
            Tool::App(kind) => Some(kind.tab()),
        };
        let open: matrust::session::ToolTabList = self.tabs().filter_map(convert).collect();
        (!open.is_empty()).then(|| matrust::session::ToolTabs {
            open,
            selected: self.selected_tool().and_then(convert),
        })
    }
    /// Reopens the saved tabs in their order; the shown tool is returned.
    /// Legacy `ToolTab::Model` entries map to `Tool::BlockDiagram`; a saved
    /// app that is not built here is skipped.
    pub fn restore_tab_layout(&mut self, tabs: Option<matrust::session::ToolTabs>) -> Option<Tool> {
        let convert = |tool| match tool {
            matrust::session::ToolTab::Designer => Some(Tool::Designer),
            matrust::session::ToolTab::Model | matrust::session::ToolTab::BlockDiagram => {
                Some(Tool::BlockDiagram)
            }
            app => super::apps::AppKind::from_tab(app)
                .filter(|kind| kind.is_built())
                .map(Tool::App),
        };
        let tabs = tabs?;
        for tool in tabs.open.iter().filter_map(convert) {
            self.open_tool(tool);
        }
        self.deselect_tool();
        let selected = tabs.selected.and_then(convert);
        if let Some(tool) = selected {
            self.select_tool(tool);
        }
        self.raise_window = false;
        selected
    }
    /// Open tool tabs in opening order.
    pub fn tabs(&self) -> impl Iterator<Item = Tool> + '_ {
        self.tab_order
            .iter()
            .copied()
            .filter(|tool| self.is_open(*tool))
    }
    /// Tab label; an unsaved diagram or App Designer form carries a `*` marker.
    pub fn tab_label(&self, tool: Tool) -> String {
        if (tool == Tool::BlockDiagram && self.bd.is_dirty())
            || (tool == Tool::App(super::apps::AppKind::AppDesigner)
                && self.apps.app_designer.is_dirty())
        {
            format!("{} *", tool.label())
        } else {
            tool.label().into()
        }
    }
    pub fn selected_tool(&self) -> Option<Tool> {
        self.selected_tool.filter(|tool| self.is_open(*tool))
    }
    pub fn select_tool(&mut self, tool: Tool) {
        if self.is_open(tool) {
            self.selected_tool = Some(tool);
        }
    }
    /// The documents (Command, Editor, Figure) own the main area again.
    pub fn deselect_tool(&mut self) {
        self.selected_tool = None;
    }
    /// Closes a tool tab; open models remain loaded in the engine Registry.
    pub fn close_tool(&mut self, tool: Tool) {
        match tool {
            Tool::Designer => {
                self.designer_open = false;
                self.tool_closed(Tool::Designer);
            }
            Tool::BlockDiagram => {
                self.bd.open = false;
                self.tool_closed(tool);
            }
            Tool::App(kind) => {
                self.apps.close(kind);
                self.tool_closed(tool);
            }
        }
    }
    // A closed selected tab hands the area to the other open tool, else the documents.
    fn tool_closed(&mut self, tool: Tool) {
        if self.selected_tool == Some(tool) {
            let next = self.tabs().next();
            self.selected_tool = next;
        }
    }
    pub fn open_designer_demo(&mut self, iir: bool) {
        use super::filter_spec::{Method, Response};
        self.open_tool(Tool::Designer);
        if iir {
            self.spec.set_response(Response::Lowpass);
            self.spec.set_method(Method::Butterworth);
            self.spec.minimum = false;
            self.spec.order = 6;
        }
    }
    pub(super) fn open_iir_capture(&mut self, case: super::screenshot_options::IirDesignerCase) {
        use super::filter_spec::{Method, Units};
        self.open_designer_demo(true);
        let (response, order) = case.settings();
        self.spec.set_units(Units::Hz);
        self.spec.fs = 1000.;
        self.spec.set_response(response);
        self.spec.set_method(Method::Butterworth);
        self.spec.minimum = false;
        self.spec.order = order;
        self.spec.fc = [100., 200.];
    }
    pub(super) fn selected_save_design(&self) -> &super::filter_spec::Spec {
        &self.spec
    }
    #[cfg(test)]
    pub(super) fn spec_mut(&mut self) -> &mut super::filter_spec::Spec {
        &mut self.spec
    }
    /// The background preview has finished (Add to block model needs it).
    #[cfg(test)]
    pub(super) fn preview_done(&self) -> bool {
        self.preview.result().is_some()
    }
    pub(super) fn design_save_available(&self) -> bool {
        self.designer_open && !self.saving_design && self.spec.problems().is_empty()
    }
    pub(super) fn begin_design_save(&mut self, summary: String) -> matrust::Result<()> {
        if self.saving_design {
            return Err("A filter operation is already pending".into());
        }
        self.saving_design = true;
        self.message = format!("Saving {summary} script...");
        Ok(())
    }
    pub(super) fn finish_design_save(&mut self, result: matrust::Result<PathBuf>) {
        self.saving_design = false;
        self.message = match result {
            Ok(path) => format!("Saved {}", crate::path_label::display(&path)),
            Err(error) => error,
        };
    }
    /// The design script plus a response plot: what the capture and demo
    /// startups run in the console.
    pub(super) fn preview_script(&self) -> matrust::Result<String> {
        let script = self.spec.script()?;
        let [first, second] = self.spec.outputs();
        let call = if first == "sos" {
            // g scales the first section; one section is passed as b, a.
            "s = sos; s(1, 1:3) = g*s(1, 1:3);\n\
             if size(s, 1) == 1, freqz(s(1:3), s(4:6), 1024), else, freqz(s, 1024), end"
                .to_owned()
        } else {
            format!("freqz({first}, {second}, 1024)")
        };
        Ok(format!("{script}\n{call}; title('{}');", self.spec.title()))
    }
    #[cfg(test)]
    pub(super) fn designer_region(&self) -> Option<egui::Rect> {
        self.tab_region
            .filter(|(tool, ..)| *tool == Tool::Designer)
            .map(|(_, rect, _)| rect)
    }
    #[cfg(test)]
    pub(super) fn bd_region(&self) -> Option<egui::Rect> {
        self.tab_region
            .filter(|(tool, ..)| *tool == Tool::BlockDiagram)
            .map(|(_, rect, _)| rect)
    }

    /// Starts one pass. A repeated pass in the same frame does not edit nodes again.
    pub(super) fn begin_pass(&mut self, ctx: &egui::Context) -> Pass {
        let frame = ctx.cumulative_frame_nr();
        let node_edit_interactive = self.last_node_edit_frame != Some(frame);
        self.last_node_edit_frame = Some(frame);
        self.tab_region = None;
        Pass {
            node_edit_interactive,
            action: None,
        }
    }

    /// Paints `tool` into the main work area; its content scrolls when the area is small.
    pub(super) fn tab_ui(&mut self, ui: &mut egui::Ui, tool: Tool, busy: bool, pass: &mut Pass) {
        let region = ui
            .available_rect_before_wrap()
            .intersect(ui.ctx().content_rect());
        self.tab_region = Some((tool, region, ui.layer_id()));
        let interactive = pass.node_edit_interactive;
        match tool {
            Tool::Designer => self.designer_ui(ui, busy, interactive, &mut pass.action),
            Tool::BlockDiagram => self.bd.ui(ui),
            Tool::App(kind) => self.apps.ui(ui, kind, busy, &mut pass.action),
        }
    }

    /// Apps action row: the open app's commands, then its Stop or last message.
    /// Called before the frame's pass; the click is handled by `finish_pass`.
    pub(super) fn app_commands(&mut self, ui: &mut egui::Ui, tool: Tool, busy: bool) {
        let interactive = self.last_node_edit_frame != Some(ui.ctx().cumulative_frame_nr());
        let mut action = None;
        self.app_commands_with(ui, tool, busy, interactive, &mut action);
        if action.is_some() {
            self.row_action = action;
        }
    }

    /// The open app's status for the status bar: design summary or diagram status.
    pub(super) fn app_status(&mut self, tool: Tool, _busy: bool) -> Option<(String, AppStatus)> {
        match tool {
            Tool::Designer => Some(match self.spec.problems().into_iter().next() {
                None => (self.spec.title(), AppStatus::Plain),
                Some((_, message)) => (message, AppStatus::Error),
            }),
            Tool::BlockDiagram => Some((self.bd.status(), AppStatus::Plain)),
            Tool::App(kind) => self.apps.status(kind),
        }
    }

    fn app_commands_with(
        &mut self,
        ui: &mut egui::Ui,
        tool: Tool,
        busy: bool,
        interactive: bool,
        action: &mut Option<Action>,
    ) {
        ui.spacing_mut().interact_size.y = tokens::CONTROL;
        match tool {
            Tool::Designer => self.designer_commands(ui, busy, interactive, action),
            Tool::BlockDiagram => {}
            Tool::App(kind) => self.apps.commands(ui, kind),
        }
    }

    /// Standalone host: the selected (else first open) tool fills the viewport,
    /// under a 36 px row standing in for the desktop's Apps action row.
    #[cfg(test)]
    pub fn ui(&mut self, ctx: &egui::Context, busy: bool) -> Option<Action> {
        let mut pass = self.begin_pass(ctx);
        if let Some(tool) = self.selected_tool().or_else(|| self.tabs().next()) {
            let mut host = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("toolkit_host"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            egui::CentralPanel::default().show(&mut host, |ui| {
                let region = ui
                    .available_rect_before_wrap()
                    .intersect(ui.ctx().content_rect());
                let layer = ui.layer_id();
                // A 24 px line standing in for the desktop status bar.
                if let Some((text, status)) = self.app_status(tool, busy) {
                    egui::Panel::bottom("toolkit_host_status")
                        .exact_size(24.)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(text).color(status.color(ui.ctx())));
                        });
                }
                {
                    let interactive = pass.node_edit_interactive;
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 36.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| self.app_commands_with(ui, tool, busy, interactive, &mut pass.action),
                    );
                }
                self.tab_ui(ui, tool, busy, &mut pass);
                self.tab_region = Some((tool, region, layer));
            });
        }
        self.finish_pass(ctx, pass)
    }

    /// Finishes the toolkit pass, returning the action chosen in this frame.
    pub(super) fn finish_pass(&mut self, _ctx: &egui::Context, pass: Pass) -> Option<Action> {
        let row = self.row_action.take();
        pass.action.or(row)
    }
}

#[cfg(test)]
#[path = "toolkit_window_tests.rs"]
mod window_tests;

#[path = "designer_ui.rs"]
mod designer_ui;
#[cfg(test)]
#[path = "designer_ui_tests.rs"]
mod designer_ui_tests;

#[cfg(test)]
mod iir_capture_state_tests {
    use super::*;
    use crate::screenshot_options::IirDesignerCase;
    #[test]
    fn iir_capture_sets_bounded_design_without_model_or_file_actions() {
        let mut tools = Toolkits {
            input: "retained_input".into(),
            ..Default::default()
        };
        for case in [
            IirDesignerCase::Bandpass1,
            IirDesignerCase::Bandpass20,
            IirDesignerCase::Bandstop1,
            IirDesignerCase::Bandstop20,
        ] {
            tools.open_iir_capture(case);
            let (response, order) = case.settings();
            assert!(tools.designer_open && tools.spec.method.iir());
            assert_eq!((tools.spec.response, tools.spec.order), (response, order));
            assert_eq!((tools.spec.fs, tools.spec.fc), (1000., [100., 200.]));
            assert!(
                tools.spec.problems().is_empty(),
                "{:?}",
                tools.spec.problems()
            );
            assert!(
                tools
                    .preview_script()
                    .unwrap()
                    .contains(&format!("butter({order}, "))
            );
            assert_eq!(tools.input, "retained_input");
            assert!(!tools.saving_design);
        }
    }
}
