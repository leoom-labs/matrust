//! Stateflow chart object model (stage 5 piece `s5a`).
//!
//! Pure data representation of a Stateflow chart: chart properties, states,
//! transitions, junctions, data (`Input`, `Output`, `Local`, `Parameter`,
//! `Constant`, `Temporary`), events (`Input`, `Output`, `Local`), graphical
//! functions, and embedded MATLAB functions. Serializes directly to/from JSON
//! inside `.mrsim` diagram files.
use super::super::library::{MAX_PORTS, PortCounts};
use crate::syntax;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Unique 1-based identifier of an object within a single [`ChartModel`].
pub type SfId = u32;

/// Upper bounds keeping one chart bounded and safe.
pub const MAX_STATES: usize = 1024;
pub const MAX_TRANSITIONS: usize = 4096;
pub const MAX_JUNCTIONS: usize = 2048;
pub const MAX_DATA: usize = 1024;
pub const MAX_EVENTS: usize = 256;
pub const MAX_FUNCTIONS: usize = 256;
pub const MAX_LABEL_BYTES: usize = 65_536;
pub const MAX_NAME_BYTES: usize = 1024;
pub const MAX_HIERARCHY_DEPTH: usize = 128;

/// State or chart decomposition mode (`EXCLUSIVE_OR` vs `PARALLEL_AND`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decomposition {
    #[default]
    #[serde(rename = "EXCLUSIVE_OR")]
    ExclusiveOr,
    #[serde(rename = "PARALLEL_AND")]
    ParallelAnd,
}

impl Decomposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExclusiveOr => "EXCLUSIVE_OR",
            Self::ParallelAnd => "PARALLEL_AND",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "EXCLUSIVE_OR" | "OR" => Ok(Self::ExclusiveOr),
            "PARALLEL_AND" | "AND" => Ok(Self::ParallelAnd),
            _ => Err(format!(
                "invalid Decomposition '{}': use 'EXCLUSIVE_OR' or 'PARALLEL_AND'",
                text.trim()
            )),
        }
    }
}

/// Chart action language (MatRust supports MATLAB action language only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionLanguage {
    #[default]
    #[serde(rename = "MATLAB")]
    Matlab,
}

impl ActionLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matlab => "MATLAB",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().eq_ignore_ascii_case("MATLAB") {
            Ok(Self::Matlab)
        } else {
            Err(format!(
                "ActionLanguage '{}' is not supported: MatRust Stateflow charts support 'MATLAB' only",
                text.trim()
            ))
        }
    }
}

/// How the chart updates during simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartUpdate {
    #[default]
    #[serde(rename = "INHERITED")]
    Inherited,
    #[serde(rename = "DISCRETE")]
    Discrete,
    #[serde(rename = "CONTINUOUS")]
    Continuous,
}

impl ChartUpdate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherited => "INHERITED",
            Self::Discrete => "DISCRETE",
            Self::Continuous => "CONTINUOUS",
        }
    }

    /// Dialog display form matching Simulink/Stateflow chart properties.
    pub fn dialog_str(self) -> &'static str {
        match self {
            Self::Inherited => "Inherited",
            Self::Discrete => "Discrete",
            Self::Continuous => "Continuous",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "INHERITED" => Ok(Self::Inherited),
            "DISCRETE" => Ok(Self::Discrete),
            "CONTINUOUS" => Ok(Self::Continuous),
            _ => Err(format!(
                "invalid ChartUpdate '{}': use 'Inherited', 'Discrete', or 'Continuous'",
                text.trim()
            )),
        }
    }
}

/// Behaviour when super-step semantics hits `NonTerminalMaxIterations`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnstableBehavior {
    #[default]
    #[serde(rename = "Throw Error")]
    ThrowError,
    #[serde(rename = "Proceed")]
    Proceed,
}

impl UnstableBehavior {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThrowError => "Throw Error",
            Self::Proceed => "Proceed",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "throw error" | "error" => Ok(Self::ThrowError),
            "proceed" => Ok(Self::Proceed),
            _ => Err(format!(
                "invalid NonTerminalUnstableBehavior '{}': use 'Throw Error' or 'Proceed'",
                text.trim()
            )),
        }
    }
}

/// Scope of a Stateflow data item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataScope {
    Input,
    Output,
    #[default]
    Local,
    Parameter,
    Constant,
    Temporary,
}

impl DataScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::Local => "Local",
            Self::Parameter => "Parameter",
            Self::Constant => "Constant",
            Self::Temporary => "Temporary",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "input" => Ok(Self::Input),
            "output" => Ok(Self::Output),
            "local" => Ok(Self::Local),
            "parameter" => Ok(Self::Parameter),
            "constant" => Ok(Self::Constant),
            "temporary" => Ok(Self::Temporary),
            _ => Err(format!(
                "invalid Data Scope '{}': use 'Input', 'Output', 'Local', 'Parameter', 'Constant', or 'Temporary'",
                text.trim()
            )),
        }
    }
}

/// Update method of a local data item (`DISCRETE` or `CONTINUOUS` for `_dot` states).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataUpdateMethod {
    #[default]
    #[serde(rename = "DISCRETE")]
    Discrete,
    #[serde(rename = "CONTINUOUS")]
    Continuous,
}

impl DataUpdateMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discrete => "DISCRETE",
            Self::Continuous => "CONTINUOUS",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "DISCRETE" => Ok(Self::Discrete),
            "CONTINUOUS" => Ok(Self::Continuous),
            _ => Err(format!(
                "invalid Data UpdateMethod '{}': use 'DISCRETE' or 'CONTINUOUS'",
                text.trim()
            )),
        }
    }
}

/// Scope of a Stateflow event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventScope {
    Input,
    Output,
    #[default]
    Local,
}

impl EventScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::Local => "Local",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "input" => Ok(Self::Input),
            "output" => Ok(Self::Output),
            "local" => Ok(Self::Local),
            _ => Err(format!(
                "invalid Event Scope '{}': use 'Input', 'Output', or 'Local'",
                text.trim()
            )),
        }
    }
}

/// Trigger edge/kind of an Input or Output Stateflow event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventTrigger {
    #[default]
    Rising,
    Falling,
    Either,
    #[serde(rename = "Function call")]
    FunctionCall,
}

impl EventTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rising => "Rising",
            Self::Falling => "Falling",
            Self::Either => "Either",
            Self::FunctionCall => "Function call",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "rising" | "rising edge" => Ok(Self::Rising),
            "falling" | "falling edge" => Ok(Self::Falling),
            "either" | "either edge" => Ok(Self::Either),
            "function call" | "function-call" | "functioncall" => Ok(Self::FunctionCall),
            _ => Err(format!(
                "invalid Event Trigger '{}': use 'Rising', 'Falling', 'Either', or 'Function call'",
                text.trim()
            )),
        }
    }
}

/// Kind of a Stateflow junction (`CONNECTIVE` or shallow `HISTORY`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JunctionType {
    #[default]
    #[serde(rename = "CONNECTIVE")]
    Connective,
    #[serde(rename = "HISTORY")]
    History,
}

impl JunctionType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connective => "CONNECTIVE",
            Self::History => "HISTORY",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "CONNECTIVE" => Ok(Self::Connective),
            "HISTORY" => Ok(Self::History),
            _ => Err(format!(
                "invalid Junction Type '{}': use 'CONNECTIVE' or 'HISTORY'",
                text.trim()
            )),
        }
    }
}

/// A Stateflow state inside a chart (or nested inside a parent superstate).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfState {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    pub name: String,
    #[serde(default)]
    pub label_string: String,
    #[serde(default)]
    pub decomposition: Decomposition,
    #[serde(default = "default_exec_order")]
    pub execution_order: u32,
    /// `[x, y, width, height]` in chart canvas coordinates.
    #[serde(default = "default_state_pos")]
    pub position: [f64; 4],
}

/// A Stateflow transition (default when `source` is `None`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfTransition {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    #[serde(default)]
    pub source: Option<SfId>,
    #[serde(default)]
    pub destination: Option<SfId>,
    #[serde(default)]
    pub label_string: String,
    #[serde(default = "default_exec_order")]
    pub execution_order: u32,
    #[serde(default)]
    pub source_o_clock: f64,
    #[serde(default)]
    pub destination_o_clock: f64,
    #[serde(default)]
    pub mid_point: [f64; 2],
    #[serde(default)]
    pub label_position: [f64; 4],
}

/// A Stateflow connective or shallow history junction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfJunction {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    #[serde(default)]
    pub kind: JunctionType,
    /// `[center_x, center_y, radius]` in chart canvas coordinates.
    #[serde(default = "default_junction_pos")]
    pub position: [f64; 3],
}

/// A Stateflow chart/state/function data item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfData {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    pub name: String,
    #[serde(default)]
    pub scope: DataScope,
    /// 1-based port index on the Chart block for chart-level `Input`/`Output` data.
    #[serde(default)]
    pub port: Option<u32>,
    #[serde(default = "default_data_type")]
    pub data_type: String,
    #[serde(default)]
    pub size: String,
    #[serde(default)]
    pub initial_value: String,
    #[serde(default)]
    pub update_method: DataUpdateMethod,
}

/// A Stateflow chart/state event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfEvent {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    pub name: String,
    #[serde(default)]
    pub scope: EventScope,
    #[serde(default)]
    pub trigger: EventTrigger,
    /// 1-based port index for `Input`/`Output` events.
    #[serde(default)]
    pub port: Option<u32>,
}

/// A Stateflow graphical function (`Stateflow.Function`, executed in `s5h`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfFunction {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    pub name: String,
    #[serde(default)]
    pub label_string: String,
    #[serde(default = "default_state_pos")]
    pub position: [f64; 4],
}

/// A MATLAB function inside a Stateflow chart (`Stateflow.EMFunction`, `s5h`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SfEmFunction {
    pub id: SfId,
    #[serde(default)]
    pub parent_id: Option<SfId>,
    pub name: String,
    #[serde(default)]
    pub script: String,
    #[serde(default = "default_state_pos")]
    pub position: [f64; 4],
}

fn default_exec_order() -> u32 {
    1
}
fn default_state_pos() -> [f64; 4] {
    [40.0, 40.0, 140.0, 90.0]
}
fn default_junction_pos() -> [f64; 3] {
    [100.0, 100.0, 7.0]
}
fn default_data_type() -> String {
    "double".to_string()
}
fn default_true() -> bool {
    true
}
fn default_max_iter() -> u32 {
    1000
}
fn default_sample_time() -> String {
    "-1".to_string()
}
fn default_next_id() -> SfId {
    2
}
fn default_chart_id() -> SfId {
    1
}

/// Complete serializable Stateflow chart attached to a Chart `BlockRec`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChartModel {
    #[serde(default = "default_chart_id")]
    pub id: SfId,
    pub name: String,
    #[serde(default)]
    pub decomposition: Decomposition,
    #[serde(default)]
    pub action_language: ActionLanguage,
    #[serde(default)]
    pub chart_update: ChartUpdate,
    #[serde(default = "default_sample_time")]
    pub sample_time: String,
    #[serde(default)]
    pub execute_at_initialization: bool,
    #[serde(default = "default_true")]
    pub enable_zero_crossing: bool,
    #[serde(default)]
    pub enable_non_terminal_states: bool,
    #[serde(default = "default_max_iter")]
    pub non_terminal_max_iterations: u32,
    #[serde(default)]
    pub non_terminal_unstable_behavior: UnstableBehavior,
    #[serde(default = "default_next_id")]
    pub next_id: SfId,
    #[serde(default)]
    pub states: Vec<SfState>,
    #[serde(default)]
    pub transitions: Vec<SfTransition>,
    #[serde(default)]
    pub junctions: Vec<SfJunction>,
    #[serde(default)]
    pub data: Vec<SfData>,
    #[serde(default)]
    pub events: Vec<SfEvent>,
    #[serde(default)]
    pub functions: Vec<SfFunction>,
    #[serde(default)]
    pub em_functions: Vec<SfEmFunction>,
}

impl Default for ChartModel {
    fn default() -> Self {
        Self::new("Chart")
    }
}

impl ChartModel {
    /// Creates an empty Stateflow chart with default properties.
    pub fn new(name: &str) -> Self {
        Self {
            id: 1,
            name: name.to_string(),
            decomposition: Decomposition::ExclusiveOr,
            action_language: ActionLanguage::Matlab,
            chart_update: ChartUpdate::Inherited,
            sample_time: "-1".to_string(),
            execute_at_initialization: false,
            enable_zero_crossing: true,
            enable_non_terminal_states: false,
            non_terminal_max_iterations: 1000,
            non_terminal_unstable_behavior: UnstableBehavior::ThrowError,
            next_id: 2,
            states: Vec::new(),
            transitions: Vec::new(),
            junctions: Vec::new(),
            data: Vec::new(),
            events: Vec::new(),
            functions: Vec::new(),
            em_functions: Vec::new(),
        }
    }

    /// Allocates the next unique ID within this chart.
    pub fn alloc_id(&mut self) -> SfId {
        let id = self.next_id.max(2);
        self.next_id = id.saturating_add(1);
        id
    }

    /// Ensures `next_id` is strictly larger than every existing ID in the chart.
    pub fn repair_next_id(&mut self) {
        let mut max_id = self.id.max(1);
        for s in &self.states {
            max_id = max_id.max(s.id);
        }
        for t in &self.transitions {
            max_id = max_id.max(t.id);
        }
        for j in &self.junctions {
            max_id = max_id.max(j.id);
        }
        for d in &self.data {
            max_id = max_id.max(d.id);
        }
        for e in &self.events {
            max_id = max_id.max(e.id);
        }
        for f in &self.functions {
            max_id = max_id.max(f.id);
        }
        for f in &self.em_functions {
            max_id = max_id.max(f.id);
        }
        if self.next_id <= max_id {
            self.next_id = max_id.saturating_add(1);
        }
    }

    /// Adds a state and assigns a fresh ID (and next sibling `execution_order`
    /// if `execution_order == 0`).
    pub fn add_state(&mut self, mut state: SfState) -> Result<SfId, String> {
        if self.states.len() >= MAX_STATES {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_STATES} states",
                self.name
            ));
        }
        if state.label_string.len() > MAX_LABEL_BYTES {
            return Err(format!(
                "state label exceeds the {MAX_LABEL_BYTES}-byte limit"
            ));
        }
        if state.id == 0 {
            state.id = self.alloc_id();
        }
        if state.execution_order == 0 {
            let max_ord = self
                .states
                .iter()
                .filter(|s| s.parent_id == state.parent_id)
                .map(|s| s.execution_order)
                .max()
                .unwrap_or(0);
            state.execution_order = max_ord.saturating_add(1);
        }
        let id = state.id;
        self.states.push(state);
        self.repair_next_id();
        Ok(id)
    }

    /// Adds a transition and assigns a fresh ID (and next outgoing
    /// `execution_order` if `execution_order == 0`).
    pub fn add_transition(&mut self, mut tr: SfTransition) -> Result<SfId, String> {
        if self.transitions.len() >= MAX_TRANSITIONS {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_TRANSITIONS} transitions",
                self.name
            ));
        }
        if tr.label_string.len() > MAX_LABEL_BYTES {
            return Err(format!(
                "transition label exceeds the {MAX_LABEL_BYTES}-byte limit"
            ));
        }
        if tr.id == 0 {
            tr.id = self.alloc_id();
        }
        if tr.execution_order == 0 {
            let max_ord = self
                .transitions
                .iter()
                .filter(|t| t.source == tr.source && t.parent_id == tr.parent_id)
                .map(|t| t.execution_order)
                .max()
                .unwrap_or(0);
            tr.execution_order = max_ord.saturating_add(1);
        }
        let id = tr.id;
        self.transitions.push(tr);
        self.repair_next_id();
        Ok(id)
    }

    /// Adds a junction and assigns a fresh ID.
    pub fn add_junction(&mut self, mut junction: SfJunction) -> Result<SfId, String> {
        if self.junctions.len() >= MAX_JUNCTIONS {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_JUNCTIONS} junctions",
                self.name
            ));
        }
        if junction.id == 0 {
            junction.id = self.alloc_id();
        }
        let id = junction.id;
        self.junctions.push(junction);
        self.repair_next_id();
        Ok(id)
    }

    /// Adds a data item, checking uniqueness within its parent scope and
    /// updating 1-based port numbers.
    pub fn add_data(&mut self, mut item: SfData) -> Result<SfId, String> {
        if self.data.len() >= MAX_DATA {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_DATA} data items",
                self.name
            ));
        }
        check_sf_ident(&item.name, "data")?;
        if self
            .data
            .iter()
            .any(|d| d.parent_id == item.parent_id && d.name == item.name)
        {
            return Err(format!(
                "chart '{}' already has a data item named '{}'",
                self.name, item.name
            ));
        }
        if item.id == 0 {
            item.id = self.alloc_id();
        }
        if item.data_type.is_empty() {
            item.data_type = if item.scope == DataScope::Input {
                "Inherit: Same as Simulink".to_string()
            } else {
                "double".to_string()
            };
        }
        let id = item.id;
        self.data.push(item);
        self.renumber_ports();
        self.repair_next_id();
        Ok(id)
    }

    /// Removes a data item by ID and renumbers remaining ports.
    pub fn remove_data(&mut self, id: SfId) -> bool {
        let before = self.data.len();
        self.data.retain(|d| d.id != id);
        if self.data.len() != before {
            self.renumber_ports();
            true
        } else {
            false
        }
    }

    /// Adds an event, checking uniqueness within its parent scope and updating
    /// port numbers.
    pub fn add_event(&mut self, mut ev: SfEvent) -> Result<SfId, String> {
        if self.events.len() >= MAX_EVENTS {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_EVENTS} events",
                self.name
            ));
        }
        check_sf_ident(&ev.name, "event")?;
        if self
            .events
            .iter()
            .any(|e| e.parent_id == ev.parent_id && e.name == ev.name)
        {
            return Err(format!(
                "chart '{}' already has an event named '{}'",
                self.name, ev.name
            ));
        }
        if ev.id == 0 {
            ev.id = self.alloc_id();
        }
        let id = ev.id;
        self.events.push(ev);
        self.renumber_ports();
        self.repair_next_id();
        Ok(id)
    }

    /// Removes an event by ID and renumbers remaining ports.
    pub fn remove_event(&mut self, id: SfId) -> bool {
        let before = self.events.len();
        self.events.retain(|e| e.id != id);
        if self.events.len() != before {
            self.renumber_ports();
            true
        } else {
            false
        }
    }

    /// Adds a graphical function (`Stateflow.Function`) and assigns a fresh ID.
    pub fn add_function(&mut self, mut func: SfFunction) -> Result<SfId, String> {
        if self.functions.len() + self.em_functions.len() >= MAX_FUNCTIONS {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_FUNCTIONS} functions",
                self.name
            ));
        }
        check_sf_ident(&func.name, "function")?;
        if func.label_string.len() > MAX_LABEL_BYTES {
            return Err(format!(
                "function label exceeds the {MAX_LABEL_BYTES}-byte limit"
            ));
        }
        if func.id == 0 {
            func.id = self.alloc_id();
        }
        let id = func.id;
        self.functions.push(func);
        self.repair_next_id();
        Ok(id)
    }

    /// Adds an embedded MATLAB function (`Stateflow.EMFunction`) and assigns a fresh ID.
    pub fn add_em_function(&mut self, mut func: SfEmFunction) -> Result<SfId, String> {
        if self.functions.len() + self.em_functions.len() >= MAX_FUNCTIONS {
            return Err(format!(
                "chart '{}' already holds the maximum of {MAX_FUNCTIONS} functions",
                self.name
            ));
        }
        check_sf_ident(&func.name, "MATLAB function")?;
        if func.script.len() > MAX_LABEL_BYTES {
            return Err(format!(
                "MATLAB function script exceeds the {MAX_LABEL_BYTES}-byte limit"
            ));
        }
        if func.id == 0 {
            func.id = self.alloc_id();
        }
        let id = func.id;
        self.em_functions.push(func);
        self.repair_next_id();
        Ok(id)
    }

    /// Removes a state by ID along with all descendant states, contained
    /// objects (junctions, data, events, functions), and all transitions
    /// incident to or owned by any removed object.
    pub fn remove_state(&mut self, id: SfId) -> bool {
        if !self.states.iter().any(|s| s.id == id) {
            return false;
        }
        let mut removed: HashSet<SfId> = HashSet::new();
        removed.insert(id);
        loop {
            let before = removed.len();
            for s in &self.states {
                if s.parent_id.is_some_and(|p| removed.contains(&p)) {
                    removed.insert(s.id);
                }
            }
            for f in &self.functions {
                if f.parent_id.is_some_and(|p| removed.contains(&p)) {
                    removed.insert(f.id);
                }
            }
            for f in &self.em_functions {
                if f.parent_id.is_some_and(|p| removed.contains(&p)) {
                    removed.insert(f.id);
                }
            }
            for j in &self.junctions {
                if j.parent_id.is_some_and(|p| removed.contains(&p)) {
                    removed.insert(j.id);
                }
            }
            if removed.len() == before {
                break;
            }
        }
        self.states.retain(|s| !removed.contains(&s.id));
        self.functions.retain(|f| !removed.contains(&f.id));
        self.em_functions.retain(|f| !removed.contains(&f.id));
        self.junctions.retain(|j| !removed.contains(&j.id));
        self.data
            .retain(|d| !d.parent_id.is_some_and(|p| removed.contains(&p)));
        self.events
            .retain(|e| !e.parent_id.is_some_and(|p| removed.contains(&p)));
        self.transitions.retain(|t| {
            !t.parent_id.is_some_and(|p| removed.contains(&p))
                && !t.source.is_some_and(|s| removed.contains(&s))
                && !t.destination.is_some_and(|d| removed.contains(&d))
        });
        self.renumber_ports();
        true
    }

    /// Removes a transition by ID.
    pub fn remove_transition(&mut self, id: SfId) -> bool {
        let before = self.transitions.len();
        self.transitions.retain(|t| t.id != id);
        self.transitions.len() != before
    }

    /// Removes a junction by ID and any transitions connected to it.
    pub fn remove_junction(&mut self, id: SfId) -> bool {
        let before = self.junctions.len();
        self.junctions.retain(|j| j.id != id);
        if self.junctions.len() != before {
            self.transitions
                .retain(|t| t.source != Some(id) && t.destination != Some(id));
            true
        } else {
            false
        }
    }

    /// Removes a graphical function by ID along with its contained objects.
    pub fn remove_function(&mut self, id: SfId) -> bool {
        let before = self.functions.len();
        self.functions.retain(|f| f.id != id);
        if self.functions.len() != before {
            let mut removed: HashSet<SfId> = HashSet::new();
            removed.insert(id);
            for j in &self.junctions {
                if j.parent_id == Some(id) {
                    removed.insert(j.id);
                }
            }
            self.junctions.retain(|j| !removed.contains(&j.id));
            self.data.retain(|d| d.parent_id != Some(id));
            self.events.retain(|e| e.parent_id != Some(id));
            self.transitions.retain(|t| {
                t.parent_id != Some(id)
                    && !t.source.is_some_and(|s| removed.contains(&s))
                    && !t.destination.is_some_and(|d| removed.contains(&d))
            });
            self.renumber_ports();
            true
        } else {
            false
        }
    }

    /// Removes an embedded MATLAB function by ID along with its contained data.
    pub fn remove_em_function(&mut self, id: SfId) -> bool {
        let before = self.em_functions.len();
        self.em_functions.retain(|f| f.id != id);
        if self.em_functions.len() != before {
            self.data.retain(|d| d.parent_id != Some(id));
            self.events.retain(|e| e.parent_id != Some(id));
            self.renumber_ports();
            true
        } else {
            false
        }
    }

    /// Reorders a chart-level `Input` or `Output` data item to 1-based port `new_port`.
    pub fn reorder_data_port(&mut self, id: SfId, new_port: u32) -> Result<(), String> {
        let Some(pos) = self.data.iter().position(|d| d.id == id) else {
            return Err(format!("data id {id} not found"));
        };
        if self.data[pos].parent_id.is_some()
            || !matches!(self.data[pos].scope, DataScope::Input | DataScope::Output)
        {
            return Err("Port can only be set on chart-level Input or Output data".into());
        }
        let scope = self.data[pos].scope;
        let same_indices: Vec<usize> = self
            .data
            .iter()
            .enumerate()
            .filter(|(_, d)| d.parent_id.is_none() && d.scope == scope)
            .map(|(i, _)| i)
            .collect();
        let count = same_indices.len();
        if new_port == 0 || (new_port as usize) > count {
            return Err(format!(
                "Port must be an integer between 1 and {count} for {} data",
                scope.as_str()
            ));
        }
        let cur_rank = same_indices.iter().position(|&i| i == pos).unwrap();
        let target_rank = (new_port as usize) - 1;
        if cur_rank != target_rank {
            let mut items: Vec<SfData> =
                same_indices.iter().map(|&i| self.data[i].clone()).collect();
            let item = items.remove(cur_rank);
            items.insert(target_rank, item);
            for (&slot, val) in same_indices.iter().zip(items) {
                self.data[slot] = val;
            }
        }
        self.renumber_ports();
        Ok(())
    }

    /// Reorders a chart-level `Input` or `Output` event to 1-based port `new_port`.
    pub fn reorder_event_port(&mut self, id: SfId, new_port: u32) -> Result<(), String> {
        let Some(pos) = self.events.iter().position(|e| e.id == id) else {
            return Err(format!("event id {id} not found"));
        };
        if self.events[pos].parent_id.is_some()
            || !matches!(
                self.events[pos].scope,
                EventScope::Input | EventScope::Output
            )
        {
            return Err("Port can only be set on chart-level Input or Output events".into());
        }
        let scope = self.events[pos].scope;
        let same_indices: Vec<usize> = self
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.parent_id.is_none() && e.scope == scope)
            .map(|(i, _)| i)
            .collect();
        let count = same_indices.len();
        let offset = if scope == EventScope::Output {
            self.output_data().len() as u32
        } else {
            0
        };
        let min_p = offset + 1;
        let max_p = offset + count as u32;
        if new_port < min_p || new_port > max_p {
            return Err(format!(
                "Port must be an integer between {min_p} and {max_p} for {} events",
                scope.as_str()
            ));
        }
        let cur_rank = same_indices.iter().position(|&i| i == pos).unwrap();
        let target_rank = (new_port - min_p) as usize;
        if cur_rank != target_rank {
            let mut items: Vec<SfEvent> = same_indices
                .iter()
                .map(|&i| self.events[i].clone())
                .collect();
            let item = items.remove(cur_rank);
            items.insert(target_rank, item);
            for (&slot, val) in same_indices.iter().zip(items) {
                self.events[slot] = val;
            }
        }
        self.renumber_ports();
        Ok(())
    }

    /// Returns a unique data name within `parent_id` (`data`, `data1`, ...).
    pub fn next_unique_data_name(&self, parent_id: Option<SfId>) -> String {
        let mut n = 0usize;
        loop {
            let candidate = if n == 0 {
                "data".to_string()
            } else {
                format!("data{n}")
            };
            if !self
                .data
                .iter()
                .any(|d| d.parent_id == parent_id && d.name == candidate)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Returns a unique event name within `parent_id` (`event`, `event1`, ...).
    pub fn next_unique_event_name(&self, parent_id: Option<SfId>) -> String {
        let mut n = 0usize;
        loop {
            let candidate = if n == 0 {
                "event".to_string()
            } else {
                format!("event{n}")
            };
            if !self
                .events
                .iter()
                .any(|e| e.parent_id == parent_id && e.name == candidate)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Returns a unique graphical function name within `parent_id`.
    pub fn next_unique_function_name(&self, parent_id: Option<SfId>) -> String {
        let mut n = 0usize;
        loop {
            let candidate = if n == 0 {
                "func".to_string()
            } else {
                format!("func{n}")
            };
            if !self
                .functions
                .iter()
                .any(|f| f.parent_id == parent_id && f.name == candidate)
                && !self
                    .em_functions
                    .iter()
                    .any(|f| f.parent_id == parent_id && f.name == candidate)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Returns a unique embedded MATLAB function name within `parent_id`.
    pub fn next_unique_em_function_name(&self, parent_id: Option<SfId>) -> String {
        let mut n = 0usize;
        loop {
            let candidate = if n == 0 {
                "emfunc".to_string()
            } else {
                format!("emfunc{n}")
            };
            if !self
                .em_functions
                .iter()
                .any(|f| f.parent_id == parent_id && f.name == candidate)
                && !self
                    .functions
                    .iter()
                    .any(|f| f.parent_id == parent_id && f.name == candidate)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Computes the Stateflow `Path` of an object whose container is `parent_id`
    /// inside a chart at `chart_path` (e.g. `"m/C"` or `"m/C/Parent"`).
    pub fn parent_path(&self, chart_path: &str, parent_id: Option<SfId>) -> String {
        let mut segments: Vec<&str> = Vec::new();
        let mut cur = parent_id;
        let mut guard = 0usize;
        while let Some(pid) = cur {
            if guard > MAX_HIERARCHY_DEPTH {
                break;
            }
            guard += 1;
            if let Some(s) = self.state(pid) {
                segments.push(&s.name);
                cur = s.parent_id;
            } else if let Some(f) = self.function(pid) {
                segments.push(&f.name);
                cur = f.parent_id;
            } else if let Some(f) = self.em_function(pid) {
                segments.push(&f.name);
                cur = f.parent_id;
            } else {
                break;
            }
        }
        segments.reverse();
        let mut out = chart_path.to_string();
        for seg in segments {
            out.push('/');
            out.push_str(seg);
        }
        out
    }

    /// Keeps 1-based `port` numbers contiguous in declaration/port order for
    /// chart-level `Input`/`Output` data and events.
    pub fn renumber_ports(&mut self) {
        let mut in_port = 0u32;
        let mut out_port = 0u32;
        for d in &mut self.data {
            if d.parent_id.is_some() {
                d.port = None;
                continue;
            }
            match d.scope {
                DataScope::Input => {
                    in_port += 1;
                    d.port = Some(in_port);
                }
                DataScope::Output => {
                    out_port += 1;
                    d.port = Some(out_port);
                }
                _ => d.port = None,
            }
        }
        let mut in_ev = 0u32;
        let mut out_ev = 0u32;
        for e in &mut self.events {
            if e.parent_id.is_some() {
                e.port = None;
                continue;
            }
            match e.scope {
                EventScope::Input => {
                    in_ev += 1;
                    e.port = Some(in_ev);
                }
                EventScope::Output => {
                    out_ev += 1;
                    e.port = Some(out_port + out_ev);
                }
                EventScope::Local => e.port = None,
            }
        }
    }

    /// Chart-level `Input` data items in port order.
    pub fn input_data(&self) -> Vec<&SfData> {
        let mut list: Vec<(u32, usize, &SfData)> = self
            .data
            .iter()
            .enumerate()
            .filter(|(_, d)| d.parent_id.is_none() && d.scope == DataScope::Input)
            .map(|(i, d)| (d.port.unwrap_or(u32::MAX), i, d))
            .collect();
        list.sort_by_key(|(p, i, _)| (*p, *i));
        list.into_iter().map(|(_, _, d)| d).collect()
    }

    /// Chart-level `Output` data items in port order.
    pub fn output_data(&self) -> Vec<&SfData> {
        let mut list: Vec<(u32, usize, &SfData)> = self
            .data
            .iter()
            .enumerate()
            .filter(|(_, d)| d.parent_id.is_none() && d.scope == DataScope::Output)
            .map(|(i, d)| (d.port.unwrap_or(u32::MAX), i, d))
            .collect();
        list.sort_by_key(|(p, i, _)| (*p, *i));
        list.into_iter().map(|(_, _, d)| d).collect()
    }

    /// Chart-level `Local` data items in declaration order.
    pub fn local_data(&self) -> Vec<&SfData> {
        self.data
            .iter()
            .filter(|d| d.parent_id.is_none() && d.scope == DataScope::Local)
            .collect()
    }

    /// Chart-level `Parameter` data items in declaration order.
    pub fn parameter_data(&self) -> Vec<&SfData> {
        self.data
            .iter()
            .filter(|d| d.parent_id.is_none() && d.scope == DataScope::Parameter)
            .collect()
    }

    /// Chart-level `Constant` data items in declaration order.
    pub fn constant_data(&self) -> Vec<&SfData> {
        self.data
            .iter()
            .filter(|d| d.parent_id.is_none() && d.scope == DataScope::Constant)
            .collect()
    }

    /// Chart-level `Input` events in declaration/port order.
    pub fn input_events(&self) -> Vec<&SfEvent> {
        self.events
            .iter()
            .filter(|e| e.parent_id.is_none() && e.scope == EventScope::Input)
            .collect()
    }

    /// Chart-level `Output` events in declaration/port order.
    pub fn output_events(&self) -> Vec<&SfEvent> {
        self.events
            .iter()
            .filter(|e| e.parent_id.is_none() && e.scope == EventScope::Output)
            .collect()
    }

    /// Simulink block port counts derived from chart Input/Output data and events.
    pub fn port_counts(&self) -> PortCounts {
        let inputs = self.input_data().len() + usize::from(!self.input_events().is_empty());
        let outputs = self.output_data().len() + self.output_events().len();
        PortCounts {
            inputs,
            outputs,
            state: 0,
        }
    }

    pub fn state(&self, id: SfId) -> Option<&SfState> {
        self.states.iter().find(|s| s.id == id)
    }

    pub fn state_mut(&mut self, id: SfId) -> Option<&mut SfState> {
        self.states.iter_mut().find(|s| s.id == id)
    }

    pub fn transition(&self, id: SfId) -> Option<&SfTransition> {
        self.transitions.iter().find(|t| t.id == id)
    }

    pub fn transition_mut(&mut self, id: SfId) -> Option<&mut SfTransition> {
        self.transitions.iter_mut().find(|t| t.id == id)
    }

    pub fn junction(&self, id: SfId) -> Option<&SfJunction> {
        self.junctions.iter().find(|j| j.id == id)
    }

    pub fn junction_mut(&mut self, id: SfId) -> Option<&mut SfJunction> {
        self.junctions.iter_mut().find(|j| j.id == id)
    }

    pub fn data_by_id(&self, id: SfId) -> Option<&SfData> {
        self.data.iter().find(|d| d.id == id)
    }

    pub fn data_mut(&mut self, id: SfId) -> Option<&mut SfData> {
        self.data.iter_mut().find(|d| d.id == id)
    }

    pub fn data_by_name(&self, name: &str) -> Option<&SfData> {
        self.data
            .iter()
            .find(|d| d.parent_id.is_none() && d.name == name)
    }

    pub fn event_by_id(&self, id: SfId) -> Option<&SfEvent> {
        self.events.iter().find(|e| e.id == id)
    }

    pub fn event_mut(&mut self, id: SfId) -> Option<&mut SfEvent> {
        self.events.iter_mut().find(|e| e.id == id)
    }

    pub fn event_by_name(&self, name: &str) -> Option<&SfEvent> {
        self.events
            .iter()
            .find(|e| e.parent_id.is_none() && e.name == name)
    }

    pub fn function(&self, id: SfId) -> Option<&SfFunction> {
        self.functions.iter().find(|f| f.id == id)
    }

    pub fn function_mut(&mut self, id: SfId) -> Option<&mut SfFunction> {
        self.functions.iter_mut().find(|f| f.id == id)
    }

    pub fn em_function(&self, id: SfId) -> Option<&SfEmFunction> {
        self.em_functions.iter().find(|f| f.id == id)
    }

    pub fn em_function_mut(&mut self, id: SfId) -> Option<&mut SfEmFunction> {
        self.em_functions.iter_mut().find(|f| f.id == id)
    }

    /// Direct child states of `parent` (`None` = top-level chart states), sorted
    /// by ascending `execution_order`, breaking ties by `id`.
    pub fn child_states(&self, parent: Option<SfId>) -> Vec<&SfState> {
        let mut out: Vec<&SfState> = self
            .states
            .iter()
            .filter(|s| s.parent_id == parent)
            .collect();
        out.sort_by_key(|s| (s.execution_order, s.id));
        out
    }

    /// Outgoing transitions from `source` (`None` = default transitions inside
    /// `parent`), sorted by ascending `execution_order`, breaking ties by `id`.
    pub fn outgoing_transitions(
        &self,
        source: Option<SfId>,
        parent: Option<SfId>,
    ) -> Vec<&SfTransition> {
        let mut out: Vec<&SfTransition> = self
            .transitions
            .iter()
            .filter(|t| t.source == source && (source.is_some() || t.parent_id == parent))
            .collect();
        out.sort_by_key(|t| (t.execution_order, t.id));
        out
    }

    /// Validates structural invariants, bounds, parent links, and names.
    pub fn validate(&self) -> Result<(), String> {
        if self.states.len() > MAX_STATES {
            return Err(format!(
                "chart '{}' has {} states; the limit is {MAX_STATES}",
                self.name,
                self.states.len()
            ));
        }
        if self.transitions.len() > MAX_TRANSITIONS {
            return Err(format!(
                "chart '{}' has {} transitions; the limit is {MAX_TRANSITIONS}",
                self.name,
                self.transitions.len()
            ));
        }
        if self.junctions.len() > MAX_JUNCTIONS {
            return Err(format!(
                "chart '{}' has {} junctions; the limit is {MAX_JUNCTIONS}",
                self.name,
                self.junctions.len()
            ));
        }
        if self.data.len() > MAX_DATA {
            return Err(format!(
                "chart '{}' has {} data items; the limit is {MAX_DATA}",
                self.name,
                self.data.len()
            ));
        }
        if self.events.len() > MAX_EVENTS {
            return Err(format!(
                "chart '{}' has {} events; the limit is {MAX_EVENTS}",
                self.name,
                self.events.len()
            ));
        }
        if self.functions.len() + self.em_functions.len() > MAX_FUNCTIONS {
            return Err(format!(
                "chart '{}' has too many functions; the limit is {MAX_FUNCTIONS}",
                self.name
            ));
        }
        let counts = self.port_counts();
        if counts.inputs > MAX_PORTS || counts.outputs > MAX_PORTS {
            return Err(format!(
                "chart '{}' exceeds the limit of {MAX_PORTS} input or output ports",
                self.name
            ));
        }
        if self.non_terminal_max_iterations == 0 {
            return Err(format!(
                "chart '{}': NonTerminalMaxIterations must be a positive integer",
                self.name
            ));
        }

        // Collect unique IDs and container/endpoint sets.
        let mut all_ids: HashSet<SfId> = HashSet::new();
        let mut insert_id = |id: SfId, kind: &str| -> Result<(), String> {
            if id == 0 {
                return Err(format!(
                    "chart '{}' has a {kind} with invalid id 0",
                    self.name
                ));
            }
            if !all_ids.insert(id) {
                return Err(format!(
                    "chart '{}' has duplicate object id {id} ({kind})",
                    self.name
                ));
            }
            Ok(())
        };
        insert_id(self.id, "chart")?;
        let mut state_parents: HashMap<SfId, Option<SfId>> = HashMap::new();
        let mut endpoints: HashSet<SfId> = HashSet::new();
        let mut containers: HashSet<SfId> = HashSet::new();
        for s in &self.states {
            insert_id(s.id, "state")?;
            if s.name.len() > MAX_NAME_BYTES {
                return Err("Stateflow state name too long".into());
            }
            if s.label_string.len() > MAX_LABEL_BYTES {
                return Err(format!(
                    "state '{}' label exceeds {MAX_LABEL_BYTES} bytes",
                    s.name
                ));
            }
            if !s.position.iter().all(|x| x.is_finite()) {
                return Err(format!("state '{}' has non-finite position", s.name));
            }
            state_parents.insert(s.id, s.parent_id);
            endpoints.insert(s.id);
            containers.insert(s.id);
        }
        for j in &self.junctions {
            insert_id(j.id, "junction")?;
            if !j.position.iter().all(|x| x.is_finite()) {
                return Err(format!("junction {} has non-finite position", j.id));
            }
            endpoints.insert(j.id);
        }
        for f in &self.functions {
            insert_id(f.id, "function")?;
            check_sf_ident(&f.name, "function")?;
            if f.label_string.len() > MAX_LABEL_BYTES || !f.position.iter().all(|x| x.is_finite()) {
                return Err(format!(
                    "invalid function length or position for {}",
                    f.name
                ));
            }
            containers.insert(f.id);
        }
        for f in &self.em_functions {
            insert_id(f.id, "MATLAB function")?;
            check_sf_ident(&f.name, "MATLAB function")?;
            if f.script.len() > MAX_LABEL_BYTES || !f.position.iter().all(|x| x.is_finite()) {
                return Err(format!(
                    "invalid function length or position for {}",
                    f.name
                ));
            }
            containers.insert(f.id);
        }
        for t in &self.transitions {
            insert_id(t.id, "transition")?;
            if !t.source_o_clock.is_finite()
                || !t.destination_o_clock.is_finite()
                || !t
                    .mid_point
                    .iter()
                    .chain(&t.label_position)
                    .all(|x| x.is_finite())
            {
                return Err(format!("transition {} has non-finite geometry", t.id));
            }
            if t.label_string.len() > MAX_LABEL_BYTES {
                return Err(format!(
                    "transition {} label exceeds {MAX_LABEL_BYTES} bytes",
                    t.id
                ));
            }
        }
        for d in &self.data {
            insert_id(d.id, "data")?;
            check_sf_ident(&d.name, "data")?;
        }
        for e in &self.events {
            insert_id(e.id, "event")?;
            check_sf_ident(&e.name, "event")?;
        }

        // Check parent links and absence of state-hierarchy cycles.
        for s in &self.states {
            if let Some(pid) = s.parent_id
                && !state_parents.contains_key(&pid)
            {
                return Err(format!(
                    "state '{}' references missing parent state id {pid}",
                    s.name
                ));
            }
            let mut cur = s.parent_id;
            let mut depth = 0usize;
            while let Some(pid) = cur {
                if pid == s.id {
                    return Err(format!("state '{}' has a cyclic parent link", s.name));
                }
                depth += 1;
                if depth > MAX_HIERARCHY_DEPTH {
                    return Err(format!(
                        "state hierarchy in chart '{}' exceeds {MAX_HIERARCHY_DEPTH} levels",
                        self.name
                    ));
                }
                cur = state_parents.get(&pid).copied().flatten();
            }
        }
        for j in &self.junctions {
            if let Some(pid) = j.parent_id
                && !containers.contains(&pid)
            {
                return Err(format!(
                    "junction {} references missing parent id {pid}",
                    j.id
                ));
            }
        }
        for t in &self.transitions {
            if let Some(pid) = t.parent_id
                && !containers.contains(&pid)
            {
                return Err(format!(
                    "transition {} references missing parent id {pid}",
                    t.id
                ));
            }
            if let Some(src) = t.source
                && !endpoints.contains(&src)
            {
                return Err(format!(
                    "transition {} references missing source id {src}",
                    t.id
                ));
            }
            if let Some(dst) = t.destination
                && !endpoints.contains(&dst)
            {
                return Err(format!(
                    "transition {} references missing destination id {dst}",
                    t.id
                ));
            }
        }
        let mut seen_data: BTreeSet<(Option<SfId>, &str)> = BTreeSet::new();
        for d in &self.data {
            if let Some(pid) = d.parent_id
                && !containers.contains(&pid)
            {
                return Err(format!(
                    "data '{}' references missing parent id {pid}",
                    d.name
                ));
            }
            if !seen_data.insert((d.parent_id, d.name.as_str())) {
                return Err(format!(
                    "chart '{}' has duplicate data name '{}'",
                    self.name, d.name
                ));
            }
        }
        let mut seen_events: BTreeSet<(Option<SfId>, &str)> = BTreeSet::new();
        for e in &self.events {
            if let Some(pid) = e.parent_id
                && !containers.contains(&pid)
            {
                return Err(format!(
                    "event '{}' references missing parent id {pid}",
                    e.name
                ));
            }
            if !seen_events.insert((e.parent_id, e.name.as_str())) {
                return Err(format!(
                    "chart '{}' has duplicate event name '{}'",
                    self.name, e.name
                ));
            }
        }
        Ok(())
    }
}

/// Validates a Stateflow data or event identifier (valid MATLAB identifier,
/// not a MATLAB keyword, bounded length).
pub fn check_sf_ident(name: &str, kind: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(format!(
            "Stateflow {kind} name '{name}' must be 1..={MAX_NAME_BYTES} bytes"
        ));
    }
    if !syntax::valid_name(name) || syntax::keyword(name) {
        return Err(format!(
            "Stateflow {kind} name '{name}' is not a valid MATLAB identifier"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_model_data_port_ordering_and_serde_roundtrip() {
        let mut c = ChartModel::new("Controller");
        let u1 = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "u1".into(),
                scope: DataScope::Input,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();
        let _k = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "K".into(),
                scope: DataScope::Parameter,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();
        let _u2 = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "u2".into(),
                scope: DataScope::Input,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();
        let _y = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "y".into(),
                scope: DataScope::Output,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: "3".into(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();

        assert_eq!(
            c.port_counts(),
            PortCounts {
                inputs: 2,
                outputs: 1,
                state: 0
            }
        );
        let in_names: Vec<&str> = c.input_data().iter().map(|d| d.name.as_str()).collect();
        assert_eq!(in_names, vec!["u1", "u2"]);
        assert_eq!(c.data_by_id(u1).unwrap().port, Some(1));

        let s1 = c
            .add_state(SfState {
                id: 0,
                parent_id: None,
                name: "Idle".into(),
                label_string: "Idle\nen: y = 0;".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 0,
                position: [10., 20., 100., 60.],
            })
            .unwrap();
        let _tr = c
            .add_transition(SfTransition {
                id: 0,
                parent_id: None,
                source: None,
                destination: Some(s1),
                label_string: "[u1 > 0]/y = K;".into(),
                execution_order: 0,
                source_o_clock: 0.,
                destination_o_clock: 0.,
                mid_point: [0., 0.],
                label_position: [0., 0., 0., 0.],
            })
            .unwrap();

        c.validate().unwrap();
        let json = serde_json::to_string(&c).unwrap();
        let back: ChartModel = serde_json::from_str(&json).unwrap();
        assert_eq!(c, back);
        back.validate().unwrap();
    }

    #[test]
    fn chart_model_rejects_cycles_and_duplicate_data() {
        let mut c = ChartModel::new("Bad");
        c.states.push(SfState {
            id: 2,
            parent_id: Some(3),
            name: "A".into(),
            label_string: "A".into(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 1,
            position: [0., 0., 50., 50.],
        });
        c.states.push(SfState {
            id: 3,
            parent_id: Some(2),
            name: "B".into(),
            label_string: "B".into(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 2,
            position: [0., 0., 50., 50.],
        });
        assert!(c.validate().unwrap_err().contains("cyclic parent"));

        let mut c2 = ChartModel::new("Dup");
        let item = SfData {
            id: 0,
            parent_id: None,
            name: "x".into(),
            scope: DataScope::Local,
            port: None,
            data_type: "double".into(),
            size: String::new(),
            initial_value: "0".into(),
            update_method: DataUpdateMethod::Discrete,
        };
        c2.add_data(item.clone()).unwrap();
        assert!(c2.add_data(item).unwrap_err().contains("already has"));
    }

    #[test]
    fn chart_model_cascade_remove_port_reorder_and_parent_path() {
        let mut c = ChartModel::new("C");
        let p = c
            .add_state(SfState {
                id: 0,
                parent_id: None,
                name: "Outer".into(),
                label_string: "Outer".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 0,
                position: [0., 0., 200., 200.],
            })
            .unwrap();
        let ch = c
            .add_state(SfState {
                id: 0,
                parent_id: Some(p),
                name: "Inner".into(),
                label_string: "Inner".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 0,
                position: [10., 10., 80., 50.],
            })
            .unwrap();
        let other = c
            .add_state(SfState {
                id: 0,
                parent_id: None,
                name: "Other".into(),
                label_string: "Other".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 0,
                position: [250., 0., 80., 50.],
            })
            .unwrap();
        assert_eq!(c.parent_path("m/C", None), "m/C");
        assert_eq!(c.parent_path("m/C", Some(p)), "m/C/Outer");
        assert_eq!(c.parent_path("m/C", Some(ch)), "m/C/Outer/Inner");
        let _tr = c
            .add_transition(SfTransition {
                id: 0,
                parent_id: None,
                source: Some(ch),
                destination: Some(other),
                label_string: String::new(),
                execution_order: 0,
                source_o_clock: 0.,
                destination_o_clock: 0.,
                mid_point: [0., 0.],
                label_position: [0., 0., 0., 0.],
            })
            .unwrap();
        assert!(c.remove_state(p));
        assert!(c.state(p).is_none());
        assert!(c.state(ch).is_none());
        assert!(c.state(other).is_some());
        assert!(c.transitions.is_empty());
        c.validate().unwrap();

        let d1 = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "u1".into(),
                scope: DataScope::Input,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();
        let d2 = c
            .add_data(SfData {
                id: 0,
                parent_id: None,
                name: "u2".into(),
                scope: DataScope::Input,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })
            .unwrap();
        c.reorder_data_port(d2, 1).unwrap();
        assert_eq!(c.data_by_id(d2).unwrap().port, Some(1));
        assert_eq!(c.data_by_id(d1).unwrap().port, Some(2));
        let names: Vec<&str> = c.input_data().iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["u2", "u1"]);
    }
}
