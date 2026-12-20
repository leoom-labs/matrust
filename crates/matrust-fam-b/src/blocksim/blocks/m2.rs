//! Stage 2 piece m2: the vector Math Operations blocks Dot Product, Matrix /
//! Vector Concatenate, Reshape, Permute Dimensions, Find Nonzero Elements,
//! Complex to Real-Imag and Complex to Magnitude-Angle (Product of Elements
//! and Sum of Elements are one-input presets of Product and Sum in `math`).
//! Signals are real and at most 2-D: a dialog value that needs an N-D
//! signal, a variable-size signal or a complex output is refused by name.
//! Behaviour follows each block's public reference page
//! (https://www.mathworks.com/help/simulink/slref/<block>.html).
use super::Params;
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock};
use crate::blocksim::signal::{DType, Dims, Signal, at, expand};

/// Rows and columns of a signal in a matrix operation: a 1-D vector of n
/// elements counts as an n-by-1 column.
fn shape(d: Dims) -> (usize, usize) {
    (d.rows(), d.cols())
}

/// A row or column vector (or a 1-D vector, or a scalar).
fn is_vector(d: Dims) -> bool {
    d.rows() == 1 || d.cols() == 1
}

/// Dot Product: y = sum(conj(u1).*u2) as MATLAB computes it (real signals:
/// conj is the identity). A scalar input expands; vectors of equal length
/// give a scalar, two r-by-c matrices (r, c > 1) the 1-by-c column sums.
pub struct DotProduct {
    rate: SampleTime,
    /// The common dimensions of the inputs after scalar expansion.
    common: Dims,
}

impl DotProduct {
    pub fn new(p: &mut Params) -> R<Self> {
        p.flag("InputSameDT")?;
        Ok(Self {
            rate: p.sample_time("SampleTime")?,
            common: Dims::SCALAR,
        })
    }
}

impl SimBlock for DotProduct {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.common = expand(inputs[0], inputs[1]).map_err(|_| {
            format!(
                "the Dot Product inputs must have the same dimensions (or one may be a scalar): input 1 is {}, input 2 is {}",
                inputs[0], inputs[1]
            )
        })?;
        Ok(vec![if is_vector(self.common) {
            Dims::SCALAR
        } else {
            Dims::Matrix(1, self.common.cols())
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, v) = (c.u(0), c.u(1));
        let n = self.common.len();
        let rows = if is_vector(self.common) {
            n
        } else {
            self.common.rows()
        };
        for (j, y) in c.y(0).iter_mut().enumerate() {
            *y = (j * rows..(j + 1) * rows)
                .map(|i| at(u, i) * at(v, i))
                .sum();
        }
        Ok(())
    }
}

/// Matrix Concatenate ('Multidimensional array') and Vector Concatenate
/// ('Vector'). Matrix mode joins along ConcatenateDimension 1 (rows) or 2
/// (columns), 1-D inputs counting as columns; vector mode joins vectors
/// into a 1-D vector, or a column / row vector when an input is one.
pub struct Concatenate {
    n: usize,
    vector: bool,
    dim: usize,
    inputs: Vec<Dims>,
}

impl Concatenate {
    pub fn new(p: &mut Params) -> R<Self> {
        let n = p.scalar("NumInputs")?;
        if !(n >= 1. && n.fract() == 0. && n <= 1024.) {
            return Err(format!(
                "parameter 'NumInputs' must be a whole number from 1 to 1024, not {n}"
            ));
        }
        let vector = p.choice("Mode", &["Vector", "Multidimensional array"])? == 0;
        let d = p.scalar("ConcatenateDimension")?;
        let dim = if vector {
            1
        } else if d == 1. || d == 2. {
            d as usize
        } else if d >= 3. && d.fract() == 0. {
            return Err(format!(
                "ConcatenateDimension {d} is not supported yet (signals have at most two dimensions)"
            ));
        } else {
            return Err(format!(
                "parameter 'ConcatenateDimension' must be a positive whole number, not {d}"
            ));
        };
        Ok(Self {
            n: n as usize,
            vector,
            dim,
            inputs: Vec::new(),
        })
    }

    fn vector_dims(inputs: &[Dims]) -> R<Dims> {
        let (mut row, mut col) = (false, false);
        for (k, d) in inputs.iter().enumerate() {
            match *d {
                _ if d.len() <= 1 => {}
                Dims::Vector(_) => {}
                Dims::Matrix(1, _) => row = true,
                Dims::Matrix(_, 1) => col = true,
                Dims::Matrix(..) => {
                    return Err(format!(
                        "Vector Concatenate inputs must be vectors: input {} is {d}",
                        k + 1
                    ));
                }
            }
        }
        let total = inputs.iter().map(|d| d.len()).sum();
        match (row, col) {
            (true, true) => Err(
                "Vector Concatenate cannot join row vectors and column vectors: use one orientation"
                    .into(),
            ),
            (true, false) => Ok(Dims::Matrix(1, total)),
            (false, true) => Ok(Dims::Matrix(total, 1)),
            _ => Ok(Dims::Vector(total)),
        }
    }

    fn matrix_dims(&self, inputs: &[Dims]) -> R<Dims> {
        let (r0, c0) = shape(inputs[0]);
        let mut total = 0;
        for (k, d) in inputs.iter().enumerate() {
            let (r, c) = shape(*d);
            let (keep, keep0, add, what) = if self.dim == 1 {
                (c, c0, r, "columns")
            } else {
                (r, r0, c, "rows")
            };
            if keep != keep0 {
                return Err(format!(
                    "Matrix Concatenate along dimension {} needs the same number of {what}: input 1 is {}, input {} is {d}",
                    self.dim,
                    inputs[0],
                    k + 1
                ));
            }
            total += add;
        }
        Ok(if self.dim == 1 {
            Dims::Matrix(total, c0)
        } else {
            Dims::Matrix(r0, total)
        })
    }
}

impl SimBlock for Concatenate {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.n], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.inputs = inputs.to_vec();
        Ok(vec![if self.vector {
            Self::vector_dims(inputs)?
        } else {
            self.matrix_dims(inputs)?
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let parts: Vec<&[f64]> = (0..self.n).map(|k| c.u(k)).collect();
        let y = c.y(0);
        if self.vector || self.dim == 2 {
            // Column-major buffers joined end to end.
            let mut i = 0;
            for u in parts {
                let m = u.len().min(y.len() - i);
                y[i..i + m].copy_from_slice(&u[..m]);
                i += m;
            }
            return Ok(());
        }
        // Along the rows: column j of the output is column j of each input.
        let cols = self.inputs.first().map_or(0, |d| d.cols());
        let mut i = 0;
        for j in 0..cols {
            for (u, d) in parts.iter().zip(&self.inputs) {
                let r = d.rows();
                for k in 0..r {
                    if let Some(slot) = y.get_mut(i) {
                        *slot = u.get(j * r + k).copied().unwrap_or(0.);
                    }
                    i += 1;
                }
            }
        }
        Ok(())
    }
}

/// Reshape: the input's elements, in column-major order, with new
/// dimensions ('1-D array', 'Column vector (2-D)', 'Row vector (2-D)' or
/// 'Customize' with OutputDimensions).
pub struct Reshape {
    mode: usize,
    /// OutputDimensions for 'Customize': [n] (1-D) or [rows, cols].
    custom: Vec<usize>,
}

impl Reshape {
    pub fn new(p: &mut Params) -> R<Self> {
        let mode = p.choice(
            "OutputDimensionality",
            &[
                "1-D array",
                "Column vector (2-D)",
                "Row vector (2-D)",
                "Customize",
                "Derive from reference input",
            ],
        )?;
        let mut custom = Vec::new();
        if mode == 3 {
            let v = p.nonempty("OutputDimensions")?;
            if v.data.iter().any(|x| !(*x >= 0. && x.fract() == 0.)) {
                return Err(format!(
                    "parameter 'OutputDimensions' must hold whole numbers >= 0, not {:?}",
                    v.data
                ));
            }
            if v.data.len() > 2 {
                return Err(
                    "OutputDimensions with more than two entries are not supported yet (signals have at most two dimensions)"
                        .into(),
                );
            }
            custom = v.data.iter().map(|x| *x as usize).collect();
        }
        Ok(Self { mode, custom })
    }
}

impl SimBlock for Reshape {
    fn ports(&self) -> Ports {
        if self.mode == 4 {
            // 'Derive from reference input': only the reference's
            // dimensions are used, never its values.
            Ports::new(&[true, false], 1)
        } else {
            Ports::through()
        }
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let n = inputs[0].len();
        let out = match (self.mode, self.custom.as_slice()) {
            (0, _) => Dims::Vector(n),
            (1, _) => Dims::Matrix(n, 1),
            (2, _) => Dims::Matrix(1, n),
            (4, _) => *inputs
                .get(1)
                .ok_or("Reshape needs its reference input (port 2)")?,
            (_, [m]) => Dims::Vector(*m),
            (_, [r, c]) => Dims::Matrix(*r, *c),
            _ => unreachable!("OutputDimensions has one or two entries"),
        };
        if out.len() != n {
            return Err(format!(
                "Reshape cannot give an input of {n} elements ({}) the dimensions {out}",
                inputs[0]
            ));
        }
        Ok(vec![out])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let y = c.y(0);
        let n = y.len().min(u.len());
        y[..n].copy_from_slice(&u[..n]);
        Ok(())
    }
}

/// Permute Dimensions: Order [1,2] keeps the input, [2,1] transposes it (a
/// 1-D vector of n elements counts as n-by-1). Trailing dimensions beyond
/// the second may appear only in place ([2,1,3]).
pub struct Permute {
    swap: bool,
    input: Dims,
}

impl Permute {
    pub fn new(p: &mut Params) -> R<Self> {
        let order = p.nonempty("Order")?.data;
        let k = order.len();
        let mut seen = vec![false; k];
        for &x in &order {
            let ok = x >= 1. && x.fract() == 0. && x <= k as f64 && !seen[x as usize - 1];
            if !ok {
                return Err(format!(
                    "parameter 'Order' must be a permutation of 1:{k}, not {order:?}"
                ));
            }
            seen[x as usize - 1] = true;
        }
        if k < 2 {
            return Err("parameter 'Order' must have at least two entries (e.g. [2,1])".into());
        }
        if order
            .iter()
            .enumerate()
            .skip(2)
            .any(|(i, x)| *x != (i + 1) as f64)
        {
            return Err(format!(
                "Order {order:?} moves a dimension beyond the second: not supported yet (signals have at most two dimensions)"
            ));
        }
        Ok(Self {
            swap: order[0] == 2.,
            input: Dims::SCALAR,
        })
    }
}

impl SimBlock for Permute {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.input = inputs[0];
        let (r, c) = shape(inputs[0]);
        Ok(vec![if !self.swap {
            inputs[0]
        } else {
            Dims::Matrix(c, r)
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let (r, cols) = shape(self.input);
        let y = c.y(0);
        if !self.swap {
            let n = y.len().min(u.len());
            y[..n].copy_from_slice(&u[..n]);
            return Ok(());
        }
        // y(j, i) = u(i, j); y has `cols` rows.
        for i in 0..r {
            for j in 0..cols {
                if let (Some(slot), Some(v)) = (y.get_mut(i * cols + j), u.get(j * r + i)) {
                    *slot = *v;
                }
            }
        }
        Ok(())
    }
}

/// Find Nonzero Elements: the indices (linear, or one subscript output per
/// dimension) of the nonzero input elements in column-major order, and
/// their values on request. Without variable-size signals the outputs keep
/// the upper-bound size (the input's element count): the first k entries
/// are the k found elements, the rest are padding (index 0 one-based, -1
/// zero-based; value 0).
pub struct Find {
    subscripts: bool,
    ndims: usize,
    zero_based: bool,
    values: bool,
    index_type: DType,
    input: Dims,
}

impl Find {
    pub fn new(p: &mut Params) -> R<Self> {
        let subscripts = p.choice("IndexOutputFormat", &["Linear indices", "Subscripts"])? == 1;
        let nd = p.scalar("NumberOfInputDimensions")?;
        if subscripts && nd != 1. && nd != 2. {
            return Err(format!(
                "NumberOfInputDimensions {nd} is not supported yet (signals have at most two dimensions)"
            ));
        }
        let zero_based = p.choice("IndexMode", &["Zero-based", "One-based"])? == 0;
        let text = p.text("OutDataTypeStr")?;
        // The internal rule gives int32 indices.
        let rule = text
            .trim()
            .eq_ignore_ascii_case("Inherit: Inherit via internal rule");
        let index_type = match DType::parse(if rule { "int32" } else { text }) {
            Some(t @ (DType::Double | DType::Typed(_))) => t,
            _ => {
                return Err(format!(
                    "OutDataTypeStr '{text}' is not supported (use 'int32', 'uint32', 'double', ...)"
                ));
            }
        };
        Ok(Self {
            subscripts,
            ndims: if subscripts { nd as usize } else { 1 },
            zero_based,
            values: p.flag("ShowOutputPortForNonzeroInputValues")?,
            index_type,
            input: Dims::SCALAR,
        })
    }
}

impl SimBlock for Find {
    fn ports(&self) -> Ports {
        Ports::new(&[true], self.ndims + usize::from(self.values))
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let d = inputs[0];
        let input_dims = if matches!(d, Dims::Vector(_)) { 1 } else { 2 };
        if self.subscripts && self.ndims != input_dims {
            return Err(format!(
                "NumberOfInputDimensions is {} but the input {d} has {input_dims}",
                self.ndims
            ));
        }
        self.input = d;
        let out = match d {
            Dims::Vector(n) => Dims::Vector(n),
            Dims::Matrix(r, c) => Dims::Matrix(r * c, 1),
        };
        Ok(vec![out; self.ndims + usize::from(self.values)])
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        let mut t = vec![self.index_type; self.ndims];
        if self.values {
            t.push(inputs.first().copied().unwrap_or_default());
        }
        Some(Ok(t))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let base = if self.zero_based { 0. } else { 1. };
        let pad = base - 1.;
        let rows = self.input.rows().max(1);
        let found: Vec<usize> = (0..u.len()).filter(|&i| u[i] != 0.).collect();
        let n = u.len();
        let outs = self.ndims + usize::from(self.values);
        for port in 0..outs {
            let y = c.y(port);
            for (slot, out) in y.iter_mut().enumerate().take(n) {
                *out = match found.get(slot) {
                    None if port < self.ndims => pad,
                    None => 0.,
                    Some(&i) if port == self.ndims => u[i],
                    Some(&i) if !self.subscripts => i as f64 + base,
                    Some(&i) if port == 0 && self.ndims == 2 => (i % rows) as f64 + base,
                    Some(&i) if self.ndims == 2 => (i / rows) as f64 + base,
                    Some(&i) => i as f64 + base,
                };
            }
        }
        Ok(())
    }
}

/// Complex to Real-Imag and Complex to Magnitude-Angle on the real signals
/// the engine carries: real part u and imaginary part 0; magnitude |u| and
/// angle atan2(0, u) (0, or pi for a negative input).
pub struct ComplexParts {
    polar: bool,
    /// Which parts are output: (first, second).
    parts: (bool, bool),
    rate: SampleTime,
}

impl ComplexParts {
    pub fn real_imag(p: &mut Params) -> R<Self> {
        Self::new(p, false, &["Real and imag", "Real", "Imag"])
    }
    pub fn magnitude_angle(p: &mut Params) -> R<Self> {
        Self::new(p, true, &["Magnitude and angle", "Magnitude", "Angle"])
    }
    fn new(p: &mut Params, polar: bool, options: &[&str]) -> R<Self> {
        let parts = match p.choice("Output", options)? {
            0 => (true, true),
            1 => (true, false),
            _ => (false, true),
        };
        Ok(Self {
            polar,
            parts,
            rate: p.sample_time("SampleTime")?,
        })
    }
    /// One part of x + jy (y = 0 for a real input).
    fn part(&self, second: bool, x: f64, y: f64) -> f64 {
        match (self.polar, second) {
            (false, false) => x,
            (false, true) => y,
            (true, false) => x.hypot(y),
            (true, true) => y.atan2(x),
        }
    }
}

impl SimBlock for ComplexParts {
    fn ports(&self) -> Ports {
        Ports::new(
            &[true],
            usize::from(self.parts.0) + usize::from(self.parts.1),
        )
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs[0]; self.ports().outputs])
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        // The parts keep the input's type, except that the angle of an
        // integer or boolean input (0 or pi) is double.
        let t = inputs.first().copied().unwrap_or_default();
        let angle = match t {
            DType::Typed(c) if !c.is_integer() => t,
            _ => DType::Double,
        };
        let mut out = Vec::new();
        if self.parts.0 {
            out.push(t);
        }
        if self.parts.1 {
            out.push(if self.polar { angle } else { t });
        }
        Some(Ok(out))
    }
    fn out_complex(&self, _inputs: &[bool]) -> Option<R<Vec<bool>>> {
        // A complex input is the block's purpose; the parts are real.
        Some(Ok(vec![false; self.ports().outputs]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, u_im) = (c.u(0), c.u_im(0));
        let mut port = 0;
        for (on, second) in [(self.parts.0, false), (self.parts.1, true)] {
            if !on {
                continue;
            }
            for (i, y) in c.y(port).iter_mut().enumerate() {
                *y = self.part(second, at(u, i), at(u_im, i));
            }
            port += 1;
        }
        Ok(())
    }
}

/// Real-Imag to Complex (u1 + j u2) and Magnitude-Angle to Complex
/// (u1 (cos u2 + j sin u2)), stage 2 q4
/// (https://www.mathworks.com/help/simulink/slref/realimagtocomplex.html,
/// .../magnitudeangletocomplex.html). With one input ('Real', 'Imag',
/// 'Magnitude' or 'Angle') the other part is 'ConstantPart'. Inputs are
/// real; the output is complex, with scalar expansion of the operands.
pub struct ToComplex {
    polar: bool,
    /// 0 both parts are inputs, 1 the first part only, 2 the second only.
    input: usize,
    constant: Signal,
    rate: SampleTime,
}

pub fn to_complex(p: &mut Params, polar: bool) -> R<Box<dyn SimBlock>> {
    let options: &[&str] = if polar {
        p.default_only("ApproximationMethod")?;
        &["Magnitude and angle", "Magnitude", "Angle"]
    } else {
        &["Real and imag", "Real", "Imag"]
    };
    let input = p.choice("Input", options)?;
    let constant = if input == 0 {
        Signal::zeros(Dims::SCALAR)
    } else {
        p.finite("ConstantPart")?
    };
    if constant.is_empty() {
        return Err("parameter 'ConstantPart' must not be empty".into());
    }
    Ok(Box::new(ToComplex {
        polar,
        input,
        constant,
        rate: p.sample_time("SampleTime")?,
    }))
}

impl SimBlock for ToComplex {
    fn ports(&self) -> Ports {
        Ports::new(if self.input == 0 { &[true; 2] } else { &[true] }, 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let other = if self.input == 0 {
            inputs[1]
        } else {
            Dims::of_param(self.constant.rows, self.constant.cols, true)
        };
        Ok(vec![expand(inputs[0], other)?])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        if inputs.iter().any(|&c| c) {
            return Some(Err("the inputs must be real; this input is complex".into()));
        }
        Some(Ok(vec![true]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let k = self.constant.data.as_slice();
        let (a, b) = match self.input {
            0 => (c.u(0), c.u(1)),
            1 => (c.u(0), k),
            _ => (k, c.u(0)),
        };
        let (y, y_im) = c.y_parts(0);
        for (i, yi) in y.iter_mut().enumerate() {
            let (x, z) = (at(a, i), at(b, i));
            let (re, im) = if self.polar {
                (x * z.cos(), x * z.sin())
            } else {
                (x, z)
            };
            *yi = re;
            if let Some(v) = y_im.get_mut(i) {
                *v = im;
            }
        }
        Ok(())
    }
}
