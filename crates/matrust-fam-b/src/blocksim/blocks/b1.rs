//! Stage 2 piece b1: virtual bus signals, Bus Creator and Bus Selector
//! (https://www.mathworks.com/help/simulink/slref/buscreator.html,
//! https://www.mathworks.com/help/simulink/slref/busselector.html).
//!
//! Virtual buses only. A virtual bus is a bundle of lines, so
//! [`resolve_buses`] works on the flattened one-level diagram, like the
//! Goto / From rewiring: it builds the element tree of every bus (names from
//! the input signal names, `signal<k>` for an unnamed input k, a bus input
//! nests) and wires each Bus Selector straight to the ports of the elements
//! it selects. At run time a Bus Selector copies its inputs to its outputs
//! and a Bus Creator outputs its elements one after the other, so a bus that
//! reaches a non-bus block (an Outport, a To Workspace) reads as that 1-D
//! vector. Nonvirtual buses and bus objects are refused.
use super::super::block::{Ctx, Ports, R, SampleTime, SimBlock};
use super::super::diagram::{Diagram, Line, PortKind, PortRef};
use super::super::library::bus_selection;
use super::super::signal::{DType, Dims};
use super::Params;
use std::collections::BTreeMap;
use std::rc::Rc;

const CREATOR: &str = "BusCreator";
const SELECTOR: &str = "BusSelector";

/// One element of a virtual bus.
#[derive(Clone, Debug)]
struct Element {
    name: String,
    /// The port whose value is the element (all its leaves, concatenated,
    /// when the element is itself a bus).
    src: PortRef,
    /// The elements of a nested bus.
    sub: Option<Bus>,
}

type Bus = Rc<Vec<Element>>;

fn names(bus: &[Element]) -> String {
    bus.iter()
        .map(|e| e.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_identifier(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic())
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 63
}

/// The bus element trees of one diagram, built on demand.
struct Resolver<'d> {
    d: &'d Diagram,
    /// Bus at each output port (block, port) already resolved.
    buses: BTreeMap<(usize, usize), Option<Bus>>,
    /// Selections of the Bus Selectors already resolved.
    selections: BTreeMap<usize, Vec<Element>>,
    /// Ports being resolved (a bus that feeds itself).
    busy: Vec<(usize, usize)>,
}

impl<'d> Resolver<'d> {
    fn new(d: &'d Diagram) -> Self {
        Self {
            d,
            buses: BTreeMap::new(),
            selections: BTreeMap::new(),
            busy: Vec::new(),
        }
    }

    fn kind(&self, b: usize) -> &str {
        self.d.blocks[b].block_type.as_str()
    }

    fn output_as_bus(&self, b: usize) -> bool {
        self.d.blocks[b]
            .param("OutputAsBus")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"))
    }

    /// The port that drives input `port` of block `b`.
    fn driver(&self, b: usize, port: usize) -> Option<PortRef> {
        self.d
            .lines
            .iter()
            .find(|l| {
                l.dsts
                    .iter()
                    .any(|p| p.block == b && p.port == port && p.kind == PortKind::Inport)
            })
            .map(|l| l.src)
    }

    /// The bus output port `p` carries; None for a non-bus signal.
    fn bus(&mut self, p: PortRef) -> R<Option<Bus>> {
        if p.kind != PortKind::Outport {
            return Ok(None);
        }
        let key = (p.block, p.port);
        if let Some(bus) = self.buses.get(&key) {
            return Ok(bus.clone());
        }
        let b = p.block;
        let path = || self.d.block_path(b);
        if self.busy.contains(&key) {
            return Err(format!(
                "The bus at '{}' contains itself: a Bus Creator / Bus Selector loop has no element to start from.",
                path()
            ));
        }
        self.busy.push(key);
        let bus = match self.kind(b) {
            CREATOR => Some(self.creator(b)?),
            SELECTOR if self.output_as_bus(b) => {
                let picked = self.selection(b)?;
                Some(Rc::new(
                    picked
                        .into_iter()
                        .map(|mut e| {
                            // The output bus names each element after the
                            // last part of its selected path.
                            e.name = e.name.rsplit('.').next().unwrap_or("").to_string();
                            e
                        })
                        .collect(),
                ))
            }
            SELECTOR => self
                .selection(b)?
                .get(p.port - 1)
                .and_then(|e| e.sub.clone()),
            _ => None,
        };
        self.busy.pop();
        self.buses.insert(key, bus.clone());
        Ok(bus)
    }

    /// The elements of a Bus Creator: one per input.
    fn creator(&mut self, b: usize) -> R<Bus> {
        let path = self.d.block_path(b);
        let n = self.d.blocks[b].ports.inport.len();
        let mut bus: Vec<Element> = Vec::with_capacity(n);
        for k in 1..=n {
            let src = self.driver(b, k).ok_or_else(|| {
                format!(
                    "Input {k} of Bus Creator '{path}' is not connected; every bus element needs a signal."
                )
            })?;
            let mut name = self.d.signal(src).name;
            if name.is_empty() {
                name = format!("signal{k}");
            }
            if !is_identifier(&name) {
                return Err(format!(
                    "The signal '{name}' at input {k} of Bus Creator '{path}' cannot be a bus element: a bus signal name must be a valid identifier."
                ));
            }
            if bus.iter().any(|e| e.name == name) {
                return Err(format!(
                    "Bus Creator '{path}' has two inputs named '{name}'; the signal names in a bus must be unique."
                ));
            }
            let sub = self.bus(src)?;
            bus.push(Element { name, src, sub });
        }
        Ok(Rc::new(bus))
    }

    /// The elements a Bus Selector selects, in OutputSignals order (named by
    /// their full selected path).
    fn selection(&mut self, b: usize) -> R<Vec<Element>> {
        if let Some(picked) = self.selections.get(&b) {
            return Ok(picked.clone());
        }
        let path = self.d.block_path(b);
        let text = self.d.blocks[b].param("OutputSignals").unwrap_or("");
        let wanted = bus_selection(text)?;
        let src = self
            .driver(b, 1)
            .ok_or_else(|| format!("The input of Bus Selector '{path}' is not connected."))?;
        let Some(input) = self.bus(src)? else {
            return Err(format!(
                "The input of Bus Selector '{path}' is not a bus signal: drive it from a Bus Creator (virtual buses only)."
            ));
        };
        let mut picked = Vec::with_capacity(wanted.len());
        for name in wanted {
            let mut level = input.clone();
            let mut found: Option<Element> = None;
            for part in name.split('.') {
                if let Some(e) = &found {
                    level = e.sub.clone().ok_or_else(|| {
                        format!(
                            "Bus Selector '{path}' selects '{name}', but '{}' is not a bus.",
                            e.name
                        )
                    })?;
                }
                let e = level.iter().find(|e| e.name == part).ok_or_else(|| {
                    format!(
                        "Bus Selector '{path}' selects '{name}', but the bus has no signal '{part}' (it has {}).",
                        names(&level)
                    )
                })?;
                found = Some(e.clone());
            }
            let mut e = found.expect("a selected name has at least one part");
            e.name = name.to_string();
            picked.push(e);
        }
        if self.output_as_bus(b) {
            for (i, e) in picked.iter().enumerate() {
                let last = e.name.rsplit('.').next();
                if picked[..i]
                    .iter()
                    .any(|f| f.name.rsplit('.').next() == last)
                {
                    return Err(format!(
                        "Bus Selector '{path}' outputs a bus with two signals named '{}'; the signal names in a bus must be unique.",
                        last.unwrap_or("")
                    ));
                }
            }
        }
        self.selections.insert(b, picked.clone());
        Ok(picked)
    }
}

/// Virtual-bus wiring for [`super::super::compile::flatten`], after the
/// Goto / From rewiring: `None` when the model has no Bus Selector (every
/// Bus Creator is still checked). Each Bus Selector gets one input per
/// selected element, wired from the port of that element; with OutputAsBus
/// 'on' it becomes a Bus Creator of them. Block indices do not change.
pub fn resolve_buses(d: &Diagram) -> R<Option<Diagram>> {
    let mut r = Resolver::new(d);
    let mut selectors = Vec::new();
    for (b, rec) in d.blocks.iter().enumerate() {
        match rec.block_type.as_str() {
            CREATOR => {
                r.bus(PortRef {
                    block: b,
                    port: 1,
                    kind: PortKind::Outport,
                })?;
            }
            SELECTOR => selectors.push(b),
            _ => {}
        }
    }
    if selectors.is_empty() {
        return Ok(None);
    }
    let mut out = d.clone();
    for line in &mut out.lines {
        line.dsts.retain(|p| {
            !(selectors.contains(&p.block) && p.kind == PortKind::Inport && p.port == 1)
        });
    }
    // Handles of the made-up ports and lines: negative, never a real handle.
    let mut handle = -1.;
    for &b in &selectors {
        let picked = r.selection(b)?;
        let rec = &mut out.blocks[b];
        rec.ports.inport = (0..picked.len())
            .map(|_| {
                handle -= 1.;
                handle
            })
            .collect();
        if r.output_as_bus(b) {
            rec.block_type = CREATOR.into();
            rec.params = vec![
                ("Inputs".into(), picked.len().to_string()),
                ("OutDataTypeStr".into(), "Inherit: auto".into()),
                ("NonVirtualBus".into(), "off".into()),
            ];
        }
        for (j, e) in picked.iter().enumerate() {
            handle -= 1.;
            out.lines.push(Line {
                src: e.src,
                dsts: vec![PortRef {
                    block: b,
                    port: j + 1,
                    kind: PortKind::Inport,
                }],
                handle,
            });
        }
    }
    out.lines.retain(|l| !l.dsts.is_empty());
    Ok(Some(out))
}

/// The data type of a bus read as one vector: the elements' common type, or
/// double when they differ.
fn common_type(inputs: &[DType]) -> DType {
    match inputs.split_first() {
        Some((first, rest)) if rest.iter().all(|t| t == first) => *first,
        _ => DType::Double,
    }
}

/// Bus Creator (virtual): its output is the bus of its inputs; read as a
/// signal, the inputs one after the other (column-major each).
pub struct BusCreator {
    inputs: usize,
}

impl BusCreator {
    pub fn new(p: &mut Params) -> R<Self> {
        if p.flag("NonVirtualBus")? {
            return Err(
                "'NonVirtualBus' = 'on' (a nonvirtual bus) is not supported yet: only virtual buses"
                    .into(),
            );
        }
        let ty = p.text("OutDataTypeStr")?.trim();
        if !ty.eq_ignore_ascii_case("Inherit: auto") {
            return Err(format!(
                "'OutDataTypeStr' = '{ty}' is not supported yet: bus objects need nonvirtual buses; use 'Inherit: auto'"
            ));
        }
        Ok(Self {
            inputs: p.rec.ports.inport.len(),
        })
    }
}

impl SimBlock for BusCreator {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.inputs], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::Vector(inputs.iter().map(|d| d.len()).sum())])
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![common_type(inputs)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut k = 0;
        for i in 0..self.inputs {
            let u = c.u(i);
            let y = c.y(0);
            let n = u.len().min(y.len().saturating_sub(k));
            y[k..k + n].copy_from_slice(&u[..n]);
            k += n;
        }
        Ok(())
    }
}

/// Bus Selector after [`resolve_buses`]: input i is the i-th selected
/// element, and output i copies it.
pub struct BusSelector {
    outputs: usize,
}

impl BusSelector {
    pub fn new(p: &mut Params) -> R<Self> {
        p.flag("OutputAsBus")?;
        let selected = bus_selection(p.text("OutputSignals")?)?.len();
        let (inputs, outputs) = (p.rec.ports.inport.len(), p.rec.ports.outport.len());
        if inputs != selected || outputs != selected {
            return Err(
                "the Bus Selector was not wired to its bus elements (a bus that crosses a subsystem boundary of an unsupported kind?)"
                    .into(),
            );
        }
        Ok(Self { outputs })
    }
}

impl SimBlock for BusSelector {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.outputs], self.outputs)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(inputs.to_vec())
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(inputs.to_vec()))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..self.outputs {
            let u = c.u(i);
            let y = c.y(i);
            let n = u.len().min(y.len());
            y[..n].copy_from_slice(&u[..n]);
        }
        Ok(())
    }
}
