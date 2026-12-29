//! The diagram users edit: blocks with string-valued dialog parameters, lines
//! between ports and the model configuration. Pure data; nothing here is
//! evaluated (dialog strings are evaluated when a simulation starts).
use super::library::{self, LibBlock, PortCounts, PortRule};
use super::signal::{DType, Dims};
use std::collections::BTreeMap;
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, String>;

/// Model configuration parameters and their defaults (values are strings).
pub const DEFAULT_CONFIG: &[(&str, &str)] = &[
    ("StartTime", "0.0"),
    ("StopTime", "10.0"),
    ("Solver", "auto"),
    ("SolverType", "Variable-step"),
    ("FixedStep", "auto"),
    ("MaxStep", "auto"),
    ("MinStep", "auto"),
    ("RelTol", "1e-3"),
    ("AbsTol", "auto"),
    ("InitialStep", "auto"),
    ("Refine", "1"),
    ("OutputOption", "RefineOutputTimes"),
    ("OutputTimes", "[]"),
    ("SaveTime", "on"),
    ("TimeSaveName", "tout"),
    ("SaveOutput", "on"),
    ("OutputSaveName", "yout"),
    ("SaveFormat", "Dataset"),
    ("SaveState", "off"),
    ("StateSaveName", "xout"),
    ("LoadInitialState", "off"),
    ("InitialState", "xInitial"),
    ("SignalLogging", "on"),
    ("SignalLoggingName", "logsout"),
    ("ReturnWorkspaceOutputs", "on"),
    ("ZeroCrossControl", "UseLocalSettings"),
    ("AlgebraicLoopMsg", "warning"),
    ("LoadExternalInput", "off"),
    ("ExternalInput", "[t, u]"),
    ("SortedOrder", "off"),
    // Stage 4 s4a: model callbacks.
    ("PreLoadFcn", ""),
    ("PostLoadFcn", ""),
    ("InitFcn", ""),
    ("StartFcn", ""),
    ("PauseFcn", ""),
    ("ContinueFcn", ""),
    ("StopFcn", ""),
    ("PreSaveFcn", ""),
    ("PostSaveFcn", ""),
    ("CloseFcn", ""),
    // Stage 4 s4i: referenced model formal parameter argument names.
    ("ParameterArgumentNames", ""),
];

/// Block properties that are not dialog parameters (cosmetic, stored only).
pub const BLOCK_ATTRIBUTES: &[(&str, &str)] = &[
    ("Tag", ""),
    ("Description", ""),
    ("Orientation", "right"),
    ("ForegroundColor", "black"),
    ("BackgroundColor", "white"),
    ("ShowName", "on"),
    // Stage 2 q3: execution priority ('' = none; lower runs first).
    ("Priority", ""),
    // Stage 4 s4h: variant choice condition / label inside a Variant Subsystem.
    ("VariantControl", ""),
];

/// Upper bounds that keep one diagram small.
pub const MAX_BLOCKS: usize = 10_000;
pub const MAX_LINES: usize = 20_000;
pub const MAX_NAME: usize = 1024;
pub const MAX_VALUE: usize = 65_536;
/// Maximum absolute block position coordinate accepted by diagram files and `set_param`.
pub const MAX_COORD: f64 = 32_767.0;

/// Whether every coordinate of `[left, top, right, bottom]` is finite and within `+-MAX_COORD`.
pub fn valid_position(p: [f64; 4]) -> bool {
    p.iter().all(|x| x.is_finite() && x.abs() <= MAX_COORD)
}

/// Allocates object handles: doubles unique within the session, never reused.
/// Handle k is the double nearest to k + 0.0001, so it reads back exactly
/// from its four-decimal display ("3.0001").
#[derive(Clone, Debug)]
pub struct Handles {
    next: u64,
}

impl Default for Handles {
    fn default() -> Self {
        Self { next: 1 }
    }
}

impl Handles {
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f64 {
        let k = self.next;
        self.next += 1;
        format!("{k}.0001").parse().unwrap_or(k as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    Inport,
    Outport,
    /// The Integrator state port (a source, listed under PortHandles.State).
    State,
}

/// One port of one block; `port` counts from 1 within its kind, like MATLAB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortRef {
    pub block: usize,
    pub port: usize,
    pub kind: PortKind,
}

/// A signal line: one source port feeding one or more input ports.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub src: PortRef,
    pub dsts: Vec<PortRef>,
    pub handle: f64,
}

/// What is set on the signal leaving an output or a state port.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignalProps {
    /// The signal name (also the Name of the line from the port).
    pub name: String,
    /// DataLogging 'on': the signal is logged to logsout.
    pub logged: bool,
}

/// Port handles of a block, per kind, in port order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortHandles {
    pub inport: Vec<f64>,
    pub outport: Vec<f64>,
    pub state: Vec<f64>,
    /// (port handle, properties) of the output and state ports whose signal
    /// has a property set; every other port has the defaults.
    pub signals: Vec<(f64, SignalProps)>,
}

impl PortHandles {
    pub fn of(&self, kind: PortKind) -> &[f64] {
        match kind {
            PortKind::Inport => &self.inport,
            PortKind::Outport => &self.outport,
            PortKind::State => &self.state,
        }
    }
    fn of_mut(&mut self, kind: PortKind) -> &mut Vec<f64> {
        match kind {
            PortKind::Inport => &mut self.inport,
            PortKind::Outport => &mut self.outport,
            PortKind::State => &mut self.state,
        }
    }
}

/// Workspace data of one signal, resolved when a run starts: what a From
/// Workspace block or a loaded root Inport plays back. Sample k is
/// `data[k * n .. (k + 1) * n]` with n = `dims.len()`, column-major within
/// the sample.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// The sample times, never decreasing. Empty for a structure without
    /// time: its samples are one sample period of the block apart.
    pub time: Vec<f64>,
    pub data: Vec<f64>,
    /// Dimensions of one sample.
    pub dims: Dims,
    /// Optional resolved signal data type (e.g. underlying integer type of an
    /// `Enumerated Constant` block). `None` for double/untyped sources.
    pub dtype: Option<DType>,
}

impl Loaded {
    /// Number of samples.
    pub fn len(&self) -> usize {
        self.data.len() / self.dims.len().max(1)
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    /// Checks the sizes and the time values.
    pub fn check(&self) -> Result<()> {
        let n = self.dims.len();
        if n == 0 || self.data.is_empty() || !self.data.len().is_multiple_of(n) {
            return Err("the data has no samples".into());
        }
        if !self.time.is_empty() && self.time.len() != self.len() {
            return Err(format!(
                "the data has {} time values for {} samples",
                self.time.len(),
                self.len()
            ));
        }
        if self.time.iter().any(|t| !t.is_finite()) {
            return Err("the time values must be finite".into());
        }
        if self.time.windows(2).any(|w| w[1] < w[0]) {
            return Err("the time values must not decrease".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockRec {
    pub name: String,
    pub block_type: String,
    /// Nonempty for masked library blocks (PID Controller: 'PID 1dof').
    pub mask_type: String,
    /// Dialog parameters in dialog order: (name, value text).
    pub params: Vec<(String, String)>,
    /// Non-dialog properties ([`BLOCK_ATTRIBUTES`]).
    pub attrs: Vec<(String, String)>,
    /// [left top right bottom] in pixels.
    pub position: [f64; 4],
    pub handle: f64,
    pub ports: PortHandles,
    /// The path of the subsystem holding the block, relative to the model
    /// ("" at the root, "Sub" or "Sub/Inner" with '/' in names doubled).
    pub parent: String,
    /// Set only on the copy of a diagram that one run compiles: the
    /// workspace data of a From Workspace block or of a loaded root Inport,
    /// resolved by the caller of the compiler (which sees values of every
    /// class; the compiler's own evaluator returns numeric arrays only).
    pub loaded: Option<Arc<Loaded>>,
    /// Stage 5 s5a: Stateflow chart model owned by a Chart block
    /// (`BlockType='SubSystem'`, `MaskType='Stateflow'`).
    pub chart: Option<Box<super::stateflow::model::ChartModel>>,
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
        .collect()
}

fn find_key(pairs: &[(String, String)], name: &str) -> Option<usize> {
    pairs
        .iter()
        .position(|(n, _)| n.eq_ignore_ascii_case(name))
        .or_else(|| pairs.iter().position(|(n, _)| n == name))
}

impl BlockRec {
    /// A fresh copy of a library block (no handles yet).
    pub fn from_library(row: &LibBlock, name: &str) -> Self {
        let chart = if row.block_type == "SubSystem" && row.mask_type == "Stateflow" {
            Some(Box::new(super::stateflow::model::ChartModel::new(name)))
        } else {
            None
        };
        Self {
            name: name.to_string(),
            block_type: row.block_type.to_string(),
            mask_type: row.mask_type.to_string(),
            params: owned(row.params),
            attrs: owned(BLOCK_ATTRIBUTES),
            position: [100., 100., 130., 130.],
            handle: 0.,
            ports: PortHandles::default(),
            parent: String::new(),
            loaded: None,
            chart,
        }
    }
    pub fn library_row(&self) -> Option<&'static LibBlock> {
        library::row_for(&self.block_type, &self.mask_type)
    }
    pub fn rule(&self) -> PortRule {
        self.library_row()
            .map_or(PortRule::Fixed(0, 0), |row| row.ports)
    }
    /// Index of a dialog parameter (names match case-insensitively).
    pub fn param_index(&self, name: &str) -> Option<usize> {
        find_key(&self.params, name)
    }
    pub fn param(&self, name: &str) -> Option<&str> {
        self.param_index(name).map(|i| self.params[i].1.as_str())
    }
    pub fn attr_index(&self, name: &str) -> Option<usize> {
        find_key(&self.attrs, name)
    }
    pub fn counts(&self) -> Result<PortCounts> {
        if let Some(chart) = &self.chart {
            return Ok(chart.port_counts());
        }
        // The ports of an S-function follow its setup, those of a Model block
        // the model it uses; the placed block keeps both.
        if self.handle != 0. && library::ports_kept_on_block(self.rule()) {
            return Ok(PortCounts {
                inputs: self.ports.inport.len(),
                outputs: self.ports.outport.len(),
                state: 0,
            });
        }
        library::port_counts(self.rule(), &self.params)
    }
    /// True when this block is a Stateflow Chart block (`sflib/Chart`).
    pub fn is_stateflow_chart(&self) -> bool {
        self.block_type == "SubSystem" && self.mask_type == "Stateflow"
    }
}

/// A block and everything inside it, taken from a diagram.
#[derive(Clone, Debug)]
pub struct BlockTree {
    /// The inner path of the block where it was taken.
    inner: String,
    /// The block itself, then the blocks below it in the order of the diagram.
    blocks: Vec<BlockRec>,
    /// The lines inside it; the ends count in `blocks`.
    lines: Vec<Line>,
}

impl BlockTree {
    /// The copied block itself.
    pub fn top_mut(&mut self) -> &mut BlockRec {
        &mut self.blocks[0]
    }
}

impl From<BlockRec> for BlockTree {
    fn from(block: BlockRec) -> Self {
        Self {
            inner: String::new(),
            blocks: vec![block],
            lines: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Diagram {
    pub name: String,
    pub handle: f64,
    pub config: BTreeMap<String, String>,
    pub blocks: Vec<BlockRec>,
    pub lines: Vec<Line>,
    pub file: Option<std::path::PathBuf>,
    pub dirty: bool,
    /// Model-owned values; Array clones share immutable payloads.
    pub workspace: BTreeMap<String, crate::Array>,
    /// Stage 4 s4i: per-subsystem isolated model workspaces populated only on
    /// the cloned run diagram when `ModelReference` blocks are expanded.
    /// Keys are expanded subsystem `inner_path`s (deepest ancestor wins).
    pub scoped_workspaces: BTreeMap<String, BTreeMap<String, crate::Array>>,
    /// Block indices of `ModelReference` blocks whose `Ports` metadata was
    /// omitted during file import and temporarily inferred from connected lines
    /// so the engine load fallback can verify them against the child interface.
    pub(crate) inferred_modelref_ports: Vec<usize>,
    /// Set only on a flattened run copy: what happened at the borders of the
    /// subsystems it no longer holds.
    pub(crate) borders: Borders,
}

/// What a flattened diagram remembers of the subsystems it removed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Borders {
    /// The logged signals that leave a removed block (a subsystem, or an In
    /// block inside one).
    pub logged: Vec<BorderSignal>,
    /// (block, 1-based input) of the flat diagram that reads 0 because a line
    /// ends at a border: the path of the block whose input is open, and its
    /// 1-based input port.
    pub open: BTreeMap<(usize, usize), (String, usize)>,
}

/// A logged signal whose source block a flattened diagram no longer holds.
#[derive(Clone, Debug)]
pub(crate) struct BorderSignal {
    /// The block the user sees the signal leave, and its 1-based output port.
    pub block_path: String,
    pub port: usize,
    pub name: String,
    /// The port of the flat diagram that carries it.
    pub src: PortRef,
}

fn kind_name(kind: PortKind) -> &'static str {
    match kind {
        PortKind::Inport => "input port",
        PortKind::Outport => "output port",
        PortKind::State => "state port",
    }
}

/// Whether `path` lies below the system whose inner path plus '/' is
/// `below`: the '/' after the system's path must be a separator, not the
/// first half of an escaped '//' in a sibling's name (`m/A` vs `m/A//B`).
/// The slash run at the junction is odd for a separator (one separator plus
/// escaped pairs) and even for an escaped slash.
fn path_below(path: &str, below: &str) -> bool {
    let Some(rest) = path.strip_prefix(below) else {
        return false;
    };
    let run = 1 + rest.bytes().take_while(|&c| c == b'/').count();
    run % 2 == 1
}

/// `name` with each '/' doubled, as it appears inside a block path.
pub fn escape_name(name: &str) -> String {
    name.replace('/', "//")
}

impl Diagram {
    pub fn new(name: &str, handle: f64) -> Self {
        Self {
            name: name.to_string(),
            handle,
            config: DEFAULT_CONFIG
                .iter()
                .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
                .collect(),
            blocks: Vec::new(),
            lines: Vec::new(),
            file: None,
            dirty: false,
            workspace: BTreeMap::new(),
            scoped_workspaces: BTreeMap::new(),
            inferred_modelref_ports: Vec::new(),
            borders: Borders::default(),
        }
    }

    /// Deepest ancestor key in [`Self::scoped_workspaces`] containing `parent`,
    /// or `""` when `parent` belongs to the root model's workspace.
    pub fn workspace_scope_for(&self, parent: &str) -> &str {
        if self.scoped_workspaces.is_empty() || parent.is_empty() {
            return "";
        }
        let mut best = "";
        for key in self.scoped_workspaces.keys() {
            if key.len() > best.len()
                && (parent == key || {
                    let below = format!("{key}/");
                    path_below(parent, &below)
                })
            {
                best = key.as_str();
            }
        }
        best
    }

    /// Root Outport blocks in port order.
    pub fn outports(&self) -> Vec<usize> {
        let mut found: Vec<(usize, usize)> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.block_type == "Outport" && b.parent.is_empty())
            .map(|(i, b)| {
                let port = b.param("Port").and_then(|p| p.trim().parse().ok());
                (port.unwrap_or(usize::MAX), i)
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// Root Inport blocks in port order.
    pub fn inports(&self) -> Vec<usize> {
        let mut found: Vec<(usize, usize)> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.block_type == "Inport" && b.parent.is_empty())
            .map(|(i, b)| {
                let port = b.param("Port").and_then(|p| p.trim().parse().ok());
                (port.unwrap_or(usize::MAX), i)
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// The stored name of a configuration parameter (case-insensitive match).
    pub fn config_key(&self, name: &str) -> Option<&str> {
        self.config
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }

    pub fn set_config(&mut self, name: &str, value: &str) -> Result<()> {
        let key = self
            .config_key(name)
            .ok_or_else(|| {
                format!(
                    "block diagram '{}' does not have a parameter named '{name}'.",
                    self.name
                )
            })?
            .to_string();
        if value.len() > MAX_VALUE {
            return Err(format!("The value of '{key}' exceeds {MAX_VALUE} bytes."));
        }
        self.config.insert(key, value.to_string());
        self.dirty = true;
        Ok(())
    }

    /// Full path of block `i`, e.g. "m/Gain" (slashes in its name doubled).
    pub fn block_path(&self, i: usize) -> String {
        let b = &self.blocks[i];
        if b.parent.is_empty() {
            format!("{}/{}", self.name, escape_name(&b.name))
        } else {
            format!("{}/{}/{}", self.name, b.parent, escape_name(&b.name))
        }
    }

    /// The block named `name` at the root.
    pub fn block_index(&self, name: &str) -> Option<usize> {
        self.block_in("", name)
    }
    /// The block named `name` inside the subsystem at `parent`.
    pub fn block_in(&self, parent: &str, name: &str) -> Option<usize> {
        self.blocks
            .iter()
            .position(|b| b.name == name && b.parent == parent)
    }
    /// The path of block `i` relative to the model (its children's parent).
    pub fn inner_path(&self, i: usize) -> String {
        let b = &self.blocks[i];
        if b.parent.is_empty() {
            escape_name(&b.name)
        } else {
            format!("{}/{}", b.parent, escape_name(&b.name))
        }
    }
    /// The subsystem whose children have `parent` as their parent.
    pub fn subsystem_at(&self, parent: &str) -> Option<usize> {
        (0..self.blocks.len()).find(|&i| {
            self.blocks[i].block_type == "SubSystem"
                && self.blocks[i].mask_type.is_empty()
                && self.inner_path(i) == parent
        })
    }
    pub fn block_by_handle(&self, h: f64) -> Option<usize> {
        self.blocks.iter().position(|b| b.handle == h)
    }
    pub fn line_by_handle(&self, h: f64) -> Option<usize> {
        self.lines.iter().position(|l| l.handle == h)
    }
    pub fn port_by_handle(&self, h: f64) -> Option<PortRef> {
        self.blocks.iter().enumerate().find_map(|(block, b)| {
            [PortKind::Inport, PortKind::Outport, PortKind::State]
                .into_iter()
                .find_map(|kind| {
                    b.ports
                        .of(kind)
                        .iter()
                        .position(|&p| p == h)
                        .map(|i| PortRef {
                            block,
                            port: i + 1,
                            kind,
                        })
                })
        })
    }
    pub fn port_handle(&self, p: PortRef) -> f64 {
        self.blocks[p.block].ports.of(p.kind)[p.port - 1]
    }

    /// The properties of the signal leaving source port `p` (the defaults
    /// for a port that has none set, and for an input port).
    pub fn signal(&self, p: PortRef) -> SignalProps {
        let ports = &self.blocks[p.block].ports;
        let handle = ports.of(p.kind).get(p.port.wrapping_sub(1));
        ports
            .signals
            .iter()
            .find(|(h, _)| Some(h) == handle)
            .map(|(_, props)| props.clone())
            .unwrap_or_default()
    }

    /// Changes the properties of the signal leaving source port `p`.
    pub fn set_signal(&mut self, p: PortRef, change: impl FnOnce(&mut SignalProps)) -> Result<()> {
        if p.kind == PortKind::Inport {
            return Err(format!(
                "The {} has no signal properties; set them on the output port that drives it.",
                self.port_name(p)
            ));
        }
        self.check_port(p)?;
        let handle = self.port_handle(p);
        let signals = &mut self.blocks[p.block].ports.signals;
        let at = match signals.iter().position(|(h, _)| *h == handle) {
            Some(at) => at,
            None => {
                signals.push((handle, SignalProps::default()));
                signals.len() - 1
            }
        };
        change(&mut signals[at].1);
        if signals[at].1.name.len() > MAX_NAME {
            signals[at].1.name.clear();
            return Err(format!("A signal name is limited to {MAX_NAME} bytes."));
        }
        // A port back at the defaults needs no entry.
        if signals[at].1 == SignalProps::default() {
            signals.remove(at);
        }
        self.dirty = true;
        Ok(())
    }

    /// `base` if unused, else `base` with its trailing number increased
    /// ("Gain" -> "Gain1", "Gain1" -> "Gain2").
    pub fn unique_name(&self, base: &str) -> String {
        self.unique_name_in("", base)
    }
    pub fn unique_name_in(&self, parent: &str, base: &str) -> String {
        if self.block_in(parent, base).is_none() {
            return base.to_string();
        }
        let stem = base.trim_end_matches(|c: char| c.is_ascii_digit());
        let digits = &base[stem.len()..];
        let mut n: u64 = digits.parse().unwrap_or(0);
        loop {
            n += 1;
            let candidate = format!("{stem}{n}");
            if self.block_in(parent, &candidate).is_none() {
                return candidate;
            }
        }
    }

    fn check_new_name(&self, parent: &str, name: &str, except: Option<usize>) -> Result<()> {
        if name.is_empty() {
            return Err("A block name cannot be empty.".into());
        }
        if name.len() > MAX_NAME {
            return Err(format!("A block name is limited to {MAX_NAME} bytes."));
        }
        if let Some(i) = self.block_in(parent, name)
            && Some(i) != except
        {
            let system = if parent.is_empty() {
                self.name.clone()
            } else {
                format!("{}/{parent}", self.name)
            };
            return Err(format!(
                "A block named '{name}' already exists in '{system}'."
            ));
        }
        Ok(())
    }

    /// Adds `rec` (its handles are assigned here) and returns its index.
    pub fn insert_block(&mut self, mut rec: BlockRec, handles: &mut Handles) -> Result<usize> {
        self.check_new_name(&rec.parent, &rec.name, None)?;
        if !rec.parent.is_empty() && self.subsystem_at(&rec.parent).is_none() {
            return Err(format!(
                "'{}/{}' is not a subsystem that can hold blocks.",
                self.name, rec.parent
            ));
        }
        if self.blocks.len() >= MAX_BLOCKS {
            return Err(format!(
                "'{}' already holds the maximum of {MAX_BLOCKS} blocks.",
                self.name
            ));
        }
        let counts = rec.counts()?;
        if matches!(rec.block_type.as_str(), "Inport" | "Outport")
            && let Some(i) = rec.param_index("Port")
        {
            let used: std::collections::BTreeSet<usize> = self
                .blocks
                .iter()
                .filter(|b| b.block_type == rec.block_type && b.parent == rec.parent)
                .filter_map(|b| b.param("Port").and_then(|p| p.trim().parse::<usize>().ok()))
                .collect();
            let mut next = 1usize;
            while used.contains(&next) {
                next += 1;
            }
            rec.params[i].1 = next.to_string();
        }
        let parent = rec.parent.clone();
        let data_port = rec.block_type == "Inport";
        if let Some(chart) = &mut rec.chart {
            chart.name = rec.name.clone();
        }
        rec.handle = handles.next();
        rec.ports = PortHandles::default();
        self.blocks.push(rec);
        let i = self.blocks.len() - 1;
        self.resize_ports(i, counts, handles);
        if data_port {
            self.shift_control_lines(&parent, 1);
        }
        self.sync_subsystem_ports(&parent, handles);
        self.dirty = true;
        Ok(i)
    }

    /// Block `i` with everything it holds, at every depth, to be placed
    /// elsewhere by [`Self::insert_tree`].
    pub fn copy_tree(&self, i: usize) -> BlockTree {
        let mut taken = vec![i];
        if self.blocks[i].block_type == "SubSystem" && self.blocks[i].mask_type.is_empty() {
            let inner = self.inner_path(i);
            let below = format!("{inner}/");
            taken.extend((0..self.blocks.len()).filter(|&c| {
                self.blocks[c].parent == inner || path_below(&self.blocks[c].parent, &below)
            }));
        }
        let place: BTreeMap<usize, usize> =
            taken.iter().enumerate().map(|(k, &b)| (b, k)).collect();
        // A line inside the block has both ends in the copy; one that leaves
        // the block itself has not.
        let lines = self
            .lines
            .iter()
            .filter(|line| line.src.block != i)
            .filter(|line| {
                std::iter::once(&line.src)
                    .chain(&line.dsts)
                    .all(|p| place.contains_key(&p.block))
            })
            .map(|line| {
                let mut line = line.clone();
                for p in std::iter::once(&mut line.src).chain(line.dsts.iter_mut()) {
                    p.block = place[&p.block];
                }
                line
            })
            .collect();
        BlockTree {
            inner: self.inner_path(i),
            blocks: taken.iter().map(|&b| self.blocks[b].clone()).collect(),
            lines,
        }
    }

    /// Adds a copy of `tree` (with the name, parent and position of its first
    /// block) and returns the index of that block. Every block, port and line
    /// gets a handle of its own.
    pub fn insert_tree(&mut self, tree: BlockTree, handles: &mut Handles) -> Result<usize> {
        for (what, have, more, most) in [
            ("blocks", self.blocks.len(), tree.blocks.len(), MAX_BLOCKS),
            ("lines", self.lines.len(), tree.lines.len(), MAX_LINES),
        ] {
            // A single block has a message of its own below.
            if more > 1 && have + more > most {
                return Err(format!(
                    "The copy does not fit: '{}' can hold {most} {what}.",
                    self.name
                ));
            }
        }
        let mut blocks = tree.blocks.into_iter();
        let top = blocks.next().ok_or("There is no block to copy.")?;
        // A block of the library has no ports yet; it gets those of its rule.
        let ports = (top.handle != 0.).then(|| top.ports.clone());
        let at = self.insert_block(top, handles)?;
        if let Some(ports) = ports {
            self.copy_ports(at, &ports, handles);
        }
        let inner = self.inner_path(at);
        let first = self.blocks.len();
        for mut rec in blocks {
            rec.parent = format!("{inner}{}", &rec.parent[tree.inner.len()..]);
            rec.handle = handles.next();
            let ports = std::mem::take(&mut rec.ports);
            self.blocks.push(rec);
            self.copy_ports(self.blocks.len() - 1, &ports, handles);
        }
        for mut line in tree.lines {
            for p in std::iter::once(&mut line.src).chain(line.dsts.iter_mut()) {
                // Place 0 is the copied block itself; no line inside ends there.
                p.block += first - 1;
            }
            line.handle = handles.next();
            self.lines.push(line);
        }
        Ok(at)
    }

    /// Gives block `i` as many ports as `from` has, with the same signal
    /// names and logging.
    fn copy_ports(&mut self, i: usize, from: &PortHandles, handles: &mut Handles) {
        let counts = PortCounts {
            inputs: from.inport.len(),
            outputs: from.outport.len(),
            state: from.state.len(),
        };
        self.resize_ports(i, counts, handles);
        let ports = &mut self.blocks[i].ports;
        ports.signals = from
            .signals
            .iter()
            .filter_map(|(old, props)| {
                [PortKind::Outport, PortKind::State]
                    .into_iter()
                    .find_map(|kind| {
                        let k = from.of(kind).iter().position(|h| h == old)?;
                        Some((ports.of(kind)[k], props.clone()))
                    })
            })
            .collect();
    }

    /// The ports of the subsystem at `parent` follow its port blocks: one
    /// input per Inport, then the Enable and the Trigger input; one output
    /// per Outport.
    pub fn sync_subsystem_ports(&mut self, parent: &str, handles: &mut Handles) {
        let Some(s) = self.subsystem_at(parent) else {
            return;
        };
        let count = |t: &str| {
            self.blocks
                .iter()
                .filter(|b| b.parent == parent && b.block_type == t)
                .count()
        };
        let counts = PortCounts {
            inputs: count("Inport")
                + count("EnablePort")
                + count("TriggerPort")
                + count("ActionPort"),
            outputs: count("Outport"),
            state: 0,
        };
        self.resize_ports(s, counts, handles);
    }

    /// The Enable, Trigger and Action inputs of the subsystem at `parent`
    /// follow its data inputs: when an Inport is added (`delta` 1) or
    /// removed (-1) inside it, the lines into those control inputs move with
    /// them (and a removed Inport's line, the last data input, goes), so an
    /// Enable line keeps driving the Enable port. Called after the Inport
    /// itself was added or removed, before the ports are resized.
    fn shift_control_lines(&mut self, parent: &str, delta: isize) {
        let Some(s) = self.subsystem_at(parent) else {
            return;
        };
        let data = self
            .blocks
            .iter()
            .filter(|b| b.parent == parent && b.block_type == "Inport")
            .count();
        let old = (data as isize - delta).max(0) as usize;
        if self.blocks[s].ports.of(PortKind::Inport).len() <= old {
            return;
        }
        let input = |p: &PortRef| p.block == s && p.kind == PortKind::Inport;
        if delta < 0 {
            self.drop_ports(|p| input(p) && p.port > data && p.port <= old);
        }
        for line in &mut self.lines {
            for p in line.dsts.iter_mut().filter(|p| input(p) && p.port > old) {
                p.port = (p.port as isize + delta) as usize;
            }
        }
        // Lines into the top ports are re-checked by resize_ports; a line
        // moved up lands on a port resize_ports is about to create.
    }

    /// Removes block `i` and every line or line branch attached to it.
    pub fn delete_block(&mut self, i: usize) {
        // A subsystem goes with its contents.
        if self.blocks[i].block_type == "SubSystem" && self.blocks[i].mask_type.is_empty() {
            let inner = self.inner_path(i);
            let below = format!("{inner}/");
            let handle = self.blocks[i].handle;
            while let Some(c) = self
                .blocks
                .iter()
                .position(|b| b.parent == inner || path_below(&b.parent, &below))
            {
                self.delete_block_only(c);
            }
            if let Some(i) = self.block_by_handle(handle) {
                self.delete_block_only(i);
            }
            return;
        }
        let parent = self.blocks[i].parent.clone();
        let is_port = matches!(
            self.blocks[i].block_type.as_str(),
            "Inport" | "Outport" | "EnablePort" | "TriggerPort" | "ActionPort"
        );
        let data_port = self.blocks[i].block_type == "Inport";
        self.delete_block_only(i);
        if data_port {
            self.shift_control_lines(&parent, -1);
        }
        if is_port && !parent.is_empty() {
            let mut h = Handles::default();
            // Removing ports allocates no handle.
            self.sync_subsystem_ports(&parent, &mut h);
        }
    }

    fn delete_block_only(&mut self, i: usize) {
        self.drop_ports(|p| p.block == i);
        let removed = self.blocks.remove(i);
        for line in &mut self.lines {
            for p in std::iter::once(&mut line.src).chain(line.dsts.iter_mut()) {
                if p.block > i {
                    p.block -= 1;
                }
            }
        }
        self.inferred_modelref_ports.retain_mut(|b| {
            if *b == i {
                false
            } else {
                if *b > i {
                    *b -= 1;
                }
                true
            }
        });
        if matches!(removed.block_type.as_str(), "Inport" | "Outport") {
            self.renumber_ports(&removed.block_type, &removed.parent);
        }
        self.dirty = true;
    }

    /// Port numbers of root Inport/Outport blocks stay 1..n after a deletion.
    fn renumber_ports(&mut self, block_type: &str, parent: &str) {
        let mut order: Vec<(f64, usize)> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.block_type == block_type && b.parent == parent)
            .map(|(i, b)| {
                (
                    b.param("Port")
                        .and_then(|p| p.trim().parse().ok())
                        .unwrap_or(f64::MAX),
                    i,
                )
            })
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (n, (_, i)) in order.into_iter().enumerate() {
            if let Some(k) = self.blocks[i].param_index("Port") {
                self.blocks[i].params[k].1 = (n + 1).to_string();
            }
        }
    }

    pub fn rename_block(&mut self, i: usize, name: &str) -> Result<()> {
        let parent = self.blocks[i].parent.clone();
        self.check_new_name(&parent, name, Some(i))?;
        let old = self.inner_path(i);
        self.blocks[i].name = name.to_string();
        if let Some(chart) = &mut self.blocks[i].chart {
            chart.name = name.to_string();
        }
        let new = self.inner_path(i);
        let below = format!("{old}/");
        for b in &mut self.blocks {
            if b.parent == old {
                b.parent = new.clone();
            } else if path_below(&b.parent, &below) {
                b.parent = format!("{new}/{}", &b.parent[below.len()..]);
            }
        }
        self.dirty = true;
        Ok(())
    }

    /// Sets a dialog parameter (stored verbatim). A parameter that sets the
    /// number of ports updates the ports; lines on removed ports are deleted.
    pub fn set_block_param(
        &mut self,
        i: usize,
        name: &str,
        value: &str,
        handles: &mut Handles,
    ) -> Result<()> {
        let path = self.block_path(i);
        let block = &self.blocks[i];
        let k = block.param_index(name).ok_or_else(|| {
            format!(
                "'{path}' ({} block) does not have a parameter named '{name}'.",
                block.block_type
            )
        })?;
        if value.len() > MAX_VALUE {
            return Err(format!(
                "The value of '{}' of '{path}' exceeds {MAX_VALUE} bytes.",
                block.params[k].0
            ));
        }
        let key = block.params[k].0.clone();
        if library::is_port_param(block.rule(), &key) {
            let mut trial = block.params.clone();
            trial[k].1 = value.to_string();
            let counts = library::port_counts(block.rule(), &trial)
                .map_err(|e| format!("Error in '{path}': {e}"))?;
            self.blocks[i].params = trial;
            self.resize_ports(i, counts, handles);
        } else {
            if let Some(chart) = &mut self.blocks[i].chart {
                sync_chart_param(chart, &key, value, &path)?;
            }
            self.blocks[i].params[k].1 = value.to_string();
            if self.blocks[i].block_type == "SubSystem"
                && self.blocks[i].mask_type == "Slider Gain"
                && key.eq_ignore_ascii_case("Gain")
                && let Some((_, _, vals)) = super::live::parse_numeric_literal(value)
            {
                let min_v = vals.iter().copied().fold(f64::INFINITY, f64::min);
                let max_v = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                if let (Some(low_i), Some(high_i)) = (
                    self.blocks[i].param_index("Low"),
                    self.blocks[i].param_index("High"),
                ) && let (Some((_, _, low_vals)), Some((_, _, high_vals))) = (
                    super::live::parse_numeric_literal(&self.blocks[i].params[low_i].1),
                    super::live::parse_numeric_literal(&self.blocks[i].params[high_i].1),
                ) && low_vals.len() == 1
                    && high_vals.len() == 1
                    && low_vals[0] <= high_vals[0]
                {
                    if min_v < low_vals[0] {
                        self.blocks[i].params[low_i].1 = super::live::format_tune_scalar(min_v);
                    }
                    if max_v > high_vals[0] {
                        self.blocks[i].params[high_i].1 = super::live::format_tune_scalar(max_v);
                    }
                }
            }
        }
        self.dirty = true;
        Ok(())
    }

    pub fn set_block_attr(&mut self, i: usize, k: usize, value: &str) -> Result<()> {
        if value.len() > MAX_VALUE {
            return Err(format!("A block property value exceeds {MAX_VALUE} bytes."));
        }
        self.blocks[i].attrs[k].1 = value.to_string();
        self.dirty = true;
        Ok(())
    }

    pub fn set_position(&mut self, i: usize, position: [f64; 4]) {
        self.blocks[i].position = position;
        self.dirty = true;
    }

    /// Stage 2 a1 (replace_block): block `i` takes the type, the mask type
    /// and the dialog parameters of `fresh` and `counts` ports; its name,
    /// parent, position, handle and the lines on the ports it keeps stay.
    pub fn replace_block_with(
        &mut self,
        i: usize,
        fresh: BlockRec,
        counts: PortCounts,
        handles: &mut Handles,
    ) {
        let b = &mut self.blocks[i];
        b.block_type = fresh.block_type;
        b.mask_type = fresh.mask_type;
        b.params = fresh.params;
        b.chart = fresh.chart;
        if let Some(chart) = &mut b.chart {
            chart.name = b.name.clone();
        }
        self.resize_ports(i, counts, handles);
        self.dirty = true;
    }

    /// Synchronizes block `i`'s input and output ports with its Stateflow
    /// chart model's Input/Output data and events.
    pub fn sync_chart_ports(&mut self, i: usize, handles: &mut Handles) {
        let Some(block) = self.blocks.get_mut(i) else {
            return;
        };
        let Some(chart) = block.chart.as_mut() else {
            return;
        };
        // The chart payload is authoritative after an import or chart edit.
        let toggle = |enabled: bool| if enabled { "on" } else { "off" };
        for (key, value) in &mut block.params {
            let text = match key.as_str() {
                "ChartUpdate" => chart.chart_update.dialog_str(),
                "SampleTime" => &chart.sample_time,
                "ActionLanguage" => chart.action_language.as_str(),
                "ExecuteAtInitialization" => toggle(chart.execute_at_initialization),
                "EnableZeroCrossing" => toggle(chart.enable_zero_crossing),
                "EnableNonTerminalStates" => toggle(chart.enable_non_terminal_states),
                "NonTerminalMaxIterations" => {
                    *value = chart.non_terminal_max_iterations.to_string();
                    continue;
                }
                "NonTerminalUnstableBehavior" => chart.non_terminal_unstable_behavior.as_str(),
                _ => continue,
            };
            if value != text {
                *value = text.to_owned();
            }
        }
        chart.renumber_ports();
        let counts = chart.port_counts();
        self.resize_ports(i, counts, handles);
        self.dirty = true;
    }

    /// Resizes block `i`'s ports to `counts` (used by `ModelReference` when
    /// `ModelName` changes or during file load).
    pub fn set_block_port_counts(&mut self, i: usize, counts: PortCounts, handles: &mut Handles) {
        self.resize_ports(i, counts, handles);
        self.dirty = true;
    }

    fn resize_ports(&mut self, i: usize, counts: PortCounts, handles: &mut Handles) {
        for (kind, n) in [
            (PortKind::Inport, counts.inputs),
            (PortKind::Outport, counts.outputs),
            (PortKind::State, counts.state),
        ] {
            let have = self.blocks[i].ports.of(kind).len();
            if n < have {
                self.drop_ports(|p| p.block == i && p.kind == kind && p.port > n);
                let ports = &mut self.blocks[i].ports;
                let gone = ports.of_mut(kind).split_off(n);
                ports.signals.retain(|(h, _)| !gone.contains(h));
            }
            for _ in have..n {
                let h = handles.next();
                self.blocks[i].ports.of_mut(kind).push(h);
            }
        }
    }

    /// Removes the lines whose source matches, and the branches whose
    /// destination matches (a line left without destinations goes too).
    fn drop_ports(&mut self, gone: impl Fn(&PortRef) -> bool) {
        self.lines.retain_mut(|line| {
            if gone(&line.src) {
                return false;
            }
            line.dsts.retain(|d| !gone(d));
            !line.dsts.is_empty()
        });
    }

    pub fn line_into(&self, dst: PortRef) -> Option<usize> {
        self.lines.iter().position(|l| l.dsts.contains(&dst))
    }
    pub fn line_from(&self, src: PortRef) -> Option<usize> {
        self.lines.iter().position(|l| l.src == src)
    }

    fn port_name(&self, p: PortRef) -> String {
        format!(
            "{} {} of '{}'",
            kind_name(p.kind),
            p.port,
            self.block_path(p.block)
        )
    }

    fn check_port(&self, p: PortRef) -> Result<()> {
        let n = self.blocks[p.block].ports.of(p.kind).len();
        if p.port == 0 || p.port > n {
            return Err(format!(
                "'{}' has no {} {}.",
                self.block_path(p.block),
                kind_name(p.kind),
                p.port
            ));
        }
        Ok(())
    }

    /// Connects `src` to `dst`. A source that already feeds a line gets one
    /// more branch on that line. Returns the line handle.
    pub fn connect(&mut self, src: PortRef, dst: PortRef, handles: &mut Handles) -> Result<f64> {
        if src.kind == PortKind::Inport {
            return Err(format!(
                "The source {} is an input port.",
                self.port_name(src)
            ));
        }
        if dst.kind != PortKind::Inport {
            return Err(format!(
                "The destination {} is not an input port.",
                self.port_name(dst)
            ));
        }
        self.check_port(src)?;
        self.check_port(dst)?;
        if self.line_into(dst).is_some() {
            return Err(format!(
                "The destination {} is already connected.",
                self.port_name(dst)
            ));
        }
        self.dirty = true;
        if let Some(l) = self.line_from(src) {
            self.lines[l].dsts.push(dst);
            return Ok(self.lines[l].handle);
        }
        if self.lines.len() >= MAX_LINES {
            return Err(format!(
                "'{}' already holds the maximum of {MAX_LINES} lines.",
                self.name
            ));
        }
        let handle = handles.next();
        self.lines.push(Line {
            src,
            dsts: vec![dst],
            handle,
        });
        Ok(handle)
    }

    /// Removes the branch from `src` to `dst`.
    pub fn disconnect(&mut self, src: PortRef, dst: PortRef) -> Result<()> {
        let l = self
            .lines
            .iter()
            .position(|l| l.src == src && l.dsts.contains(&dst))
            .ok_or_else(|| {
                format!(
                    "There is no line from {} to {}.",
                    self.port_name(src),
                    self.port_name(dst)
                )
            })?;
        self.lines[l].dsts.retain(|d| *d != dst);
        if self.lines[l].dsts.is_empty() {
            self.lines.remove(l);
        }
        self.dirty = true;
        Ok(())
    }

    pub fn delete_line(&mut self, l: usize) {
        self.lines.remove(l);
        self.dirty = true;
    }
}

/// Validates and mirrors a Chart block's dialog parameter onto its
/// [`super::stateflow::model::ChartModel`].
pub(crate) fn sync_chart_param(
    chart: &mut super::stateflow::model::ChartModel,
    key: &str,
    value: &str,
    path: &str,
) -> Result<()> {
    use super::stateflow::model::{ActionLanguage, ChartUpdate, UnstableBehavior};
    let on_off = |val: &str| -> Result<bool> {
        let t = val.trim();
        if t.eq_ignore_ascii_case("on") {
            Ok(true)
        } else if t.eq_ignore_ascii_case("off") {
            Ok(false)
        } else {
            Err(format!(
                "Error in '{path}': parameter '{key}' must be 'on' or 'off', not '{t}'"
            ))
        }
    };
    match key {
        "ChartUpdate" => {
            chart.chart_update =
                ChartUpdate::parse(value).map_err(|e| format!("Error in '{path}': {e}"))?;
        }
        "SampleTime" => {
            chart.sample_time = value.trim().to_string();
        }
        "ActionLanguage" => {
            chart.action_language =
                ActionLanguage::parse(value).map_err(|e| format!("Error in '{path}': {e}"))?;
        }
        "ExecuteAtInitialization" => {
            chart.execute_at_initialization = on_off(value)?;
        }
        "EnableZeroCrossing" => {
            chart.enable_zero_crossing = on_off(value)?;
        }
        "EnableNonTerminalStates" => {
            chart.enable_non_terminal_states = on_off(value)?;
        }
        "NonTerminalMaxIterations" => {
            let n: u32 = value.trim().parse().map_err(|_| {
                format!(
                    "Error in '{path}': NonTerminalMaxIterations must be a positive integer, not '{}'",
                    value.trim()
                )
            })?;
            if n == 0 {
                return Err(format!(
                    "Error in '{path}': NonTerminalMaxIterations must be at least 1"
                ));
            }
            chart.non_terminal_max_iterations = n;
        }
        "NonTerminalUnstableBehavior" => {
            chart.non_terminal_unstable_behavior =
                UnstableBehavior::parse(value).map_err(|e| format!("Error in '{path}': {e}"))?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(d: &mut Diagram, h: &mut Handles, path: &str, name: &str) -> usize {
        let row = library::lookup(path).unwrap();
        d.insert_block(BlockRec::from_library(row, name), h)
            .unwrap()
    }
    fn port(block: usize, port: usize, kind: PortKind) -> PortRef {
        PortRef { block, port, kind }
    }

    #[test]
    fn handles_are_unique_and_read_back_from_four_decimals() {
        let mut h = Handles::default();
        let a = h.next();
        let b = h.next();
        assert_ne!(a, b);
        assert_eq!(b, 2.0001);
    }

    #[test]
    fn fan_out_is_one_line_and_removed_ports_drop_their_lines() {
        let mut h = Handles::default();
        let mut d = Diagram::new("m", h.next());
        let c = block(&mut d, &mut h, "simulink/Sources/Constant", "C");
        let s = block(&mut d, &mut h, "simulink/Math Operations/Sum", "S");
        let a = d
            .connect(
                port(c, 1, PortKind::Outport),
                port(s, 1, PortKind::Inport),
                &mut h,
            )
            .unwrap();
        let b = d
            .connect(
                port(c, 1, PortKind::Outport),
                port(s, 2, PortKind::Inport),
                &mut h,
            )
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(d.lines.len(), 1);
        assert!(
            d.connect(
                port(c, 1, PortKind::Outport),
                port(s, 2, PortKind::Inport),
                &mut h
            )
            .unwrap_err()
            .contains("already connected")
        );
        d.set_block_param(s, "inputs", "|+", &mut h).unwrap();
        assert_eq!(d.blocks[s].ports.inport.len(), 1);
        assert_eq!(d.lines[0].dsts, vec![port(s, 1, PortKind::Inport)]);
        assert_eq!(d.blocks[s].param("Inputs"), Some("|+"));
        assert!(d.set_block_param(s, "Inputs", "+x", &mut h).is_err());
        assert_eq!(d.blocks[s].param("Inputs"), Some("|+"));
        d.delete_block(c);
        assert!(d.lines.is_empty());
        assert_eq!(d.blocks[0].name, "S");
    }

    #[test]
    fn signal_properties_belong_to_the_source_port() {
        let mut h = Handles::default();
        let mut d = Diagram::new("m", h.next());
        let s = block(&mut d, &mut h, "simulink/Math Operations/Sum", "S");
        let out = port(s, 1, PortKind::Outport);
        assert_eq!(d.signal(out), SignalProps::default());
        d.set_signal(out, |p| p.logged = true).unwrap();
        d.set_signal(out, |p| p.name = "total".into()).unwrap();
        assert_eq!(
            d.signal(out),
            SignalProps {
                name: "total".into(),
                logged: true
            }
        );
        // Back at the defaults the entry is dropped.
        d.set_signal(out, |p| *p = SignalProps::default()).unwrap();
        assert!(d.blocks[s].ports.signals.is_empty());
        // Input ports and missing ports have no signal.
        let e = d
            .set_signal(port(s, 1, PortKind::Inport), |p| p.logged = true)
            .unwrap_err();
        assert!(e.contains("input port 1 of 'm/S'"), "{e}");
        assert!(
            d.set_signal(port(s, 2, PortKind::Outport), |p| p.logged = true)
                .is_err()
        );
        assert_eq!(
            d.signal(port(s, 1, PortKind::Inport)),
            SignalProps::default()
        );
        let e = d
            .set_signal(out, |p| p.name = "n".repeat(MAX_NAME + 1))
            .unwrap_err();
        assert!(e.contains("limited to"), "{e}");
        assert_eq!(d.signal(out).name, "");
    }

    #[test]
    fn unique_names_and_port_numbers() {
        let mut h = Handles::default();
        let mut d = Diagram::new("m", h.next());
        block(&mut d, &mut h, "simulink/Math Operations/Gain", "Gain");
        assert_eq!(d.unique_name("Gain"), "Gain1");
        block(&mut d, &mut h, "simulink/Math Operations/Gain", "Gain1");
        assert_eq!(d.unique_name("Gain1"), "Gain2");
        assert_eq!(d.unique_name("Sum"), "Sum");
        let i1 = block(&mut d, &mut h, "simulink/Sources/In1", "a");
        let i2 = block(&mut d, &mut h, "simulink/Sources/In1", "b");
        assert_eq!(d.blocks[i2].param("Port"), Some("2"));
        d.delete_block(i1);
        assert_eq!(d.blocks[i2 - 1].param("Port"), Some("1"));
    }
}
