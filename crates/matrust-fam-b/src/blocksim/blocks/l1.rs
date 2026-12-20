//! Stage 2 piece l1: the Lookup Tables library. 1-D, 2-D and n-D Lookup
//! Table (BlockType 'Lookup_n-D'), Prelookup, Interpolation Using Prelookup,
//! Direct Lookup Table (n-D) and 1-D Lookup Table Dynamic, after the public
//! reference pages (https://www.mathworks.com/help/simulink/slref/
//! 1dlookuptable.html, nDlookuptable.html, prelookup.html,
//! interpolationusingprelookup.html, directlookuptablend.html,
//! lookuptabledynamic.html). One interpolation core serves the table blocks:
//! a breakpoint search giving (interval index, fraction) per dimension and a
//! weighted sum over the corners of the cell. Vector inputs work element by
//! element; tables are real doubles.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::signal::{DType, Dims, at};

/// Most table dimensions a block accepts (the reference pages' limit).
const MAX_TABLE_DIMS: usize = 30;

/// How a value between breakpoints is taken from the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interp {
    /// The table value at the breakpoint at or below the input.
    Flat,
    /// The table value at the nearest breakpoint (the higher one on a tie).
    Nearest,
    /// Linear between the two breakpoints ('Linear point-slope' and
    /// 'Linear Lagrange' give the same double values).
    Linear,
}

/// The interval of `bp` (strictly increasing, at least 2 points) holding
/// `x`: index k in 0..=n-2 and fraction (x - bp[k]) / (bp[k+1] - bp[k]),
/// below 0 or above 1 outside the breakpoints. One breakpoint gives (0, 0).
pub fn lookup_locate(bp: &[f64], x: f64) -> (usize, f64) {
    let n = bp.len();
    if n < 2 {
        return (0, 0.);
    }
    let k = bp.partition_point(|b| *b <= x).saturating_sub(1).min(n - 2);
    (k, (x - bp[k]) / (bp[k + 1] - bp[k]))
}

/// The table value at one (index, fraction) pair per dimension. `sizes` are
/// the table's extents (column-major, dimension 1 fastest); an index past
/// the last interval reads as the end of that interval. `clip` holds the
/// fractions in [0, 1] (Flat and Nearest always clip).
pub fn lookup_interpolate(
    table: &[f64],
    sizes: &[usize],
    kf: &[(usize, f64)],
    interp: Interp,
    clip: bool,
) -> f64 {
    // Per dimension: two taps (offset, weight); the second may weigh 0.
    let mut taps = [[(0usize, 0f64); 2]; MAX_TABLE_DIMS];
    let mut stride = 1;
    for (d, (&n, &(k, f))) in sizes.iter().zip(kf).enumerate() {
        taps[d] = if n < 2 {
            [(0, 1.), (0, 0.)]
        } else {
            let (k, f) = if k > n - 2 { (n - 2, 1.) } else { (k, f) };
            match interp {
                Interp::Linear => {
                    let f = if clip { f.clamp(0., 1.) } else { f };
                    [(k * stride, 1. - f), ((k + 1) * stride, f)]
                }
                Interp::Flat => {
                    let i = if f >= 1. { k + 1 } else { k };
                    [(i * stride, 1.), (0, 0.)]
                }
                Interp::Nearest => {
                    let i = if f >= 0.5 { k + 1 } else { k };
                    [(i * stride, 1.), (0, 0.)]
                }
            }
        };
        stride *= n;
    }
    let dims = sizes.len();
    let mut sum = 0.;
    for corner in 0..1usize << dims {
        let (mut offset, mut weight) = (0, 1.);
        for (d, tap) in taps.iter().enumerate().take(dims) {
            let (o, w) = tap[(corner >> d) & 1];
            offset += o;
            weight *= w;
        }
        // A zero weight never reads its table value (an inf there would
        // give NaN).
        if weight != 0. {
            sum += weight * table[offset];
        }
    }
    sum
}

/// The NumberOfTableDimensions dialog value: 1..=30.
fn table_dims(p: &Params) -> R<usize> {
    let text = p.text("NumberOfTableDimensions")?.trim();
    let text = text.trim_matches('\'');
    text.parse::<usize>()
        .ok()
        .filter(|n| (1..=MAX_TABLE_DIMS).contains(n))
        .ok_or_else(|| {
            format!(
                "parameter 'NumberOfTableDimensions' must be a whole number from 1 to {MAX_TABLE_DIMS}, not '{text}'"
            )
        })
}

/// A finite table of `n` dimensions and its extents: a vector for n = 1,
/// otherwise the array's sizes padded with trailing 1s (extra dimensions
/// must be 1).
fn nd_table(p: &mut Params, name: &str, n: usize) -> R<(Vec<f64>, Vec<usize>)> {
    let text = p.text(name)?;
    let m = (p.eval)(text)
        .map_err(|e| format!("parameter '{name}' ('{text}') cannot be evaluated: {e}"))?;
    let data = m.data().to_vec();
    if data.is_empty() {
        return Err(format!("parameter '{name}' must not be empty"));
    }
    if data.iter().any(|x| !x.is_finite()) {
        return Err(format!("parameter '{name}' must be finite"));
    }
    let mut dims: Vec<usize> = m.dims().to_vec();
    let sizes = if n == 1 {
        if dims.iter().filter(|d| **d != 1).count() > 1 {
            return Err(format!(
                "parameter '{name}' must be a vector for a 1-D table"
            ));
        }
        vec![data.len()]
    } else {
        dims.resize(dims.len().max(n), 1);
        if dims[n..].iter().any(|d| *d != 1) {
            return Err(format!("parameter '{name}' has more than {n} dimensions"));
        }
        dims.truncate(n);
        dims
    };
    Ok((data, sizes))
}

/// Strictly increasing finite breakpoints with at least 2 points.
fn check_breakpoints(name: &str, bp: &[f64]) -> R<()> {
    if bp.len() < 2 {
        return Err(format!("{name} must have at least 2 points"));
    }
    if bp.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name} must be finite"));
    }
    if bp.windows(2).any(|w| w[1] <= w[0]) {
        return Err(format!("{name} must be strictly monotonically increasing"));
    }
    Ok(())
}

/// Breakpoints given explicitly (`explicit`) or by first point and spacing
/// (`first`, `spacing`, `count` points).
fn breakpoints(
    p: &mut Params,
    even: bool,
    explicit: &str,
    first: &str,
    spacing: &str,
    count: usize,
) -> R<Vec<f64>> {
    let bp = if even {
        let (x0, dx) = (p.scalar(first)?, p.scalar(spacing)?);
        if dx.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
            || !dx.is_finite()
            || !x0.is_finite()
        {
            return Err(format!(
                "parameter '{spacing}' must be positive and '{first}' finite"
            ));
        }
        (0..count).map(|i| x0 + dx * i as f64).collect()
    } else {
        p.nonempty(explicit)?.data
    };
    check_breakpoints(&format!("parameter '{explicit}'"), &bp)?;
    Ok(bp)
}

/// InterpMethod: Flat, Nearest or linear; the spline methods are refused.
fn interp_method(p: &Params, splines: bool) -> R<Interp> {
    let mut options = vec![
        "Flat",
        "Nearest",
        "Linear point-slope",
        "Linear Lagrange",
        "Linear",
    ];
    if splines {
        options.extend(["Cubic spline", "Akima spline"]);
    }
    Ok(match p.choice("InterpMethod", &options)? {
        0 => Interp::Flat,
        1 => Interp::Nearest,
        2..=4 => Interp::Linear,
        _ => {
            return Err(format!(
                "'InterpMethod' = '{}' is not supported yet (only 'Flat', 'Nearest' and 'Linear point-slope')",
                p.text("InterpMethod")?.trim()
            ));
        }
    })
}

/// ExtrapMethod: true for Clip, false for Linear; splines are refused.
fn clip_extrapolation(p: &Params, splines: bool) -> R<bool> {
    let mut options = vec!["Clip", "Linear"];
    if splines {
        options.extend(["Cubic spline", "Akima spline"]);
    }
    match p.choice("ExtrapMethod", &options)? {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(format!(
            "'ExtrapMethod' = '{}' is not supported yet (only 'Clip' and 'Linear')",
            p.text("ExtrapMethod")?.trim()
        )),
    }
}

/// 1-D, 2-D and n-D Lookup Table: input i is looked up in
/// BreakpointsForDimension<i>; the table holds the outputs.
pub struct LookupNd {
    bps: Vec<Vec<f64>>,
    /// Scratch: (index, fraction) per dimension.
    kf: Vec<(usize, f64)>,
    sizes: Vec<usize>,
    table: Vec<f64>,
    interp: Interp,
    clip: bool,
    rate: SampleTime,
}

impl LookupNd {
    pub fn new(p: &mut Params) -> R<Self> {
        let n = table_dims(p)?;
        if n > 3 {
            return Err(format!(
                "'NumberOfTableDimensions' = {n} is not supported yet (at most 3: breakpoint parameters exist for 3 dimensions)"
            ));
        }
        p.default_only("DataSpecification")?;
        p.default_only("TableSource")?;
        p.default_only("UseLastTableValue")?;
        let (table, sizes) = nd_table(p, "Table", n)?;
        let even = p.choice(
            "BreakpointsSpecification",
            &["Explicit values", "Even spacing"],
        )? == 1;
        let mut bps = Vec::with_capacity(n);
        for (i, &size) in sizes.iter().enumerate() {
            let d = i + 1;
            let name = format!("BreakpointsForDimension{d}");
            let bp = breakpoints(
                p,
                even,
                &name,
                &format!("{name}FirstPoint"),
                &format!("{name}Spacing"),
                size,
            )?;
            if bp.len() != size {
                return Err(format!(
                    "the table has {size} elements along dimension {d} but '{name}' has {} points",
                    bp.len()
                ));
            }
            bps.push(bp);
        }
        let interp = interp_method(p, true)?;
        let clip = clip_extrapolation(p, true)? || interp != Interp::Linear;
        Ok(Self {
            kf: vec![(0, 0.); bps.len()],
            bps,
            sizes,
            table,
            interp,
            clip,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for LookupNd {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.sizes.len()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[], true, inputs)?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..c.y(0).len() {
            for (d, bp) in self.bps.iter().enumerate() {
                self.kf[d] = lookup_locate(bp, at(c.u(d), i));
            }
            c.y(0)[i] =
                lookup_interpolate(&self.table, &self.sizes, &self.kf, self.interp, self.clip);
        }
        Ok(())
    }
}

/// Prelookup: the interval index k (from 0) and the fraction f of the input
/// in the breakpoints; with Clip, f stays in [0, 1] (and at or above the last
/// breakpoint k is the last index with f = 0 when UseLastBreakpoint is on).
pub struct Prelookup {
    bp: Vec<f64>,
    clip: bool,
    use_last: bool,
    index_only: bool,
    rate: SampleTime,
    /// 'IndexDataTypeStr' and 'FractionDataTypeStr' (defaults uint32 and
    /// double, whatever the input type).
    index_type: DType,
    fraction_type: DType,
}

/// A Prelookup output data type: a named type (not an inherited rule).
fn prelookup_type(p: &Params, name: &str, default: &str) -> R<DType> {
    let text = p.text(name).unwrap_or(default);
    DType::parse(text.trim()).ok_or_else(|| {
        format!("Prelookup: '{name}' = '{text}' is not supported yet (use 'double', 'single' or 'int8' .. 'uint32')")
    })
}

impl Prelookup {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("BreakpointsDataSource")?;
        let even = p.choice(
            "BreakpointsSpecification",
            &["Explicit values", "Even spacing"],
        )? == 1;
        let count = if even {
            let n = p.scalar("BreakpointsNumPoints")?;
            if !(n >= 2. && n.fract() == 0. && n <= 1e7) {
                return Err(
                    "parameter 'BreakpointsNumPoints' must be a whole number of at least 2".into(),
                );
            }
            n as usize
        } else {
            0
        };
        let bp = breakpoints(
            p,
            even,
            "BreakpointsData",
            "BreakpointsFirstPoint",
            "BreakpointsSpacing",
            count,
        )?;
        let index_only = match p.choice(
            "OutputSelection",
            &["Index and fraction", "Index only", "Index and fraction as bus"],
        )? {
            0 => false,
            1 => true,
            _ => return Err("'OutputSelection' = 'Index and fraction as bus' is not supported yet (no bus signals)".into()),
        };
        Ok(Self {
            bp,
            clip: clip_extrapolation(p, false)?,
            use_last: p.flag("UseLastBreakpoint")?,
            index_only,
            rate: p.sample_time("SampleTime")?,
            index_type: prelookup_type(p, "IndexDataTypeStr", "uint32")?,
            fraction_type: prelookup_type(p, "FractionDataTypeStr", "double")?,
        })
    }
}

impl Prelookup {
    /// Index and fraction of one input after the extrapolation rule.
    fn locate(&self, x: f64) -> (usize, f64) {
        let (k, f) = lookup_locate(&self.bp, x);
        if self.clip && self.use_last && f >= 1. {
            (self.bp.len() - 1, 0.)
        } else if self.clip {
            (k, f.clamp(0., 1.))
        } else {
            (k, f)
        }
    }
}

impl SimBlock for Prelookup {
    fn ports(&self) -> Ports {
        Ports::new(&[true], if self.index_only { 1 } else { 2 })
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let d = common_dims(&[], true, inputs)?;
        Ok(vec![d; if self.index_only { 1 } else { 2 }])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        let mut types = vec![self.index_type];
        if !self.index_only {
            types.push(self.fraction_type);
        }
        Some(Ok(types))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = self.locate(at(u, i)).0 as f64;
        }
        if !self.index_only {
            for (i, y) in c.y(1).iter_mut().enumerate() {
                *y = self.locate(at(u, i)).1;
            }
        }
        Ok(())
    }
}

/// Interpolation Using Prelookup: inputs k1, f1, k2, f2, ... (index from 0
/// and fraction per dimension, as Prelookup gives them) select the table
/// value. An index past the last interval reads the last table value.
pub struct InterpPrelookup {
    sizes: Vec<usize>,
    /// Scratch: (index, fraction) per dimension.
    kf: Vec<(usize, f64)>,
    table: Vec<f64>,
    interp: Interp,
    clip: bool,
    rate: SampleTime,
    /// A named 'OutDataTypeStr'; None: an inherited rule (the fraction
    /// inputs decide, not the uint32 index inputs).
    out: Option<DType>,
}

impl InterpPrelookup {
    pub fn new(p: &mut Params) -> R<Self> {
        let n = table_dims(p)?;
        p.default_only("TableSpecification")?;
        p.default_only("TableSource")?;
        p.default_only("NumSelectionDims")?;
        p.default_only("RequireIndexFractionAsBus")?;
        let (table, sizes) = nd_table(p, "Table", n)?;
        let interp = interp_method(p, false)?;
        let clip = clip_extrapolation(p, false)? || interp != Interp::Linear;
        Ok(Self {
            kf: vec![(0, 0.); sizes.len()],
            sizes,
            table,
            interp,
            clip,
            rate: p.sample_time("SampleTime")?,
            out: p.text("OutDataTypeStr").ok().and_then(DType::parse),
        })
    }
}

impl SimBlock for InterpPrelookup {
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        if let Some(t) = self.out {
            return Some(Ok(vec![t]));
        }
        let mut fractions = inputs.iter().skip(1).step_by(2).copied();
        let first = fractions.next().unwrap_or_default();
        Some(fractions.try_fold(first, DType::combine).map(|t| vec![t]))
    }
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; 2 * self.sizes.len()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[], true, inputs)?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..c.y(0).len() {
            for d in 0..self.sizes.len() {
                let k = at(c.u(2 * d), i);
                if !k.is_finite() {
                    return Err(format!("index input {} is not finite", 2 * d + 1));
                }
                self.kf[d] = (k.max(0.).floor() as usize, at(c.u(2 * d + 1), i));
            }
            c.y(0)[i] =
                lookup_interpolate(&self.table, &self.sizes, &self.kf, self.interp, self.clip);
        }
        Ok(())
    }
}

/// Direct Lookup Table (n-D): zero-based index inputs pick an element, a
/// column or a 2-D matrix of the table. Inputs index the dimensions after
/// the selected ones, in order; indices are rounded down and clipped to the
/// table (the page's out-of-range rule).
pub struct DirectLookup {
    sizes: Vec<usize>,
    table: Vec<f64>,
    /// Dimensions taken whole: 0 element, 1 column, 2 matrix.
    whole: usize,
    rate: SampleTime,
}

impl DirectLookup {
    pub fn new(p: &mut Params) -> R<Self> {
        let n = table_dims(p)?;
        p.default_only("TableIsInput")?;
        let whole = p.choice(
            "InputsSelectThisObjectFromTable",
            &["Element", "Column", "2-D Matrix"],
        )?;
        if whole >= n {
            return Err(format!(
                "'InputsSelectThisObjectFromTable' = '{}' needs a table of more than {whole} dimensions",
                p.text("InputsSelectThisObjectFromTable")?.trim()
            ));
        }
        let (table, sizes) = nd_table(p, "Table", n)?;
        Ok(Self {
            sizes,
            table,
            whole,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for DirectLookup {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.sizes.len() - self.whole], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let d = common_dims(&[], true, inputs)?;
        Ok(vec![match self.whole {
            0 => d,
            _ if !d.is_scalar() => {
                return Err(
                    "the index inputs must be scalars when a column or matrix is selected".into(),
                );
            }
            1 => Dims::Vector(self.sizes[0]),
            _ => Dims::Matrix(self.sizes[0], self.sizes[1]),
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let block: usize = self.sizes[..self.whole].iter().product();
        let count = c.y(0).len() / block.max(1);
        for i in 0..count {
            let (mut offset, mut stride) = (0, block);
            for (d, &size) in self.sizes[self.whole..].iter().enumerate() {
                let x = at(c.u(d), i);
                if x.is_nan() {
                    return Err(format!("index input {} is NaN", d + 1));
                }
                let k = (x.floor().max(0.) as usize).min(size - 1);
                offset += k * stride;
                stride *= size;
            }
            c.y(0)[i * block..(i + 1) * block].copy_from_slice(&self.table[offset..offset + block]);
        }
        Ok(())
    }
}

/// 1-D Lookup Table Dynamic: input 1 is looked up in the breakpoints of
/// input 2 (xdat, strictly increasing) with the table of input 3 (ydat).
pub struct LookupDynamic {
    method: usize,
}

/// LookUpMeth settings, in this order.
const DYNAMIC_METHODS: [&str; 5] = [
    "Interpolation-Extrapolation",
    "Interpolation-Use End Values",
    "Use Input Nearest",
    "Use Input Below",
    "Use Input Above",
];

impl LookupDynamic {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            method: p.choice("LookUpMeth", &DYNAMIC_METHODS)?,
        })
    }
}

impl SimBlock for LookupDynamic {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let (x, xdat, ydat) = (
            inputs.first().copied().unwrap_or(Dims::SCALAR),
            inputs.get(1).map_or(0, |d| d.len()),
            inputs.get(2).map_or(0, |d| d.len()),
        );
        if xdat != ydat || xdat < 2 {
            return Err(format!(
                "xdat ({xdat} elements) and ydat ({ydat} elements) must have the same number of elements, at least 2"
            ));
        }
        Ok(vec![x])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, xd, yd) = (c.u(0), c.u(1), c.u(2));
        check_breakpoints("xdat", xd)?;
        let last = xd.len() - 1;
        for (y, &x) in c.y(0).iter_mut().zip(u) {
            let (k, f) = lookup_locate(xd, x);
            *y = match self.method {
                0 => lookup_interpolate(yd, &[yd.len()], &[(k, f)], Interp::Linear, false),
                1 => lookup_interpolate(yd, &[yd.len()], &[(k, f)], Interp::Linear, true),
                2 => lookup_interpolate(yd, &[yd.len()], &[(k, f)], Interp::Nearest, true),
                3 => lookup_interpolate(yd, &[yd.len()], &[(k, f)], Interp::Flat, true),
                // Above: the smallest xdat at or above x (the last one past
                // the end, the first one before the start).
                _ => {
                    let i = if f <= 0. { k } else { k + 1 };
                    yd[i.min(last)]
                }
            };
        }
        Ok(())
    }
}
