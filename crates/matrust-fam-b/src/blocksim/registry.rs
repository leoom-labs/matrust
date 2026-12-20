//! Loaded diagrams of one interpreter session, the current system (gcs) and
//! block (gcb), handle allocation and block-path parsing.
use super::diagram::{Diagram, Handles, PortRef, Result, escape_name};

/// Upper bound on loaded diagrams.
pub const MAX_DIAGRAMS: usize = 256;

/// An object named by a path or a handle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Obj {
    Model(usize),
    Block(usize, usize),
    Line(usize, usize),
    Port(usize, PortRef),
}

impl Obj {
    pub fn model(self) -> usize {
        match self {
            Obj::Model(m) | Obj::Block(m, _) | Obj::Line(m, _) | Obj::Port(m, _) => m,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub diagrams: Vec<Diagram>,
    pub handles: Handles,
    /// Handle of the current system's diagram.
    current_system: Option<f64>,
    /// Handle of the current block.
    current_block: Option<f64>,
    /// Live views and Display values of each model (stage 3 a).
    pub live: super::live::Models,
    /// Bumped on every change: by the mutating methods here and, for edits
    /// made through the public `diagrams` field, by [`Registry::revision`]
    /// when the diagrams' fingerprint differs from the one it last saw.
    revision: u64,
    /// Fingerprint of the diagrams at the last [`Registry::revision`] call.
    seen: u64,
    /// The model last named by `open_system`, and how many times one was,
    /// so opening the same model again is noticed. `load_system` and a sim
    /// that reads a file do not set this.
    opened: Option<f64>,
    opens: u64,
    /// Last compiled sorted execution order per model handle (handle bits ->
    /// `(block_path, block_handle)` in sorted order), populated by `update` / `sim`.
    sorted_orders: std::collections::BTreeMap<u64, Vec<(String, f64)>>,
}

/// What the desktop Block Diagram tool reads: the loaded model names, a
/// copy of one model and the revision it belongs to.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub models: Vec<String>,
    /// The model asked for; `None` when it is not loaded or when the
    /// revision equals the one the caller already has.
    pub diagram: Option<Diagram>,
    pub revision: u64,
    /// (name, count) of the last model named by open_system.
    pub opened: Option<(String, u64)>,
}

fn port_kind_code(kind: super::diagram::PortKind) -> u8 {
    match kind {
        super::diagram::PortKind::Inport => 0,
        super::diagram::PortKind::Outport => 1,
        super::diagram::PortKind::State => 2,
    }
}

/// Hash of everything a view of the diagrams shows (names, types, dialog
/// values, positions, hierarchy, ports, lines, the model workspace, the
/// file path, dirty flags). No diagram hashes to 0, so a session that never
/// builds one stays at revision 0.
fn fingerprint(diagrams: &[Diagram]) -> u64 {
    use std::hash::{Hash, Hasher};
    if diagrams.is_empty() {
        return 0;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    diagrams.len().hash(&mut h);
    for d in diagrams {
        d.name.hash(&mut h);
        d.handle.to_bits().hash(&mut h);
        d.dirty.hash(&mut h);
        d.config.hash(&mut h);
        d.blocks.len().hash(&mut h);
        for b in &d.blocks {
            b.name.hash(&mut h);
            b.block_type.hash(&mut h);
            b.mask_type.hash(&mut h);
            b.params.hash(&mut h);
            b.attrs.hash(&mut h);
            b.parent.hash(&mut h);
            b.handle.to_bits().hash(&mut h);
            for v in b.position {
                v.to_bits().hash(&mut h);
            }
            for ports in [&b.ports.inport, &b.ports.outport, &b.ports.state] {
                ports.len().hash(&mut h);
                for p in ports {
                    p.to_bits().hash(&mut h);
                }
            }
            for (p, props) in &b.ports.signals {
                p.to_bits().hash(&mut h);
                props.name.hash(&mut h);
                props.logged.hash(&mut h);
            }
            if let Some(chart) = &b.chart {
                hash_chart(chart, &mut h);
            }
        }
        d.lines.len().hash(&mut h);
        for l in &d.lines {
            l.handle.to_bits().hash(&mut h);
            for p in std::iter::once(&l.src).chain(&l.dsts) {
                (p.block, p.port, port_kind_code(p.kind)).hash(&mut h);
            }
            l.dsts.len().hash(&mut h);
        }
        d.file.hash(&mut h);
        d.workspace.len().hash(&mut h);
        for (name, value) in &d.workspace {
            name.hash(&mut h);
            hash_array(value, &mut h);
        }
    }
    h.finish()
}

/// Content hash of a Stateflow chart model so handle edits bump `revision`.
fn hash_chart(chart: &super::stateflow::model::ChartModel, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    chart.id.hash(h);
    chart.name.hash(h);
    chart.decomposition.as_str().hash(h);
    chart.action_language.as_str().hash(h);
    chart.chart_update.as_str().hash(h);
    chart.sample_time.hash(h);
    chart.execute_at_initialization.hash(h);
    chart.enable_zero_crossing.hash(h);
    chart.enable_non_terminal_states.hash(h);
    chart.non_terminal_max_iterations.hash(h);
    chart.non_terminal_unstable_behavior.as_str().hash(h);
    chart.next_id.hash(h);
    chart.states.len().hash(h);
    for s in &chart.states {
        (s.id, s.parent_id, &s.name, &s.label_string).hash(h);
        (s.decomposition.as_str(), s.execution_order).hash(h);
        for v in s.position {
            v.to_bits().hash(h);
        }
    }
    chart.transitions.len().hash(h);
    for t in &chart.transitions {
        (
            t.id,
            t.parent_id,
            t.source,
            t.destination,
            &t.label_string,
            t.execution_order,
        )
            .hash(h);
        t.source_o_clock.to_bits().hash(h);
        t.destination_o_clock.to_bits().hash(h);
        for v in t.mid_point {
            v.to_bits().hash(h);
        }
        for v in t.label_position {
            v.to_bits().hash(h);
        }
    }
    chart.junctions.len().hash(h);
    for j in &chart.junctions {
        (j.id, j.parent_id, j.kind.as_str()).hash(h);
        for v in j.position {
            v.to_bits().hash(h);
        }
    }
    chart.data.len().hash(h);
    for d in &chart.data {
        (
            d.id,
            d.parent_id,
            &d.name,
            d.scope.as_str(),
            d.port,
            &d.data_type,
            &d.size,
            &d.initial_value,
            d.update_method.as_str(),
        )
            .hash(h);
    }
    chart.events.len().hash(h);
    for e in &chart.events {
        (
            e.id,
            e.parent_id,
            &e.name,
            e.scope.as_str(),
            e.trigger.as_str(),
            e.port,
        )
            .hash(h);
    }
    chart.functions.len().hash(h);
    for f in &chart.functions {
        (f.id, f.parent_id, &f.name, &f.label_string).hash(h);
        for v in f.position {
            v.to_bits().hash(h);
        }
    }
    chart.em_functions.len().hash(h);
    for f in &chart.em_functions {
        (f.id, f.parent_id, &f.name, &f.script).hash(h);
        for v in f.position {
            v.to_bits().hash(h);
        }
    }
}

/// Content hash of a model-workspace value. A second `assignin` on an
/// already-dirty model changes this and therefore the revision.
fn hash_array(a: &crate::Array, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    a.dims().hash(h);
    match a {
        crate::Array::Numeric(m) => {
            1u8.hash(h);
            for x in m.data() {
                x.to_bits().hash(h);
            }
        }
        crate::Array::Complex(m) => {
            2u8.hash(h);
            for x in m.data() {
                x.re.to_bits().hash(h);
                x.im.to_bits().hash(h);
            }
        }
        crate::Array::Logical(m) => {
            3u8.hash(h);
            m.data().hash(h);
        }
        crate::Array::Character(m) => {
            4u8.hash(h);
            m.units().hash(h);
        }
        crate::Array::Typed(m) => {
            5u8.hash(h);
            (m.class() as u8).hash(h);
            m.to_le_bytes().hash(h);
        }
        crate::Array::Struct(s) => {
            6u8.hash(h);
            s.field_names().hash(h);
            let n = s.slot_count();
            n.hash(h);
            for i in 0..n {
                if let Ok(slot) = s.slot(i) {
                    hash_array(slot, h);
                }
            }
        }
        crate::Array::Str(s) => {
            7u8.hash(h);
            for item in s.data() {
                item.as_deref().hash(h);
            }
        }
        crate::Array::Cell(c) => {
            8u8.hash(h);
            let n = c.len();
            n.hash(h);
            for i in 0..n {
                if let Ok(slot) = c.get_linear(i) {
                    hash_array(slot, h);
                }
            }
        }
        _ => 0u8.hash(h),
    }
}

/// Splits a path at single slashes; "//" is a literal slash inside a name.
pub fn split_path(path: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' {
            if chars.peek() == Some(&'/') {
                chars.next();
                parts.last_mut().unwrap().push('/');
            } else {
                parts.push(String::new());
            }
        } else {
            parts.last_mut().unwrap().push(c);
        }
    }
    parts
}

/// A valid model name: a MATLAB identifier of at most 63 characters.
pub fn valid_model_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_alphabetic()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

pub fn invalid_name(path: &str) -> String {
    format!("Invalid Simulink object name: '{path}'.")
}

impl Registry {
    pub fn model_index(&self, name: &str) -> Option<usize> {
        self.diagrams.iter().position(|d| d.name == name)
    }

    pub fn model_by_handle(&self, handle: f64) -> Option<usize> {
        self.diagrams
            .iter()
            .position(|d| d.handle.to_bits() == handle.to_bits())
    }

    /// Creates an empty model and makes it the current system.
    pub fn new_model(&mut self, name: &str) -> Result<usize> {
        if !valid_model_name(name) {
            return Err(format!(
                "Invalid model name '{name}': use a letter followed by letters, digits or underscores, at most 63 characters."
            ));
        }
        if self.model_index(name).is_some() {
            return Err(format!("A model named '{name}' is already loaded."));
        }
        if self.diagrams.len() >= MAX_DIAGRAMS {
            return Err(format!("At most {MAX_DIAGRAMS} models can be loaded."));
        }
        let h = self.handles.next();
        self.diagrams.push(Diagram::new(name, h));
        self.current_system = Some(h);
        self.revision += 1;
        Ok(self.diagrams.len() - 1)
    }

    /// Adds a diagram read from a file (its handles come from
    /// `self.handles`) and makes it the current system.
    pub fn adopt(&mut self, d: Diagram) -> Result<usize> {
        if self.model_index(&d.name).is_some() {
            return Err(format!("A model named '{}' is already loaded.", d.name));
        }
        if self.diagrams.len() >= MAX_DIAGRAMS {
            return Err(format!("At most {MAX_DIAGRAMS} models can be loaded."));
        }
        self.current_system = Some(d.handle);
        self.diagrams.push(d);
        self.revision += 1;
        Ok(self.diagrams.len() - 1)
    }

    /// Renames model `m` (saving under a new name does).
    pub fn rename(&mut self, m: usize, name: &str) -> Result<()> {
        if self.diagrams[m].name == name {
            return Ok(());
        }
        if !valid_model_name(name) {
            return Err(format!(
                "Invalid model name '{name}': use a letter followed by letters, digits or underscores, at most 63 characters."
            ));
        }
        if self.model_index(name).is_some() {
            return Err(format!("A model named '{name}' is already loaded."));
        }
        let handle = self.diagrams[m].handle;
        self.diagrams[m].name = name.to_string();
        self.sorted_orders.remove(&handle.to_bits());
        self.revision += 1;
        Ok(())
    }

    /// An unused name `untitled`, `untitled1`, ...
    pub fn untitled_name(&self) -> String {
        let mut n = 0;
        loop {
            let name = if n == 0 {
                "untitled".to_string()
            } else {
                format!("untitled{n}")
            };
            if self.model_index(&name).is_none() {
                return name;
            }
            n += 1;
        }
    }

    /// Unloads model `m` (unsaved changes are discarded).
    pub fn close(&mut self, m: usize) {
        let d = self.diagrams.remove(m);
        if self.current_system == Some(d.handle) {
            self.current_system = self.diagrams.last().map(|d| d.handle);
        }
        if let Some(b) = self.current_block
            && d.blocks.iter().any(|x| x.handle == b)
        {
            self.current_block = None;
        }
        if self.opened == Some(d.handle) {
            self.opened = None;
        }
        self.sorted_orders.remove(&d.handle.to_bits());
        self.revision += 1;
    }

    /// The object at a full path ("m", "m/Gain", "m/a//b" for block "a/b").
    pub fn resolve_path(&self, path: &str) -> Result<Obj> {
        let parts = split_path(path);
        let m = self
            .model_index(&parts[0])
            .ok_or_else(|| invalid_name(path))?;
        match parts.len() {
            1 => Ok(Obj::Model(m)),
            n => {
                let parent: Vec<String> = parts[1..n - 1].iter().map(|p| escape_name(p)).collect();
                self.diagrams[m]
                    .block_in(&parent.join("/"), &parts[n - 1])
                    .map(|b| Obj::Block(m, b))
                    .ok_or_else(|| invalid_name(path))
            }
        }
    }

    pub fn resolve_handle(&self, h: f64) -> Result<Obj> {
        for (m, d) in self.diagrams.iter().enumerate() {
            if d.handle == h {
                return Ok(Obj::Model(m));
            }
            if let Some(b) = d.block_by_handle(h) {
                return Ok(Obj::Block(m, b));
            }
            if let Some(l) = d.line_by_handle(h) {
                return Ok(Obj::Line(m, l));
            }
            if let Some(p) = d.port_by_handle(h) {
                return Ok(Obj::Port(m, p));
            }
        }
        Err(format!("Invalid Simulink object handle: {h}."))
    }

    pub fn handle_of(&self, obj: Obj) -> f64 {
        match obj {
            Obj::Model(m) => self.diagrams[m].handle,
            Obj::Block(m, b) => self.diagrams[m].blocks[b].handle,
            Obj::Line(m, l) => self.diagrams[m].lines[l].handle,
            Obj::Port(m, p) => self.diagrams[m].port_handle(p),
        }
    }

    /// Full path of a model or block; for a line or port, its parent's path.
    pub fn full_path(&self, obj: Obj) -> String {
        match obj {
            Obj::Model(m) | Obj::Line(m, _) => self.diagrams[m].name.clone(),
            Obj::Block(m, b) => self.diagrams[m].block_path(b),
            Obj::Port(m, p) => self.diagrams[m].block_path(p.block),
        }
    }

    pub fn current_system(&self) -> Option<usize> {
        let h = self.current_system?;
        self.diagrams.iter().position(|d| d.handle == h)
    }
    /// Makes `m` the current system (gcs). Does not change which model the
    /// Block Diagram shows; [`Registry::note_open`] does that, and only
    /// `open_system` calls it.
    pub fn set_current_system(&mut self, m: usize) {
        self.current_system = Some(self.diagrams[m].handle);
        self.revision += 1;
    }
    /// Records an explicit `open_system` of model `m` (the Block Diagram
    /// follows this). `load_system` and a sim that reads a file do not.
    pub fn note_open(&mut self, m: usize) {
        self.opened = Some(self.diagrams[m].handle);
        self.opens += 1;
        self.revision += 1;
    }
    pub fn current_block(&self) -> Option<(usize, usize)> {
        let h = self.current_block?;
        self.diagrams
            .iter()
            .enumerate()
            .find_map(|(m, d)| d.block_by_handle(h).map(|b| (m, b)))
    }
    pub fn set_current_block(&mut self, m: usize, b: usize) {
        self.current_block = Some(self.diagrams[m].blocks[b].handle);
        self.current_system = Some(self.diagrams[m].handle);
        self.revision += 1;
    }

    /// The revision: bumped by every mutating method, and here when the
    /// diagrams changed through the public fields since the last call.
    pub fn revision(&mut self) -> u64 {
        let now = fingerprint(&self.diagrams);
        if now != self.seen {
            self.seen = now;
            self.revision += 1;
        }
        self.revision
    }

    /// The model names, a copy of model `name` unless the caller's
    /// revision `since` is current, and the revision.
    pub fn snapshot(&mut self, name: Option<&str>, since: u64) -> Snapshot {
        let revision = self.revision();
        let diagram = name
            .filter(|_| revision != since)
            .and_then(|n| self.model_index(n))
            .map(|m| self.diagrams[m].clone());
        let opened = self.opened.and_then(|h| {
            self.diagrams
                .iter()
                .find(|d| d.handle == h)
                .map(|d| (d.name.clone(), self.opens))
        });
        Snapshot {
            models: self.diagrams.iter().map(|d| d.name.clone()).collect(),
            diagram,
            revision,
            opened,
        }
    }

    /// Name of `m`'s block `b` as written in a path.
    pub fn block_segment(&self, m: usize, b: usize) -> String {
        escape_name(&self.diagrams[m].blocks[b].name)
    }

    /// Stores the last compiled sorted execution order `(block_path, handle)`
    /// for model `handle` (from `'update'` or `sim`).
    pub fn set_sorted_order(&mut self, handle: f64, entries: Vec<(String, f64)>) {
        self.sorted_orders.insert(handle.to_bits(), entries);
    }

    /// Index of `block_path` in model `handle`'s last compiled sorted order.
    pub fn sorted_order_of(&self, handle: f64, block_path: &str) -> Option<usize> {
        self.sorted_orders
            .get(&handle.to_bits())?
            .iter()
            .position(|(p, _)| p == block_path)
    }

    /// Last compiled sorted list of `(block_path, block_handle)` for model `handle`.
    pub fn sorted_list(&self, handle: f64) -> Option<&[(String, f64)]> {
        self.sorted_orders.get(&handle.to_bits()).map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_at_single_slashes() {
        assert_eq!(split_path("m/Gain"), ["m", "Gain"]);
        assert_eq!(split_path("m/a//b"), ["m", "a/b"]);
        assert_eq!(split_path("m"), ["m"]);
    }

    #[test]
    fn models_resolve_and_close() {
        let mut r = Registry::default();
        let m = r.new_model("m").unwrap();
        assert!(r.new_model("m").unwrap_err().contains("'m'"));
        assert!(r.new_model("1x").is_err());
        assert_eq!(r.resolve_path("m"), Ok(Obj::Model(m)));
        assert!(r.resolve_path("m/x").unwrap_err().contains("'m/x'"));
        assert!(r.resolve_path("m/x/y").unwrap_err().contains("'m/x/y'"));
        let h = r.diagrams[m].handle;
        assert_eq!(r.resolve_handle(h), Ok(Obj::Model(m)));
        assert_eq!(r.current_system(), Some(m));
        r.close(m);
        assert_eq!(r.current_system(), None);
        assert!(r.resolve_handle(h).is_err());
        let again = r.new_model("m").unwrap();
        assert_ne!(r.diagrams[again].handle, h);
    }

    #[test]
    fn revision_bumps_on_methods_and_field_edits() {
        let mut r = Registry::default();
        let r0 = r.revision();
        assert_eq!(r.revision(), r0);
        let m = r.new_model("m").unwrap();
        let r1 = r.revision();
        assert!(r1 > r0);
        assert_eq!(r.revision(), r1);
        r.diagrams[m]
            .blocks
            .push(super::super::diagram::BlockRec::from_library(
                super::super::library::row_for("Gain", "").unwrap(),
                "Gain",
            ));
        let r2 = r.revision();
        assert!(r2 > r1);
        r.diagrams[m].blocks[0].position[0] = 5.;
        assert!(r.revision() > r2);
        let s = r.snapshot(Some("m"), 0);
        assert_eq!(s.models, ["m"]);
        assert_eq!(s.diagram.unwrap().blocks.len(), 1);
        assert!(r.snapshot(Some("m"), s.revision).diagram.is_none());
        assert_eq!(s.opened, None);
        r.set_current_system(m);
        assert_eq!(r.snapshot(None, 0).opened, None, "gcs is not an open");
        r.note_open(m);
        assert_eq!(r.snapshot(None, 0).opened, Some(("m".into(), 1)));
    }
}
