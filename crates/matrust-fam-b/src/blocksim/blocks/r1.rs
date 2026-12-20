//! Signal Routing blocks of stage 2 piece r1: Multiport Switch (and Index
//! Vector, the same block with one data port), Mux, Demux, Selector,
//! Assignment and Merge. Behaviour follows the public reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html). None has
//! states; all pass their inputs straight through (direct feedthrough).
use super::Params;
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::library::MAX_PORTS;
use crate::blocksim::signal::{Dims, Signal, at, expand_all};

/// Evaluates `text` (a piece of parameter `name`) in the base workspace.
fn eval_text(p: &mut Params, name: &str, text: &str) -> R<Signal> {
    let m = (p.eval)(text)
        .map_err(|e| format!("parameter '{name}' ('{text}') cannot be evaluated: {e}"))?;
    if m.is_nd() {
        return Err(format!(
            "parameter '{name}' ('{text}') must have at most two dimensions"
        ));
    }
    Ok(Signal {
        rows: m.rows(),
        cols: m.cols(),
        data: m.data().to_vec(),
        im: Vec::new(),
    })
}

/// A whole number in `lo..=hi`, or an error naming the parameter.
fn whole(name: &str, x: f64, lo: f64, hi: f64) -> R<f64> {
    if x.fract() == 0. && x >= lo && x <= hi {
        Ok(x)
    } else {
        Err(format!(
            "parameter '{name}' must hold whole numbers from {lo} to {hi}, not {x}"
        ))
    }
}

/// A port-count parameter (Mux and Merge `Inputs`, Demux `Outputs`): a count
/// n, or a list of widths (-1: any width). Returns one width per port.
fn port_widths(p: &mut Params, name: &str) -> R<Vec<f64>> {
    let v = p.nonempty(name)?;
    if let [n] = v.data.as_slice() {
        let n = whole(name, *n, 1., MAX_PORTS as f64)?;
        return Ok(vec![-1.; n as usize]);
    }
    if v.len() > MAX_PORTS {
        return Err(format!(
            "parameter '{name}' lists more than {MAX_PORTS} ports"
        ));
    }
    v.data
        .iter()
        .map(|&w| {
            if w == -1. {
                Ok(w)
            } else {
                whole(name, w, 1., 1e9)
            }
        })
        .collect()
}

/// Splits dialog text at its top-level commas (one value per dimension),
/// dropping one pair of braces around the whole text.
fn split_top(text: &str) -> Vec<&str> {
    let t = text.trim();
    let t = t
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(t);
    let (mut depth, mut start, mut parts) = (0i32, 0, Vec::new());
    for (i, ch) in t.char_indices() {
        match ch {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(t[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(t[start..].trim());
    parts
}

/// The input width a vector-only port reads: a 1-D vector, or a matrix
/// with one row or one column.
fn vector_width(d: Dims, what: &str) -> R<usize> {
    match d {
        Dims::Vector(n) => Ok(n),
        Dims::Matrix(r, c) if r == 1 || c == 1 => Ok(r * c),
        _ => Err(format!("{what} must be a vector, not a {d} matrix")),
    }
}

// ---------------------------------------------------------------- Mux ----

/// Mux: concatenates its inputs (each read column-major) into one 1-D
/// vector. `Inputs` is the number of inputs or their widths (-1: any).
pub struct Mux {
    widths: Vec<f64>,
}

impl Mux {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            widths: port_widths(p, "Inputs")?,
        })
    }
}

impl SimBlock for Mux {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.widths.len()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let mut total = 0;
        for (i, (d, &w)) in inputs.iter().zip(&self.widths).enumerate() {
            if w >= 0. && d.len() as f64 != w {
                return Err(format!(
                    "input {} has width {}, but parameter 'Inputs' sets it to {w}",
                    i + 1,
                    d.len()
                ));
            }
            total += d.len();
        }
        Ok(vec![Dims::Vector(total)])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut k = 0;
        for i in 0..self.widths.len() {
            let u = c.u(i);
            c.y(0)[k..k + u.len()].copy_from_slice(u);
            k += u.len();
        }
        Ok(())
    }
}

// -------------------------------------------------------------- Demux ----

/// Demux: splits a vector input into `Outputs` parts. A count p splits n
/// elements into p outputs, the first mod(n, p) of them one element wider;
/// a width list fixes each width, -1 entries sharing what is left equally.
pub struct Demux {
    widths: Vec<f64>,
    split: Vec<usize>,
}

impl Demux {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("BusSelectionMode")?;
        Ok(Self {
            widths: port_widths(p, "Outputs")?,
            split: Vec::new(),
        })
    }
}

impl SimBlock for Demux {
    fn ports(&self) -> Ports {
        Ports::new(&[true], self.widths.len())
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let n = vector_width(inputs[0], "the Demux input")?;
        let p = self.widths.len();
        let fixed: f64 = self.widths.iter().filter(|w| **w >= 0.).sum();
        let free = self.widths.iter().filter(|w| **w < 0.).count();
        let rest = n as f64 - fixed;
        if free == 0 && rest != 0. || free > 0 && (rest < free as f64) {
            return Err(format!(
                "the input width {n} cannot be split into {p} outputs of widths {}",
                self.widths
                    .iter()
                    .map(|w| if *w < 0. { "-1".into() } else { w.to_string() })
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        let (rest, free) = (rest as usize, free.max(1));
        let (q, r) = (rest / free, rest % free);
        let mut k = 0;
        self.split = self
            .widths
            .iter()
            .map(|w| {
                if *w >= 0. {
                    *w as usize
                } else {
                    k += 1;
                    q + usize::from(k <= r)
                }
            })
            .collect();
        Ok(self.split.iter().map(|w| Dims::Vector(*w)).collect())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let mut k = 0;
        for (i, &w) in self.split.iter().enumerate() {
            c.y(i).copy_from_slice(&u[k..k + w]);
            k += w;
        }
        Ok(())
    }
}

// ---------------------------------------------- Multiport Switch ----

/// Multiport Switch: the first input (control) picks one data input. The
/// control is truncated toward zero and numbers the data ports from 0 or 1
/// (DataPortOrder). With one data port (the Index Vector block) the control
/// picks an element of that vector instead. A control outside the ports
/// takes the last data port, or the additional default port; with
/// DiagnosticForDefault 'Error' it stops the run.
pub struct MultiportSwitch {
    base: f64,
    /// Number of data ports, without the additional default port.
    data: usize,
    default_port: bool,
    error_default: bool,
    rate: SampleTime,
    /// One data port: the width of the vector the control indexes.
    width: usize,
}

impl MultiportSwitch {
    pub fn new(p: &mut Params) -> R<Self> {
        let order = p.choice(
            "DataPortOrder",
            &[
                "Zero-based contiguous",
                "One-based contiguous",
                "Specify indices",
            ],
        )?;
        if order == 2 {
            return Err("'DataPortOrder' = 'Specify indices' is not supported yet".into());
        }
        let data = whole("Inputs", p.scalar("Inputs")?, 1., MAX_PORTS as f64)? as usize;
        Ok(Self {
            base: order as f64,
            data,
            default_port: p.choice(
                "DataPortForDefault",
                &["Last data port", "Additional data port"],
            )? == 1,
            error_default: p.choice("DiagnosticForDefault", &["Error", "Warning", "None"])? == 0,
            rate: p.sample_time("SampleTime")?,
            width: 0,
        })
    }
}

impl SimBlock for MultiportSwitch {
    fn ports(&self) -> Ports {
        Ports::new(
            &vec![true; 1 + self.data + usize::from(self.default_port)],
            1,
        )
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if !inputs[0].is_scalar() {
            return Err(format!(
                "the control input must be a scalar, not {}",
                inputs[0]
            ));
        }
        if self.data == 1 {
            self.width = vector_width(inputs[1], "the data input")?;
            if self.default_port && !inputs[2].is_scalar() {
                return Err("the default data input must be a scalar".into());
            }
            return Ok(vec![Dims::SCALAR]);
        }
        Ok(vec![expand_all(inputs[1..].iter().copied())?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let control = c.u(0).first().copied().unwrap_or(0.);
        let choices = if self.data == 1 {
            self.width
        } else {
            self.data
        };
        let k = control.trunc() - self.base;
        let pick = if control.is_finite() && k >= 0. && k < choices as f64 {
            k as usize
        } else if self.error_default {
            return Err(format!(
                "the control input {control} selects no data {} (valid: {} to {})",
                if self.data == 1 { "element" } else { "port" },
                self.base,
                self.base + choices as f64 - 1.
            ));
        } else if self.default_port {
            // The additional port follows the data ports.
            let u = c.u(1 + self.data);
            for (i, y) in c.y(0).iter_mut().enumerate() {
                *y = at(u, i);
            }
            return Ok(());
        } else {
            choices - 1
        };
        if self.data == 1 {
            let v = c.u(1)[pick];
            c.y(0)[0] = v;
        } else {
            let u = c.u(1 + pick);
            for (i, y) in c.y(0).iter_mut().enumerate() {
                *y = at(u, i);
            }
        }
        Ok(())
    }
}

// ------------------------------------------- Selector / Assignment ----

/// How one dimension is indexed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum IndexOpt {
    All,
    Vector,
    VectorPort,
    Start,
    StartPort,
}

/// The index settings of a Selector or an Assignment block.
struct Indexing {
    one_based: bool,
    /// Per dimension: option, dialog values (indices or start), the
    /// OutputSizes entry (Selector starting index), the index input port.
    dims: Vec<(IndexOpt, Vec<f64>, usize, Option<usize>)>,
}

impl Indexing {
    /// Reads NumberOfDimensions, IndexMode, IndexOptions, Indices and
    /// OutputSizes; index ports are numbered from `first_port`.
    fn read(p: &mut Params, all: &str, first_port: usize) -> R<Self> {
        let nd = p.scalar("NumberOfDimensions")?;
        if nd != 1. && nd != 2. {
            return Err(format!(
                "parameter 'NumberOfDimensions' must be 1 or 2 (more dimensions are not supported yet), not {nd}"
            ));
        }
        let nd = nd as usize;
        let one_based = p.choice("IndexMode", &["Zero-based", "One-based"])? == 1;
        let options = [
            all,
            "Index vector (dialog)",
            "Index vector (port)",
            "Starting index (dialog)",
            "Starting index (port)",
        ];
        let kinds = [
            IndexOpt::All,
            IndexOpt::Vector,
            IndexOpt::VectorPort,
            IndexOpt::Start,
            IndexOpt::StartPort,
        ];
        let opts_text = p.text("IndexOptions")?;
        let opts: Vec<&str> = opts_text.split(',').map(str::trim).collect();
        let indices_text = p.text("Indices")?;
        let indices = split_top(indices_text);
        let sizes_text = p.text("OutputSizes")?;
        let sizes = split_top(sizes_text);
        if opts.len() != nd {
            return Err(format!(
                "parameter 'IndexOptions' ('{opts_text}') needs {nd} comma-separated options, one per dimension"
            ));
        }
        let mut dims = Vec::with_capacity(nd);
        let mut port = first_port;
        for (d, o) in opts.iter().enumerate() {
            let Some(k) = options.iter().position(|x| x.eq_ignore_ascii_case(o)) else {
                return Err(format!(
                    "invalid index option '{o}' in parameter 'IndexOptions': use {}",
                    options
                        .iter()
                        .map(|x| format!("'{x}'"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            };
            let opt = kinds[k];
            let part = |list: &[&'_ str], name: &str| -> R<String> {
                match list {
                    [one] if nd == 1 => Ok((*one).to_string()),
                    _ => list.get(d).map(|s| (*s).to_string()).ok_or_else(|| {
                        format!("parameter '{name}' needs one entry per dimension ({nd})")
                    }),
                }
            };
            let values = if matches!(opt, IndexOpt::Vector | IndexOpt::Start) {
                let text = part(&indices, "Indices")?;
                let v = eval_text(p, "Indices", &text)?;
                if v.is_empty() {
                    return Err("parameter 'Indices' must not be empty".into());
                }
                if opt == IndexOpt::Start && v.len() != 1 {
                    return Err(format!(
                        "parameter 'Indices' ('{text}'): a starting index is a scalar"
                    ));
                }
                if let Some(x) = v.data.iter().find(|x| x.fract() != 0. || !x.is_finite()) {
                    return Err(format!(
                        "parameter 'Indices' ('{text}') must hold whole numbers, not {x}"
                    ));
                }
                v.data
            } else {
                Vec::new()
            };
            let size = if matches!(opt, IndexOpt::Start | IndexOpt::StartPort)
                && all == "Select all"
            {
                let text = part(&sizes, "OutputSizes")?;
                let v = eval_text(p, "OutputSizes", &text)?;
                match v.data.as_slice() {
                    [s] => whole("OutputSizes", *s, 1., 1e9)? as usize,
                    _ => {
                        return Err(format!(
                            "parameter 'OutputSizes' ('{text}') needs a scalar size per dimension"
                        ));
                    }
                }
            } else {
                0
            };
            let at_port = matches!(opt, IndexOpt::VectorPort | IndexOpt::StartPort).then(|| {
                port += 1;
                port - 1
            });
            dims.push((opt, values, size, at_port));
        }
        Ok(Self { one_based, dims })
    }

    fn ports(&self) -> usize {
        self.dims.iter().filter(|d| d.3.is_some()).count()
    }

    /// The lengths along each dimension of a signal indexed by these
    /// settings.
    fn extents(&self, d: Dims, what: &str) -> R<Vec<usize>> {
        if self.dims.len() == 1 {
            Ok(vec![vector_width(d, what)?])
        } else {
            Ok(vec![d.rows(), d.cols()])
        }
    }

    /// The zero-based indices along dimension `k` of length `len`: dialog
    /// values (checked once) or the values of the index input.
    fn select(&self, k: usize, len: usize, count: usize, u: &[f64]) -> R<Vec<usize>> {
        let (opt, values, _, _) = &self.dims[k];
        let base = if self.one_based { 1. } else { 0. };
        let check = |x: f64| -> R<usize> {
            let i = x - base;
            if x.fract() == 0. && i >= 0. && i < len as f64 {
                Ok(i as usize)
            } else {
                Err(format!(
                    "index {x} is out of range for dimension {} of length {len} ({} indexing allows {base} to {})",
                    k + 1,
                    if self.one_based {
                        "one-based"
                    } else {
                        "zero-based"
                    },
                    base + len as f64 - 1.
                ))
            }
        };
        match opt {
            IndexOpt::All => Ok((0..len).collect()),
            IndexOpt::Vector => values.iter().map(|&x| check(x)).collect(),
            IndexOpt::VectorPort => u.iter().map(|&x| check(x)).collect(),
            IndexOpt::Start | IndexOpt::StartPort => {
                let s = if *opt == IndexOpt::Start {
                    values[0]
                } else {
                    u.first().copied().unwrap_or(base)
                };
                let first = check(s)?;
                if count > 0 {
                    check(s + count as f64 - 1.)?;
                }
                Ok((first..first + count).collect())
            }
        }
    }

    /// How many elements dimension `k` selects, for an index input of
    /// `port` dimensions and a region of `region` along k (Assignment).
    fn count(&self, k: usize, len: usize, port: Option<Dims>, region: usize) -> R<usize> {
        let (opt, values, size, _) = &self.dims[k];
        Ok(match opt {
            IndexOpt::All => len,
            IndexOpt::Vector => values.len(),
            IndexOpt::VectorPort => {
                let d = port.unwrap_or(Dims::SCALAR);
                vector_width(d, "an index input")?
            }
            IndexOpt::Start | IndexOpt::StartPort => {
                if let Some(d) = port.filter(|_| *opt == IndexOpt::StartPort)
                    && !d.is_scalar()
                {
                    return Err(format!("a starting-index input must be a scalar, not {d}"));
                }
                if *size > 0 { *size } else { region }
            }
        })
    }
}

/// Selector: picks elements of its first input by index along one or two
/// dimensions; index inputs follow the data input.
pub struct Selector {
    index: Indexing,
    rate: SampleTime,
    extents: Vec<usize>,
    counts: Vec<usize>,
    /// Dialog-only selections, resolved once the input size is known.
    fixed: Vec<Option<Vec<usize>>>,
}

impl Selector {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            index: Indexing::read(p, "Select all", 1)?,
            rate: p.sample_time("SampleTime")?,
            extents: Vec::new(),
            counts: Vec::new(),
            fixed: Vec::new(),
        })
    }
}

impl SimBlock for Selector {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; 1 + self.index.ports()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let input = inputs[0];
        self.extents = self
            .index
            .extents(input, "the Selector input (one dimension)")?;
        self.counts.clear();
        self.fixed.clear();
        for (k, &len) in self.extents.iter().enumerate() {
            let port = self.index.dims[k].3.map(|i| inputs[i]);
            let count = self.index.count(k, len, port, 0)?;
            if count == 0 {
                return Err(format!("dimension {} selects no elements", k + 1));
            }
            self.counts.push(count);
            self.fixed.push(match self.index.dims[k].0 {
                IndexOpt::VectorPort | IndexOpt::StartPort => None,
                _ => Some(self.index.select(k, len, count, &[])?),
            });
        }
        Ok(vec![match (self.counts.as_slice(), input) {
            ([m], Dims::Vector(_)) => Dims::Vector(*m),
            ([m], Dims::Matrix(1, _)) => Dims::Matrix(1, *m),
            ([m], _) => Dims::Matrix(*m, 1),
            ([m, n], _) => Dims::Matrix(*m, *n),
            _ => unreachable!("one or two dimensions"),
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut sel = Vec::with_capacity(self.extents.len());
        for (k, &len) in self.extents.iter().enumerate() {
            sel.push(match (&self.fixed[k], self.index.dims[k].3) {
                (Some(s), _) => s.clone(),
                (None, Some(port)) => self.index.select(k, len, self.counts[k], c.u(port))?,
                (None, None) => unreachable!("a port option has a port"),
            });
        }
        let u = c.u(0);
        let rows = self.extents[0];
        let y = c.y(0);
        let cols: &[usize] = sel.get(1).map_or(&[0][..], Vec::as_slice);
        let mut k = 0;
        for &j in cols {
            for &i in &sel[0] {
                y[k] = u[i + rows * j];
                k += 1;
            }
        }
        Ok(())
    }
}

/// Assignment: the output is the first input (Y0) with the elements chosen
/// by index replaced by the second input (U; a scalar U fills them all).
pub struct Assignment {
    index: Indexing,
    rate: SampleTime,
    extents: Vec<usize>,
    counts: Vec<usize>,
    fixed: Vec<Option<Vec<usize>>>,
}

impl Assignment {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("OutputInitialize")?;
        Ok(Self {
            index: Indexing::read(p, "Assign all", 2)?,
            rate: p.sample_time("SampleTime")?,
            extents: Vec::new(),
            counts: Vec::new(),
            fixed: Vec::new(),
        })
    }
}

impl SimBlock for Assignment {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; 2 + self.index.ports()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let (y0, u) = (inputs[0], inputs[1]);
        self.extents = self
            .index
            .extents(y0, "the Assignment input Y0 (one dimension)")?;
        let region: Vec<usize> = if u.is_scalar() {
            vec![1; self.extents.len()]
        } else {
            self.index
                .extents(u, "the Assignment input U (one dimension)")?
        };
        self.counts.clear();
        self.fixed.clear();
        for (k, &len) in self.extents.iter().enumerate() {
            let port = self.index.dims[k].3.map(|i| inputs[i]);
            let count = self.index.count(k, len, port, region[k])?;
            self.counts.push(count);
            self.fixed.push(match self.index.dims[k].0 {
                IndexOpt::VectorPort | IndexOpt::StartPort => None,
                _ => Some(self.index.select(k, len, count, &[])?),
            });
        }
        let n: usize = self.counts.iter().product();
        if !u.is_scalar() && u.len() != n {
            return Err(format!(
                "the input U has {} elements ({u}), the indices select {n}",
                u.len()
            ));
        }
        Ok(vec![y0])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut sel = Vec::with_capacity(self.extents.len());
        for (k, &len) in self.extents.iter().enumerate() {
            sel.push(match (&self.fixed[k], self.index.dims[k].3) {
                (Some(s), _) => s.clone(),
                (None, Some(port)) => self.index.select(k, len, self.counts[k], c.u(port))?,
                (None, None) => unreachable!("a port option has a port"),
            });
        }
        let (y0, u) = (c.u(0), c.u(1));
        let rows = self.extents[0];
        let y = c.y(0);
        y.copy_from_slice(y0);
        let cols: &[usize] = sel.get(1).map_or(&[0][..], Vec::as_slice);
        let mut k = 0;
        for &j in cols {
            for &i in &sel[0] {
                y[i + rows * j] = at(u, k);
                k += 1;
            }
        }
        Ok(())
    }
}

// --------------------------------------------------------------- Merge ----

/// Merge: the output is the most recently computed input. An input from
/// the Outport of a conditional subsystem counts as computed when that
/// subsystem runs (stage 2 q3: p1 wires its control signals in); any other
/// input when its value changes at a major step (the later port wins a
/// tie); until then the output is InitialOutput (empty: the last input).
pub struct Merge {
    n: usize,
    initial: Signal,
    active: Option<usize>,
    last: Vec<Vec<f64>>,
    /// Stage 2 q3: inputs from conditional subsystems: computed when the
    /// subsystem runs (control inputs after the data inputs).
    gates: Vec<(usize, super::p1::Control)>,
    controls: usize,
}

impl Merge {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("AllowUnequalInputPortWidths")?;
        p.default_only("InputPortOffsets")?;
        let n = whole("Inputs", p.scalar("Inputs")?, 1., MAX_PORTS as f64)? as usize;
        let initial = p.value("InitialOutput")?;
        if initial.data.iter().any(|x| !x.is_finite()) {
            return Err("parameter 'InitialOutput' must be finite".into());
        }
        let (gates, controls) = super::p1::merge_gates(p.rec, n)?;
        Ok(Self {
            n,
            initial,
            active: None,
            last: Vec::new(),
            gates,
            controls,
        })
    }
}

impl SimBlock for Merge {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.n + self.controls], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let inputs = &inputs[..self.n.min(inputs.len())];
        let d = inputs[0];
        if let Some((i, e)) = inputs.iter().enumerate().find(|(_, e)| **e != d) {
            return Err(format!(
                "input {} has dimensions {e}, input 1 has {d}: Merge inputs must have the same dimensions",
                i + 1
            ));
        }
        if !self.initial.is_empty() && self.initial.len() != 1 && self.initial.len() != d.len() {
            return Err(format!(
                "parameter 'InitialOutput' has {} elements, the inputs have {}",
                self.initial.len(),
                d.len()
            ));
        }
        self.active = None;
        self.last.clear();
        Ok(vec![d])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut active = self.active;
        let mut ran = vec![None; self.n];
        for (i, g) in &mut self.gates {
            ran[*i] = Some(g.ran(c));
        }
        if self.last.len() == self.n {
            for (i, r) in ran.iter().enumerate().take(self.n) {
                if r.unwrap_or_else(|| c.u(i) != self.last[i].as_slice()) {
                    active = Some(i);
                }
            }
        } else {
            // A conditional subsystem that runs at the first step counts.
            if let Some(i) = (0..self.n).rev().find(|i| ran[*i] == Some(true)) {
                active = Some(i);
            }
        }
        if c.major {
            self.last = (0..self.n).map(|i| c.u(i).to_vec()).collect();
            self.active = active;
        }
        match active {
            Some(i) => {
                let u = c.u(i);
                c.y(0).copy_from_slice(u);
            }
            None if self.initial.is_empty() => {
                let u = c.u(self.n - 1);
                c.y(0).copy_from_slice(u);
            }
            None => {
                let v = &self.initial.data;
                for (i, y) in c.y(0).iter_mut().enumerate() {
                    *y = at(v, i);
                }
            }
        }
        Ok(())
    }
}
