//! Stage 2 piece r2 blocks: Goto, From, Goto Tag Visibility, Data Store
//! Memory / Read / Write (Signal Routing); IC, Signal Specification, Width,
//! Probe, Rate Transition (Signal Attributes). Behaviour follows the public
//! reference pages (https://www.mathworks.com/help/simulink/slref/<block>.html).
//!
//! Goto / From are virtual: [`resolve_tags`] rewires every line leaving a
//! From to the source that feeds the matching Goto before the execution
//! order is sorted. Data stores and the blocks that need the resolved sample
//! time of their input are built by [`Links`], which shares one store per
//! Data Store Memory and hands the rates over after compile resolves them.
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock, whole_steps};
use super::super::diagram::{Diagram, PortRef};
use super::super::signal::{DType, Dims, Signal, at};
use super::{Params, common_dims};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// A Goto tag must be a valid MATLAB identifier.
fn tag_of(p: &Params) -> R<String> {
    let tag = p.text("GotoTag")?.trim().to_string();
    identifier(&tag, "GotoTag")?;
    Ok(tag)
}

fn identifier(name: &str, param: &str) -> R<()> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 63;
    if ok {
        Ok(())
    } else {
        Err(format!(
            "parameter '{param}' ('{name}') must be a valid identifier: a letter, then letters, digits or underscores (at most 63)"
        ))
    }
}

/// Subsystem `outer` is `inner` or contains it (parents are paths).
fn within(outer: &str, inner: &str) -> bool {
    outer.is_empty()
        || inner == outer
        || inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Visibility region of one `Goto` block.
#[derive(Clone, Copy, Debug)]
enum GotoScope<'a> {
    /// Visible only to `From` blocks with `parent == own`.
    Local(&'a str),
    /// Visible to `From` blocks at or below `vis_parent` (the `Goto Tag Visibility`
    /// block's subsystem).
    Scoped(&'a str),
    /// `TagVisibility` is `'scoped'`, but no `Goto Tag Visibility` block sits at
    /// or above the `Goto` block.
    ScopedMissing(&'a str),
    /// Visible to every `From` block in the model.
    Global,
}

impl<'a> GotoScope<'a> {
    fn contains(self, parent: &str) -> bool {
        match self {
            GotoScope::Local(own) => parent == own,
            GotoScope::Scoped(vis) => within(vis, parent),
            GotoScope::ScopedMissing(_) => false,
            GotoScope::Global => true,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (GotoScope::Global, _) | (_, GotoScope::Global) => true,
            (GotoScope::Local(a), GotoScope::Local(b)) => a == b,
            (GotoScope::Local(l), GotoScope::Scoped(s))
            | (GotoScope::Scoped(s), GotoScope::Local(l)) => within(s, l),
            (GotoScope::Scoped(a), GotoScope::Scoped(b)) => within(a, b) || within(b, a),
            (GotoScope::ScopedMissing(a), GotoScope::ScopedMissing(b)) => a == b,
            (GotoScope::ScopedMissing(m), GotoScope::Local(l))
            | (GotoScope::Local(l), GotoScope::ScopedMissing(m)) => m == l,
            (GotoScope::ScopedMissing(m), GotoScope::Scoped(s))
            | (GotoScope::Scoped(s), GotoScope::ScopedMissing(m)) => within(s, m),
        }
    }
}

fn goto_scope(d: &Diagram, goto: usize) -> GotoScope<'_> {
    let t = d.blocks[goto].param("GotoTag").unwrap_or("").trim();
    let vis = d.blocks[goto]
        .param("TagVisibility")
        .unwrap_or("local")
        .trim()
        .to_ascii_lowercase();
    let own = d.blocks[goto].parent.as_str();
    match vis.as_str() {
        "global" => GotoScope::Global,
        "scoped" => {
            // Nearest enclosing Goto Tag Visibility block at or above `goto`.
            let found = d
                .blocks
                .iter()
                .filter(|b| {
                    b.block_type == "GotoTagVisibility"
                        && b.param("GotoTag").unwrap_or("").trim() == t
                        && within(&b.parent, own)
                })
                .max_by_key(|b| b.parent.len());
            match found {
                Some(v) => GotoScope::Scoped(v.parent.as_str()),
                None => GotoScope::ScopedMissing(own),
            }
        }
        _ => GotoScope::Local(own),
    }
}

/// Goto / From rewiring for [`super::super::compile::flatten`]: `None` when
/// the model has no From block. Errors: a From without a Goto of its tag,
/// two Goto blocks with overlapping visibility scopes for one tag, a scoped
/// Goto without a Goto Tag Visibility block at or above it covering the From,
/// and a loop of Goto / From pairs. Visibility (Goto / Goto Tag Visibility
/// pages): a 'local' tag reaches the From blocks of the Goto's own subsystem,
/// a 'scoped' one those at or below a Goto Tag Visibility block of its tag
/// that is at or above the Goto, a 'global' one every From.
pub fn resolve_tags(d: &Diagram) -> R<Option<Diagram>> {
    if !d
        .blocks
        .iter()
        .any(|b| b.block_type == "From" || b.block_type == "Goto")
    {
        return Ok(None);
    }
    let tag = |i: usize| d.blocks[i].param("GotoTag").unwrap_or("").trim();
    let froms: Vec<usize> = (0..d.blocks.len())
        .filter(|i| d.blocks[*i].block_type == "From")
        .collect();
    let mut gotos_by_tag: BTreeMap<&str, Vec<(usize, GotoScope<'_>)>> = BTreeMap::new();
    for i in (0..d.blocks.len()).filter(|i| d.blocks[*i].block_type == "Goto") {
        let t = tag(i);
        let scope = goto_scope(d, i);
        let list = gotos_by_tag.entry(t).or_default();
        if let Some(&(first, _)) = list.iter().find(|&&(_, s)| s.overlaps(scope)) {
            return Err(format!(
                "Goto blocks '{}' and '{}' both use tag '{}'; a tag needs exactly one Goto block.",
                d.block_path(first),
                d.block_path(i),
                t
            ));
        }
        list.push((i, scope));
    }
    if froms.is_empty() {
        return Ok(None);
    }
    // The port that feeds each Goto (None: unconnected, the From reads 0).
    let feed = |goto: usize| -> Option<PortRef> {
        d.lines
            .iter()
            .find(|l| l.dsts.iter().any(|p| p.block == goto && p.port == 1))
            .map(|l| l.src)
    };
    let mut source: BTreeMap<usize, Option<PortRef>> = BTreeMap::new();
    for &f in &froms {
        let t = tag(f);
        let from_parent = d.blocks[f].parent.as_str();
        let Some(candidates) = gotos_by_tag.get(t) else {
            return Err(format!(
                "From block '{}' has no matching Goto block for tag '{}'.",
                d.block_path(f),
                t
            ));
        };
        let mut matched = candidates
            .iter()
            .filter(|&&(_, s)| s.contains(from_parent))
            .map(|&(g, _)| g);
        if let Some(goto) = matched.next() {
            source.insert(f, feed(goto));
            continue;
        }
        // No visible Goto for this From: report the specific scope reason.
        if let Some(&(goto, _)) = candidates
            .iter()
            .find(|&&(_, s)| matches!(s, GotoScope::Scoped(_) | GotoScope::ScopedMissing(_)))
        {
            return Err(format!(
                "Goto block '{}' has scoped tag '{}' but no Goto Tag Visibility block makes it visible to From block '{}'.",
                d.block_path(goto),
                t,
                d.block_path(f)
            ));
        }
        let goto = candidates[0].0;
        return Err(format!(
            "From block '{}' has no matching Goto block for tag '{}': Goto block '{}' has a local tag, visible only in its own subsystem (use TagVisibility 'scoped' or 'global').",
            d.block_path(f),
            t,
            d.block_path(goto)
        ));
    }
    let mut out = d.clone();
    for line in &mut out.lines {
        let mut src = line.src;
        let mut hops = 0;
        while let Some(next) = source.get(&src.block) {
            let Some(next) = next else {
                break;
            };
            hops += 1;
            if hops > froms.len() {
                return Err(format!(
                    "The Goto / From blocks of '{}' form a loop through '{}'; a Goto must be fed by a block that computes a value.",
                    d.name,
                    d.block_path(src.block)
                ));
            }
            src = *next;
        }
        line.src = src;
    }
    Ok(Some(out))
}

/// The port whose signal From block `from` outputs: the source feeding the
/// visible Goto of its tag, through chains of Goto / From pairs; None when
/// the Goto is unconnected (the From reads 0) or the tags do not resolve.
pub fn from_source(d: &Diagram, from: usize) -> Option<PortRef> {
    let tag = |i: usize| d.blocks[i].param("GotoTag").unwrap_or("").trim();
    let mut b = from;
    for _ in 0..d.blocks.len() {
        let t = tag(b);
        let parent = d.blocks[b].parent.as_str();
        let goto = (0..d.blocks.len()).find(|&i| {
            d.blocks[i].block_type == "Goto" && tag(i) == t && goto_scope(d, i).contains(parent)
        })?;
        let src = d
            .lines
            .iter()
            .find(|l| l.dsts.iter().any(|p| p.block == goto && p.port == 1))?
            .src;
        if d.blocks[src.block].block_type != "From" {
            return Some(src);
        }
        b = src.block;
    }
    None
}

/// Goto: a sink whose input the matching From blocks output.
pub struct Goto;

impl Goto {
    pub fn new(p: &mut Params) -> R<Self> {
        tag_of(p)?;
        p.choice("TagVisibility", &["local", "scoped", "global"])?;
        Ok(Self)
    }
}

impl SimBlock for Goto {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 0)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(Vec::new())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
}

/// From after [`resolve_tags`]: its lines read the Goto's source, so the
/// block itself only outputs 0 (a Goto with an unconnected input).
pub struct From;

impl From {
    pub fn new(p: &mut Params) -> R<Self> {
        tag_of(p)?;
        Ok(Self)
    }
}

impl SimBlock for From {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Constant
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        c.y(0).fill(0.);
        Ok(())
    }
}

/// A block without ports and without behaviour at run time (Goto Tag
/// Visibility, Data Store Memory: they only declare something compile uses).
pub struct Declaration;

impl Declaration {
    pub fn tag_visibility(p: &mut Params) -> R<Self> {
        tag_of(p)?;
        Ok(Self)
    }
}

impl SimBlock for Declaration {
    fn ports(&self) -> Ports {
        Ports::new(&[], 0)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Constant
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(Vec::new())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
}

/// One data store: its value, column-major, of fixed dimensions.
struct Store {
    dims: Dims,
    value: Vec<f64>,
}

/// (input rate, own rate) after compile resolves the sample times.
type Rates = Rc<Cell<Option<(SampleTime, SampleTime)>>>;

/// The blocks built with model-wide knowledge: data stores shared by name
/// within each model instance scope and the blocks that check the resolved rate
/// of their input.
#[derive(Default)]
pub struct Links {
    stores: BTreeMap<(String, String), Rc<RefCell<Store>>>,
    rates: Vec<(usize, Rates)>,
}

impl Links {
    /// Reads every Data Store Memory of `d`; a name used twice within the same
    /// model instance scope is an error.
    pub fn new(d: &Diagram, eval: &mut super::Eval) -> R<Self> {
        Self::new_scoped(d, &mut |_scope, text| eval(text))
    }

    /// Reads every Data Store Memory of `d`, scoping each store to its
    /// declaring model instance (`d.workspace_scope_for(&rec.parent)`) and
    /// evaluating its `InitialValue` in that workspace.
    pub fn new_scoped(d: &Diagram, eval: &mut super::ScopedEval) -> R<Self> {
        let mut links = Self::default();
        for (i, rec) in d.blocks.iter().enumerate() {
            if rec.block_type != "DataStoreMemory" {
                continue;
            }
            let in_block = |e: String| format!("Error in '{}': {e}", d.block_path(i));
            let scope = d.workspace_scope_for(&rec.parent).to_string();
            let mut scope_eval = |text: &str| eval(&scope, text);
            let mut p = Params::new(rec, &mut scope_eval);
            let name = p
                .text("DataStoreName")
                .map_err(in_block)?
                .trim()
                .to_string();
            identifier(&name, "DataStoreName").map_err(in_block)?;
            p.default_only("SignalType").map_err(in_block)?;
            let value = p.finite("InitialValue").map_err(in_block)?;
            let store = Store {
                dims: Dims::of_param(value.rows, value.cols, true),
                value: value.data,
            };
            if links
                .stores
                .insert((scope, name.clone()), Rc::new(RefCell::new(store)))
                .is_some()
            {
                return Err(in_block(format!(
                    "data store '{name}' is already defined by another Data Store Memory block"
                )));
            }
        }
        Ok(links)
    }

    /// The runtime block of block `index` when it is one of the linked
    /// kinds; None for every other block.
    pub fn build(
        &mut self,
        index: usize,
        scope: &str,
        p: &mut Params,
    ) -> R<Option<Box<dyn SimBlock>>> {
        let rates: Rates = Rc::new(Cell::new(None));
        let block: Box<dyn SimBlock> = match p.rec.block_type.as_str() {
            "DataStoreMemory" => Box::new(Declaration),
            "DataStoreRead" => Box::new(DataStoreRead {
                store: self.store(scope, p)?,
                rate: p.sample_time("SampleTime")?,
            }),
            "DataStoreWrite" => Box::new(DataStoreWrite {
                store: self.store(scope, p)?,
                rate: p.sample_time("SampleTime")?,
            }),
            "SignalSpecification" => Box::new(SignalSpecification::new(p, rates.clone())?),
            "Probe" => Box::new(Probe::new(p, rates.clone())?),
            "RateTransition" => Box::new(RateTransition::new(p, rates.clone())?),
            _ => return Ok(None),
        };
        self.rates.push((index, rates));
        Ok(Some(block))
    }

    fn store(&self, scope: &str, p: &mut Params) -> R<Rc<RefCell<Store>>> {
        let name = p.text("DataStoreName")?.trim();
        self.stores
            .get(&(scope.to_string(), name.to_string()))
            .cloned()
            .ok_or_else(|| {
                format!("no Data Store Memory block defines data store '{name}' in this model")
            })
    }

    /// Hands each linked block the resolved rate of its first input (the
    /// rate of `inputs(b)`'s source block; Constant when unconnected) and
    /// its own rate.
    pub fn set_rates(
        &self,
        rate: &dyn Fn(usize) -> SampleTime,
        source: &dyn Fn(usize) -> Option<usize>,
    ) {
        for (b, cell) in &self.rates {
            let input = source(*b).map_or(SampleTime::Constant, rate);
            cell.set(Some((input, rate(*b))));
        }
    }
}

/// Data Store Read: outputs the store as the Writes that ran before it in
/// the execution order left it (a Write sorted later lands for the next
/// step; Data Store Write page).
pub struct DataStoreRead {
    store: Rc<RefCell<Store>>,
    rate: SampleTime,
}

impl SimBlock for DataStoreRead {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.store.borrow().dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let store = self.store.borrow();
        c.y(0).copy_from_slice(&store.value);
        Ok(())
    }
}

/// Data Store Write: at each sample hit stores its input (a scalar fills
/// the store) when it runs in the execution order, so a Read after it in
/// the same step reads the new value (Data Store Write page).
pub struct DataStoreWrite {
    store: Rc<RefCell<Store>>,
    rate: SampleTime,
}

impl SimBlock for DataStoreWrite {
    fn ports(&self) -> Ports {
        Ports::new(&[true], 0)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let want = self.store.borrow().dims.len();
        let got = inputs.first().map_or(1, |d| d.len());
        if got != want && got != 1 {
            return Err(format!(
                "the input has {got} elements but the data store holds {want}"
            ));
        }
        Ok(Vec::new())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // Minor steps of a continuous-rate Write leave the store alone.
        if !c.major {
            return Ok(());
        }
        let u = c.u(0);
        let mut store = self.store.borrow_mut();
        for (i, v) in store.value.iter_mut().enumerate() {
            *v = at(u, i);
        }
        Ok(())
    }
}

/// IC: outputs `Value` at its first execution (the start time, or its
/// first hit n*period + offset >= start with an offset), then its input.
pub struct InitialCondition {
    value: Signal,
    /// The first major step has run (set by `update`).
    ran: bool,
}

impl InitialCondition {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            value: p.finite("Value")?,
            ran: false,
        })
    }
}

impl SimBlock for InitialCondition {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[&self.value], true, inputs)?])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        self.ran = false;
        Ok(())
    }
    fn update(&mut self, _c: &mut Ctx) -> R<()> {
        self.ran = true;
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let first = !self.ran;
        let u = c.u(0);
        let y = c.y(0);
        for (i, v) in y.iter_mut().enumerate() {
            *v = if first {
                at(&self.value.data, i)
            } else {
                at(u, i)
            };
        }
        Ok(())
    }
}

/// Signal Specification: passes its input through and checks it against
/// the dimensions and the sample time it specifies (-1: any), the data type
/// 'OutDataTypeStr' names ('Inherit: auto': any). [OutMin, OutMax] is
/// validated but not checked per step: the reference's simulation range
/// checking defaults to 'none'.
pub struct SignalSpecification {
    dims: Option<Vec<usize>>,
    dtype: Option<DType>,
    rate: SampleTime,
    rates: Rates,
}

/// An optional scalar bound of Signal Specification ('[]': none).
fn spec_bound(p: &mut Params, name: &str) -> R<Option<f64>> {
    let v = p.value(name)?;
    match v.data.as_slice() {
        [] => Ok(None),
        [x] if !x.is_nan() => Ok(Some(*x)),
        _ => Err(format!(
            "parameter '{name}' must be [] or a real scalar, not {:?}",
            v.data
        )),
    }
}

impl SignalSpecification {
    fn new(p: &mut Params, rates: Rates) -> R<Self> {
        let d = p.nonempty("Dimensions")?;
        let dims = match d.data.as_slice() {
            [x] if *x == -1. => None,
            v if v.len() <= 2 && v.iter().all(|x| *x >= 1. && x.fract() == 0. && *x <= 1e9) => {
                Some(v.iter().map(|x| *x as usize).collect())
            }
            _ => {
                return Err(
                    "parameter 'Dimensions' must be -1 (inherited), n or [rows cols] with positive whole numbers".into(),
                );
            }
        };
        if p.choice("SignalType", &["auto", "real", "complex"])? == 2 {
            return Err(
                "SignalType 'complex' is not supported yet: complex signals are missing (use 'auto' or 'real')"
                    .into(),
            );
        }
        p.default_only("VarSizeSig")?;
        let text = p.text("OutDataTypeStr")?.trim();
        let dtype = match DType::parse(text) {
            Some(d) => Some(d),
            None if text == "Inherit: auto" => None,
            None => {
                return Err(format!(
                    "parameter 'OutDataTypeStr' = '{text}' is not supported: use 'Inherit: auto', 'double', 'single', 'boolean' or 'int8' .. 'uint64'"
                ));
            }
        };
        let (min, max) = (spec_bound(p, "OutMin")?, spec_bound(p, "OutMax")?);
        if let (Some(lo), Some(hi)) = (min, max)
            && lo > hi
        {
            return Err(format!(
                "parameter 'OutMin' ({lo}) must not be greater than 'OutMax' ({hi})"
            ));
        }
        Ok(Self {
            dims,
            dtype,
            rate: p.sample_time("SampleTime")?,
            rates,
        })
    }
}

impl SimBlock for SignalSpecification {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let input = inputs.first().copied().unwrap_or(Dims::SCALAR);
        let ok = match self.dims.as_deref() {
            None => true,
            Some([n]) => input.len() == *n && (input.rows() == 1 || input.cols() == 1),
            Some([r, c]) => input.rows() == *r && input.cols() == *c,
            Some(_) => false,
        };
        if !ok {
            return Err(format!(
                "the input is {}x{} but 'Dimensions' specifies {:?}",
                input.rows(),
                input.cols(),
                self.dims.as_deref().unwrap_or(&[])
            ));
        }
        Ok(vec![input])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        if self.rate == SampleTime::Inherited {
            return Ok(());
        }
        if let Some((input, _)) = self.rates.get()
            && input != self.rate
            && input != SampleTime::Constant
        {
            return Err(format!(
                "the input sample time {} does not match the specified sample time {}",
                rate_text(input),
                rate_text(self.rate)
            ));
        }
        Ok(())
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        let input = inputs.first().copied().unwrap_or_default();
        Some(match self.dtype {
            Some(d) if d != input => Err(format!(
                "the input data type '{}' does not match the specified data type '{}'",
                input.name(),
                d.name()
            )),
            _ => Ok(vec![input]),
        })
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let y = c.y(0);
        for (i, v) in y.iter_mut().enumerate() {
            *v = at(u, i);
        }
        Ok(())
    }
}

/// [period offset] of a sample time as the Probe outputs it.
fn rate_pair(r: SampleTime) -> [f64; 2] {
    match r {
        SampleTime::Discrete { period, offset } => [period, offset],
        SampleTime::Continuous | SampleTime::Inherited => [0., 0.],
        SampleTime::FixedInMinorStep => [0., 1.],
        SampleTime::Constant => [f64::INFINITY, 0.],
    }
}

fn rate_text(r: SampleTime) -> String {
    let [p, o] = rate_pair(r);
    format!("[{p} {o}]")
}

/// Width: the number of elements of its input, a constant.
pub struct Width {
    width: usize,
}

impl Width {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("OutputDataTypeScalingMode")?;
        Ok(Self { width: 0 })
    }
}

impl SimBlock for Width {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Constant
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.width = inputs.first().map_or(1, |d| d.len());
        Ok(vec![Dims::SCALAR])
    }
    /// Its own type, not the input's: a uint8 input of 300 elements has
    /// width 300 (step-end review).
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![DType::Double]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        c.y(0)[0] = self.width as f64;
        Ok(())
    }
}

/// Probe with the default outputs: width, sample time [period offset] of the
/// input, and 0 for a real signal (every signal is real here).
pub struct Probe {
    width: usize,
    rates: Rates,
}

impl Probe {
    fn new(p: &mut Params, rates: Rates) -> R<Self> {
        for name in [
            "ProbeWidth",
            "ProbeSampleTime",
            "ProbeComplexSignal",
            "ProbeSignalDimensions",
            "ProbeFramedSignal",
        ] {
            p.flag(name)?;
            p.default_only(name)?;
        }
        Ok(Self { width: 0, rates })
    }
}

impl SimBlock for Probe {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 3)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Constant
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.width = inputs.first().map_or(1, |d| d.len());
        Ok(vec![Dims::SCALAR, Dims::Vector(2), Dims::SCALAR])
    }
    /// The page's output data types default to double whatever the input.
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![DType::Double; 3]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let input = self.rates.get().map_or(SampleTime::Constant, |r| r.0);
        c.y(0)[0] = self.width as f64;
        c.y(1).copy_from_slice(&rate_pair(input));
        c.y(2)[0] = 0.;
        Ok(())
    }
}

/// How a Rate Transition moves data, from its input and output rates.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Transfer {
    /// Same rate (or a constant input): the output is the input.
    Copy,
    /// Fast to slow: the output samples the input at its own hits (Zero-Order
    /// Hold behaviour).
    Hold,
    /// Slow to fast: the output is the input of the previous slow hit, `X0`
    /// first (Unit Delay behaviour at the slow rate).
    Delay { period: f64, offset: f64 },
}

/// Rate Transition: see [`Transfer`]. Deterministic transfer (Integrity and
/// Deterministic 'on', the defaults): fast to slow ZOH, slow to fast 1/z.
/// Non-deterministic transfer (Deterministic 'off': 'Buf' / 'Db_buf';
/// Integrity 'off': 'Copy', page table) has no delay in a single-tasking
/// simulation: the output is the latest input (fast to slow sampled at the
/// output hits), X0 unused, and the rates need not be multiples (stage 2 q2).
pub struct RateTransition {
    x0: Signal,
    deterministic: bool,
    rate: SampleTime,
    rates: Rates,
    transfer: Transfer,
    held: Vec<f64>,
    pending: Vec<f64>,
}

impl RateTransition {
    fn new(p: &mut Params, rates: Rates) -> R<Self> {
        // Integrity 'off' is the page's 'Copy' whatever Deterministic says.
        let integrity = p.flag("Integrity")?;
        let deterministic = p.flag("Deterministic")? && integrity;
        let x0 = p.finite("X0")?;
        let opt = p.choice(
            "OutPortSampleTimeOpt",
            &["Specify", "Inherit", "Multiple of input port sample time"],
        )?;
        let rate = match opt {
            0 => p.sample_time("OutPortSampleTime")?,
            1 => SampleTime::Inherited,
            _ => return Err("'OutPortSampleTimeOpt' = 'Multiple of input port sample time' is not supported yet (only 'Specify' or 'Inherit')".into()),
        };
        if matches!(rate, SampleTime::Continuous | SampleTime::FixedInMinorStep) {
            return Err(
                "parameter 'OutPortSampleTime' must be a discrete sample time or -1 (inherited)"
                    .into(),
            );
        }
        Ok(Self {
            x0,
            deterministic,
            rate,
            rates,
            transfer: Transfer::Copy,
            held: Vec::new(),
            pending: Vec::new(),
        })
    }
}

impl SimBlock for RateTransition {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.x0], true, inputs)?;
        let n = dims.len();
        self.held = (0..n).map(|i| at(&self.x0.data, i)).collect();
        self.pending = self.held.clone();
        Ok(vec![dims])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        let Some((input, own)) = self.rates.get() else {
            return Ok(());
        };
        self.transfer = match (input, own) {
            (a, b) if a == b => Transfer::Copy,
            (SampleTime::Constant, _) | (_, SampleTime::Constant) => Transfer::Copy,
            // Equal periods (page table): input offset before the output
            // offset is 'Buf' / 'Copy' (the latest input, no delay), after
            // it 'None (error)'.
            (
                SampleTime::Discrete {
                    period: pi,
                    offset: oi,
                },
                SampleTime::Discrete {
                    period: po,
                    offset: oo,
                },
            ) if pi == po => {
                if oi > oo {
                    return Err(format!(
                        "input sample time {} and output sample time {} have equal periods and the input offset is after the output offset; no rate transition is possible (use an output offset >= {oi})",
                        rate_text(input),
                        rate_text(own)
                    ));
                }
                Transfer::Copy
            }
            (SampleTime::Discrete { period: pi, .. }, SampleTime::Discrete { period: po, .. })
                if !self.deterministic =>
            {
                if pi < po {
                    Transfer::Hold
                } else {
                    Transfer::Copy
                }
            }
            (
                SampleTime::Discrete {
                    period: pi,
                    offset: oi,
                },
                SampleTime::Discrete {
                    period: po,
                    offset: oo,
                },
            ) => {
                let (fast, slow) = if pi < po { (pi, po) } else { (po, pi) };
                if whole_steps(slow, fast).is_none() {
                    return Err(format!(
                        "deterministic data transfer needs one sample time to be a whole multiple of the other; input {} and output {} are not",
                        rate_text(input),
                        rate_text(own)
                    ));
                }
                if pi < po {
                    if whole_steps(oo - oi, pi).is_none() {
                        return Err(format!(
                            "the output offset {oo} is not on a hit of the input rate {}",
                            rate_text(input)
                        ));
                    }
                    Transfer::Hold
                } else {
                    Transfer::Delay {
                        period: pi,
                        offset: oi,
                    }
                }
            }
            (
                SampleTime::Continuous | SampleTime::FixedInMinorStep,
                SampleTime::Discrete { .. },
            ) => Transfer::Hold,
            _ => {
                return Err(format!(
                    "a transition from input sample time {} to output sample time {} is not supported",
                    rate_text(input),
                    rate_text(own)
                ));
            }
        };
        let n = self.held.len();
        self.held = (0..n).map(|i| at(&self.x0.data, i)).collect();
        self.pending = self.held.clone();
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        match self.transfer {
            Transfer::Copy | Transfer::Hold => {
                let u = c.u(0);
                let y = c.y(0);
                for (i, v) in y.iter_mut().enumerate() {
                    *v = at(u, i);
                }
            }
            Transfer::Delay { period, offset } => {
                let slow_hit = whole_steps(c.t - offset, period).is_some();
                let src = if slow_hit { &self.pending } else { &self.held };
                c.y(0).copy_from_slice(src);
            }
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if let Transfer::Delay { period, offset } = self.transfer
            && whole_steps(c.t - offset, period).is_some()
        {
            let u = c.u(0);
            self.held.clone_from(&self.pending);
            for (i, v) in self.pending.iter_mut().enumerate() {
                *v = at(u, i);
            }
        }
        Ok(())
    }
}
