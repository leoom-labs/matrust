//! Math Operations and Signal Routing blocks without states: Gain, Sum,
//! Product, Abs, Sign, Trigonometric Function, Algebraic Constraint and
//! Switch. Abs, Sign and Switch have zero crossings: with them located
//! (variable-step run) the mode (the sign of the input, the Switch branch)
//! latches at major steps and holds through the minor steps; otherwise it
//! follows the current input. Saturation lives in `discontinuities`.
use super::{Params, common_dims};
use crate::blocksim::algloop::Constraint;
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, choose_modes,
};
use crate::blocksim::diagram::BlockRec;
use crate::blocksim::signal::{Dims, Signal, at, expand, expand_all};

/// Unary Minus: negate every element, preserving the input dimensions.
pub struct UnaryMinus {
    rate: SampleTime,
}

impl UnaryMinus {
    pub fn new(p: &mut Params) -> R<Self> {
        // Valid for either setting; the runtime signals are doubles.
        p.flag("SaturateOnIntegerOverflow")?;
        Ok(Self {
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for UnaryMinus {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs[0]])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (y, u) in c.y(0).iter_mut().zip(u) {
            *y = -u;
        }
        Ok(())
    }
}

/// Bias: add a scalar offset or one offset per input element.
pub struct Bias {
    bias: Signal,
    input: Dims,
}

impl Bias {
    pub fn new(p: &mut Params) -> R<Self> {
        p.flag("SaturateOnIntegerOverflow")?;
        let bias = p.finite("Bias")?;
        if bias.rows != 1 && bias.cols != 1 {
            return Err("parameter 'Bias' must be a scalar or vector".into());
        }
        Ok(Self {
            bias,
            input: Dims::SCALAR,
        })
    }
}

impl SimBlock for Bias {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.input = inputs[0];
        Ok(vec![self.input])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        // Validate after dimension propagation: a feedback input may have
        // been provisionally scalar during the first propagation pass.
        if matches!(self.input, Dims::Matrix(..)) {
            return Err("the Bias input must be a scalar or vector".into());
        }
        if self.bias.len() != 1 && self.bias.len() != self.input.len() {
            return Err(format!(
                "parameter 'Bias' has width {}; it must be scalar or match the input width {}",
                self.bias.len(),
                self.input.len()
            ));
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = u[i] + at(&self.bias.data, i);
        }
        Ok(())
    }
}

/// How a Gain multiplies, once the dimensions are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GainPlan {
    /// y = K .* u with scalar expansion.
    Elementwise,
    /// y = K * u: K is m-by-n, u is n-by-q.
    Ku { m: usize, n: usize, q: usize },
    /// y = u * K: u is p-by-m, K is m-by-n.
    Uk { p: usize, m: usize, n: usize },
}

/// Gain: element-wise K.*u, or the matrix products K*u and u*K.
pub struct Gain {
    k: Signal,
    /// 0 element-wise, 1 K*u, 2 u*K, 3 K*u with a vector u.
    mode: usize,
    plan: GainPlan,
    rate: SampleTime,
}

impl Gain {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            k: p.nonempty("Gain")?,
            mode: p.choice(
                "Multiplication",
                &[
                    "Element-wise(K.*u)",
                    "Matrix(K*u)",
                    "Matrix(u*K)",
                    "Matrix(K*u) (u vector)",
                ],
            )?,
            plan: GainPlan::Elementwise,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Gain {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs[0];
        let (m, n) = (self.k.rows, self.k.cols);
        let k_dims = Dims::of_param(m, n, true);
        self.plan = GainPlan::Elementwise;
        // A scalar gain or a scalar input multiplies element by element in
        // every mode.
        if self.mode == 0 || self.k.len() == 1 || (u.is_scalar() && self.mode != 3) {
            let k_dims = if self.mode == 0 {
                k_dims
            } else {
                Dims::of_param(m, n, false)
            };
            return Ok(vec![
                expand(k_dims, u).map_err(|e| format!("{e} (the gain has dimensions {k_dims})"))?,
            ]);
        }
        let mismatch = |need: &str| {
            format!("the gain is {m}-by-{n}, so the input must {need}; it has dimensions {u}")
        };
        let out = match (self.mode, u) {
            (1 | 3, Dims::Vector(len)) if len == n => {
                self.plan = GainPlan::Ku { m, n, q: 1 };
                Dims::Vector(m)
            }
            (3, Dims::Matrix(r, c)) if r * c == n && (r == 1 || c == 1) => {
                self.plan = GainPlan::Ku { m, n, q: 1 };
                Dims::Vector(m)
            }
            (1, Dims::Matrix(r, q)) if r == n => {
                self.plan = GainPlan::Ku { m, n, q };
                Dims::Matrix(m, q)
            }
            (1 | 3, _) => return Err(mismatch(&format!("have {n} rows (or {n} elements)"))),
            (_, Dims::Vector(len)) if len == m => {
                self.plan = GainPlan::Uk { p: 1, m, n };
                Dims::Vector(n)
            }
            (_, Dims::Matrix(p, c)) if c == m => {
                self.plan = GainPlan::Uk { p, m, n };
                Dims::Matrix(p, n)
            }
            _ => return Err(mismatch(&format!("have {m} columns (or {m} elements)"))),
        };
        Ok(vec![out])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![inputs.first().copied().unwrap_or(false)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, u_im) = (c.u(0), c.u_im(0));
        let (y, y_im) = c.y_parts(0);
        gain_into(self.plan, &self.k.data, u, y);
        // A real gain scales the imaginary parts the same way (stage 2 q4).
        if !y_im.is_empty() {
            gain_into(self.plan, &self.k.data, u_im, y_im);
        }
        Ok(())
    }
    fn tune(&mut self, tune: &crate::blocksim::live::Tune) -> R<Option<String>> {
        if !tune.param.eq_ignore_ascii_case("Gain") {
            return Err(format!(
                "parameter '{}' of Gain cannot be tuned while the simulation is running",
                tune.param
            ));
        }
        let (rows, cols, data) = tune.value.as_real_numeric()?;
        if rows != self.k.rows || cols != self.k.cols {
            return Err(format!(
                "cannot tune 'Gain' from {}x{} to {rows}x{cols}: parameter size cannot change during a run",
                self.k.rows, self.k.cols
            ));
        }
        self.k.data.copy_from_slice(&data);
        Ok(None)
    }
}

/// One part (real or imaginary) of a Gain output.
fn gain_into(plan: GainPlan, k: &[f64], u: &[f64], y: &mut [f64]) {
    {
        match plan {
            GainPlan::Elementwise => {
                for (i, y) in y.iter_mut().enumerate() {
                    *y = at(k, i) * at(u, i);
                }
            }
            GainPlan::Ku { m, n, q } => {
                for j in 0..q {
                    for r in 0..m {
                        y[r + m * j] = (0..n).map(|c| k[r + m * c] * at(u, c + n * j)).sum();
                    }
                }
            }
            GainPlan::Uk { p, m, n } => {
                for j in 0..n {
                    for r in 0..p {
                        y[r + p * j] = (0..m).map(|c| at(u, r + p * c) * k[c + m * j]).sum();
                    }
                }
            }
        }
    }
}

/// The operators of a Sum or Product `Inputs` text: a count stands for that
/// many `first` operators; spacers are skipped.
fn operators(text: &str, first: char, second: char) -> Vec<bool> {
    let t = text.trim();
    if let Ok(n) = t.parse::<usize>() {
        return vec![true; n];
    }
    t.chars()
        .filter(|c| *c == first || *c == second)
        .map(|c| c == first)
        .collect()
}

/// Sum: adds or subtracts its inputs element by element; with one input,
/// adds (or subtracts) the elements of that input.
pub struct Sum {
    /// true: add, false: subtract.
    plus: Vec<bool>,
    /// One input, CollapseMode 'Specified dimension': 0 (rows) or 1 (columns).
    collapse: Option<usize>,
    /// Rows of the one input (set by `dims`).
    rows: usize,
    rate: SampleTime,
}

impl Sum {
    pub fn new(p: &mut Params) -> R<Self> {
        let plus = operators(p.text("Inputs")?, '+', '-');
        let collapse = if plus.len() == 1 {
            collapse_dim(p)?
        } else {
            None
        };
        Ok(Self {
            plus,
            collapse,
            rows: 1,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Sum {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.plus.len()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if let [u] = inputs {
            self.rows = u.rows();
        }
        Ok(vec![if self.plus.len() == 1 {
            collapsed_dims(inputs[0], self.collapse)
        } else {
            expand_all(inputs.iter().copied())?
        }])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![inputs.iter().any(|&c| c)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let n = self.plus.len();
        let inputs: Vec<&[f64]> = (0..n).map(|k| c.u(k)).collect();
        let inputs_im: Vec<&[f64]> = (0..n).map(|k| c.u_im(k)).collect();
        let (y, y_im) = c.y_parts(0);
        self.sum_into(&inputs, y);
        // Adding is linear: the imaginary parts add the same way, a real
        // input's part being 0 (stage 2 q4).
        if !y_im.is_empty() {
            self.sum_into(&inputs_im, y_im);
        }
        Ok(())
    }
}

impl Sum {
    /// One part (real or imaginary) of the output.
    fn sum_into(&self, inputs: &[&[f64]], out: &mut [f64]) {
        if let [plus] = self.plus.as_slice() {
            let plus = *plus;
            let u = inputs.first().copied().unwrap_or(&[]);
            if let Some(dim) = self.collapse {
                collapse_into(
                    u,
                    self.rows,
                    dim,
                    out,
                    0.,
                    |y, x| {
                        if plus { y + x } else { y - x }
                    },
                );
                return;
            }
            let total: f64 = u.iter().sum();
            out[0] = if plus { total } else { -total };
            return;
        }
        for (i, y) in out.iter_mut().enumerate() {
            let mut total = 0.;
            for (u, plus) in inputs.iter().zip(&self.plus) {
                if *plus {
                    total += at(u, i);
                } else {
                    total -= at(u, i);
                }
            }
            *y = total;
        }
    }
}

/// One-input Sum/Product: CollapseMode 'All dimensions' (None) or
/// 'Specified dimension' with CollapseDim 1 (Some(0)) or 2 (Some(1)).
fn collapse_dim(p: &mut Params) -> R<Option<usize>> {
    if p.choice("CollapseMode", &["All dimensions", "Specified dimension"])? == 0 {
        return Ok(None);
    }
    let d = p.finite("CollapseDim")?;
    match d.data.as_slice() {
        [x] if *x == 1. || *x == 2. => Ok(Some(*x as usize - 1)),
        _ => Err(format!(
            "parameter 'CollapseDim' must be 1 or 2 (signals have at most two dimensions), not {:?}",
            d.data
        )),
    }
}

/// The output dimensions of a one-input Sum/Product: a scalar, or the input
/// collapsed along one dimension (1-D input: dim 1 gives a scalar, dim 2
/// keeps every element).
fn collapsed_dims(u: Dims, collapse: Option<usize>) -> Dims {
    match (u, collapse) {
        (_, None) | (Dims::Vector(_), Some(0)) => Dims::SCALAR,
        (Dims::Vector(n), Some(_)) => Dims::Vector(n),
        (Dims::Matrix(_, c), Some(0)) => Dims::Matrix(1, c),
        (Dims::Matrix(r, _), Some(_)) => Dims::Matrix(r, 1),
    }
}

/// Folds the column-major `u` (`rows` rows) along dimension `dim` into `y`.
fn collapse_into(
    u: &[f64],
    rows: usize,
    dim: usize,
    y: &mut [f64],
    init: f64,
    f: impl Fn(f64, f64) -> f64,
) {
    y.iter_mut().for_each(|v| *v = init);
    for (k, x) in u.iter().enumerate() {
        let (i, j) = (k % rows.max(1), k / rows.max(1));
        let o = if dim == 0 { j } else { i };
        y[o] = f(y[o], *x);
    }
}

/// Product: multiplies or divides its inputs element by element; with one
/// input (Product of Elements), the product of its elements (`*`) or 1
/// divided by each element in turn (`/`).
pub struct Product {
    /// true: multiply, false: divide.
    times: Vec<bool>,
    /// One input, CollapseMode 'Specified dimension': 0 (rows) or 1 (columns).
    collapse: Option<usize>,
    /// Rows of the one input (set by `dims`).
    rows: usize,
    rate: SampleTime,
}

impl Product {
    pub fn new(p: &mut Params) -> R<Self> {
        if p.choice("Multiplication", &["Element-wise(.*)", "Matrix(*)"])? != 0 {
            return Err(
                "Multiplication 'Matrix(*)' is not supported yet (only 'Element-wise(.*)')".into(),
            );
        }
        let times = operators(p.text("Inputs")?, '*', '/');
        let collapse = if times.len() == 1 {
            collapse_dim(p)?
        } else {
            None
        };
        Ok(Self {
            times,
            collapse,
            rows: 1,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Product {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.times.len()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if let [u] = inputs {
            self.rows = u.rows();
        }
        Ok(vec![if self.times.len() == 1 {
            collapsed_dims(inputs[0], self.collapse)
        } else {
            expand_all(inputs.iter().copied())?
        }])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![inputs.iter().any(|&c| c)]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if !c.y_parts(0).1.is_empty() {
            return self.complex_outputs(c);
        }
        if let [times] = self.times.as_slice() {
            // Product of Elements: u1*u2*...*uN, or (((1/u1)/u2).../uN).
            let times = *times;
            if let Some(dim) = self.collapse {
                let (u, rows) = (c.u(0), self.rows);
                collapse_into(
                    u,
                    rows,
                    dim,
                    c.y(0),
                    1.,
                    |y, x| {
                        if times { y * x } else { y / x }
                    },
                );
                return Ok(());
            }
            let u = c.u(0);
            c.y(0)[0] = if times {
                u.iter().product()
            } else {
                u.iter().fold(1., |y, x| y / x)
            };
            return Ok(());
        }
        let inputs: Vec<&[f64]> = (0..self.times.len()).map(|k| c.u(k)).collect();
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let mut product = 1.;
            for (u, times) in inputs.iter().zip(&self.times) {
                if *times {
                    product *= at(u, i);
                } else {
                    product /= at(u, i);
                }
            }
            *y = product;
        }
        Ok(())
    }
}

impl Product {
    /// The output when an input is complex (stage 2 q4): complex
    /// multiplication and division, element by element or along the
    /// collapsed dimension.
    fn complex_outputs(&mut self, c: &mut Ctx) -> R<()> {
        let n = self.times.len();
        let re: Vec<&[f64]> = (0..n).map(|k| c.u(k)).collect();
        let im: Vec<&[f64]> = (0..n).map(|k| c.u_im(k)).collect();
        let (y, y_im) = c.y_parts(0);
        let step = |acc: (f64, f64), x: (f64, f64), times: bool| {
            if times { cmul(acc, x) } else { cdiv(acc, x) }
        };
        if let [times] = self.times.as_slice() {
            y.iter_mut().for_each(|v| *v = 1.);
            y_im.iter_mut().for_each(|v| *v = 0.);
            let rows = self.rows.max(1);
            for (k, &rk) in re[0].iter().enumerate() {
                let o = match self.collapse {
                    None => 0,
                    Some(0) => k / rows,
                    Some(_) => k % rows,
                };
                let (a, b) = step((y[o], y_im[o]), (rk, at(im[0], k)), *times);
                y[o] = a;
                y_im[o] = b;
            }
            return Ok(());
        }
        for i in 0..y.len() {
            let mut acc = (1., 0.);
            for k in 0..n {
                acc = step(acc, (at(re[k], i), at(im[k], i)), self.times[k]);
            }
            y[i] = acc.0;
            y_im[i] = acc.1;
        }
        Ok(())
    }
}

/// Complex product of (re, im) pairs.
pub fn cmul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// Complex quotient a / b (Smith's scaling, as MATLAB's complex division
/// avoids overflow); a real divisor divides each part.
pub fn cdiv(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    if b.1 == 0. {
        return (a.0 / b.0, a.1 / b.0);
    }
    // Fix round fa (R13): scale both by the same power of two (exact) when
    // the divisor is near overflow or underflow, so `b.0 + b.1 r` stays
    // finite: 1e308 / (1e308 + 1e308i) = (1 - i) / 2, not 0.
    let m = b.0.abs().max(b.1.abs());
    if m.is_finite() && !(1e-290..=1e290).contains(&m) {
        // Two factors: 2^1074 alone would overflow for a subnormal m.
        let e = -(m.log2().floor() as i32);
        let (s1, s2) = (2f64.powi(e / 2), 2f64.powi(e - e / 2));
        let scale = |v: (f64, f64)| (v.0 * s1 * s2, v.1 * s1 * s2);
        return cdiv(scale(a), scale(b));
    }
    if b.0.abs() >= b.1.abs() {
        let r = b.1 / b.0;
        let d = b.0 + b.1 * r;
        ((a.0 + a.1 * r) / d, (a.1 - a.0 * r) / d)
    } else {
        let r = b.0 / b.1;
        let d = b.0 * r + b.1;
        ((a.0 * r + a.1) / d, (a.1 * r - a.0) / d)
    }
}

/// The element-wise functions of [`Elementwise`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Abs,
    /// 1 for a positive input, -1 for a negative one, 0 for zero.
    Sign,
}

/// Abs and Sign. Zero crossing per element at u = 0.
pub struct Elementwise {
    op: Op,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// Per element: the latched sign of the input (1, -1, 0 or NaN).
    mode: Vec<f64>,
}

impl Elementwise {
    pub fn new(p: &mut Params, op: Op) -> R<Self> {
        Ok(Self {
            op,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            mode: Vec::new(),
        })
    }
}

impl SimBlock for Elementwise {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.mode = vec![0.; inputs[0].len()];
        Ok(vec![inputs[0]])
    }
    fn n_zc(&self) -> usize {
        if self.latched { self.mode.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, choose) = (c.u(0), choose_modes(c, self.latched));
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            if choose {
                // Zero stays zero and NaN stays NaN.
                self.mode[i] = if x > 0. {
                    1.
                } else if x < 0. {
                    -1.
                } else {
                    x
                };
                *y = match self.op {
                    Op::Abs => x.abs(),
                    Op::Sign => self.mode[i],
                };
                continue;
            }
            // A held mode: Abs keeps the sign it multiplies by.
            *y = match self.op {
                Op::Abs if self.mode[i] < 0. => -x,
                Op::Abs => x,
                Op::Sign => self.mode[i],
            };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for (i, z) in z.iter_mut().enumerate() {
            *z = at(u, i);
        }
        Ok(())
    }
}

/// Switch: passes the first input where the second (control) input meets
/// the criterion, the third input elsewhere. Zero crossing per element at
/// u2 = Threshold (u2 = 0 for the criterion u2 ~= 0).
pub struct Switch {
    /// 0: u2 >= Threshold, 1: u2 > Threshold, 2: u2 ~= 0.
    criterion: usize,
    threshold: Signal,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// Per element: the latched branch (true: the first input).
    pass: Vec<bool>,
}

impl Switch {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("AllowDiffInputSizes")?;
        Ok(Self {
            criterion: p.choice(
                "Criteria",
                &["u2 >= Threshold", "u2 > Threshold", "u2 ~= 0"],
            )?,
            threshold: p.nonempty("Threshold")?,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            pass: Vec::new(),
        })
    }

    /// The control value minus what it is compared with.
    fn control(&self, control: &[f64], i: usize) -> f64 {
        if self.criterion == 2 {
            at(control, i)
        } else {
            at(control, i) - at(&self.threshold.data, i)
        }
    }
}

impl SimBlock for Switch {
    fn ports(&self) -> Ports {
        Ports::new(&[true; 3], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let thresholds: &[&Signal] = if self.criterion == 2 {
            &[]
        } else {
            &[&self.threshold]
        };
        let dims = common_dims(thresholds, true, inputs)?;
        self.pass = vec![false; dims.len()];
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        if self.latched { self.pass.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (first, control, third) = (c.u(0), c.u(1), c.u(2));
        let choose = choose_modes(c, self.latched);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            if choose {
                let (x, threshold) = (at(control, i), at(&self.threshold.data, i));
                self.pass[i] = match self.criterion {
                    0 => x >= threshold,
                    1 => x > threshold,
                    _ => x != 0.,
                };
            }
            *y = if self.pass[i] {
                at(first, i)
            } else {
                at(third, i)
            };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let control = c.u(1);
        for (i, z) in z.iter_mut().enumerate() {
            *z = self.control(control, i);
        }
        Ok(())
    }
}

/// The functions of one real input of the Trigonometric Function block
/// (`Operator`), by name.
#[allow(clippy::type_complexity)]
const TRIGONOMETRY: [(&str, fn(f64) -> f64); 12] = [
    ("sin", f64::sin),
    ("cos", f64::cos),
    ("tan", f64::tan),
    ("asin", f64::asin),
    ("acos", f64::acos),
    ("atan", f64::atan),
    ("sinh", f64::sinh),
    ("cosh", f64::cosh),
    ("tanh", f64::tanh),
    ("asinh", f64::asinh),
    ("acosh", f64::acosh),
    ("atanh", f64::atanh),
];

/// Trigonometric Function: one of sin ... atanh of each input element, in
/// radians. asin and acos saturate an input outside [-1, 1] to the nearest
/// end unless RemoveProtectionAgainstOutOfRangeInput is 'on'.
pub struct Trigonometry {
    f: fn(f64) -> f64,
    /// Saturate the input to [-1, 1] first.
    protect: bool,
    rate: SampleTime,
}

impl Trigonometry {
    pub fn new(p: &mut Params) -> R<Self> {
        let name = p.text("Operator")?.trim().to_ascii_lowercase();
        let Some((name, f)) = TRIGONOMETRY.iter().find(|(n, _)| *n == name) else {
            return Err(
                if ["atan2", "sincos", "cos + jsin"].contains(&name.as_str()) {
                    format!(
                        "Operator '{name}' is not supported yet (only the functions of one real input: sin, cos, tan, asin, acos, atan, sinh, cosh, tanh, asinh, acosh, atanh)"
                    )
                } else {
                    format!(
                        "invalid setting '{name}' for parameter 'Operator': use sin, cos, tan, asin, acos, atan, sinh, cosh, tanh, asinh, acosh or atanh"
                    )
                },
            );
        };
        p.default_only("ApproximationMethod")?;
        p.default_only("AngleUnit")?;
        if p.choice("OutputSignalType", &["auto", "real", "complex"])? == 2 {
            return Err(
                "OutputSignalType 'complex' is not supported yet (only 'auto' and 'real')".into(),
            );
        }
        Ok(Self {
            f: *f,
            protect: matches!(*name, "asin" | "acos")
                && !p.flag("RemoveProtectionAgainstOutOfRangeInput")?,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Trigonometry {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs[0]])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            *y = (self.f)(if self.protect { x.clamp(-1., 1.) } else { x });
        }
        Ok(())
    }
}

/// The constraint of an Algebraic Constraint block (`Constraint`: 'f(z) = 0'
/// or 'f(z) = z'); None for any other block.
pub fn constraint(rec: &BlockRec) -> R<Option<Constraint>> {
    if rec.block_type != "AlgebraicConstraint" || !rec.mask_type.is_empty() {
        return Ok(None);
    }
    let text = rec.param("Constraint").unwrap_or("f(z) = 0");
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    match compact.as_str() {
        "f(z)=0" => Ok(Some(Constraint::Zero)),
        "f(z)=z" => Ok(Some(Constraint::Z)),
        _ => Err(format!(
            "invalid setting '{text}' for parameter 'Constraint': use 'f(z) = 0' or 'f(z) = z'"
        )),
    }
}

/// Algebraic Constraint: the output z is the value for which the input f(z)
/// is 0 (or z). The block is the unknown of the algebraic loop from its
/// output to its input: the loop solver (`algloop`) writes the output and
/// reads the input as the residual, so `outputs` runs once, before the
/// first step, and gives the initial guess.
pub struct AlgebraicConstraint {
    guess: Signal,
    /// Dimensions of f(z) and of z as of the last `dims` call.
    input: Dims,
    output: Dims,
}

impl AlgebraicConstraint {
    pub fn new(p: &mut Params) -> R<Self> {
        constraint(p.rec)?;
        if p.choice("Solver", &["auto", "Line search", "Trust region"])? == 2 {
            return Err(
                "Solver 'Trust region' is not supported yet (use 'auto' or 'Line search': Newton's method with a line search)"
                    .into(),
            );
        }
        p.default_only("Tolerance")?;
        let guess = p.finite("InitialGuess")?;
        if guess.rows != 1 && guess.cols != 1 {
            return Err(format!(
                "parameter 'InitialGuess' must be a scalar or a vector; it is {}-by-{}",
                guess.rows, guess.cols
            ));
        }
        Ok(Self {
            guess,
            input: Dims::SCALAR,
            output: Dims::SCALAR,
        })
    }
}

impl SimBlock for AlgebraicConstraint {
    fn ports(&self) -> Ports {
        // The output is an algebraic state: no direct feedthrough.
        Ports::new(&[false], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let f = inputs[0];
        if let Dims::Matrix(..) = f {
            return Err(format!(
                "the input f(z) must be a scalar or a vector; it has dimensions {f}"
            ));
        }
        let z = expand(Dims::Vector(self.guess.len()), f)
            .map_err(|e| format!("{e} (the initial guess and the input f(z))"))?;
        (self.input, self.output) = (f, z);
        Ok(vec![z])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        if self.input != self.output {
            return Err(format!(
                "the input f(z) has dimensions {} and the output z (as wide as the initial guess) {}; they must have as many elements, one equation per unknown",
                self.input, self.output
            ));
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = at(&self.guess.data, i);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{block, output, output_as};
    use super::*;

    const GAIN: &str = "simulink/Math Operations/Gain";

    // Gain page: Element-wise(K.*u) expands a scalar; Matrix(K*u) and
    // Matrix(u*K) are matrix products with the input second or first.
    #[test]
    fn gain_modes() {
        let mut g = block(GAIN, &[("Gain", "[1 2 3]")]).unwrap();
        assert_eq!(g.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(3)]);
        assert_eq!(output(g.as_mut(), 0., &[&[2.]]), [2., 4., 6.]);
        assert_eq!(output(g.as_mut(), 0., &[&[1., 1., 2.]]), [1., 2., 6.]);
        assert!(g.dims(&[Dims::Vector(2)]).is_err());

        let ku = [("Gain", "[1 2;3 4;5 6]"), ("Multiplication", "Matrix(K*u)")];
        let mut g = block(GAIN, &ku).unwrap();
        // [1 2;3 4;5 6] * [1;10] = [21;43;65]
        assert_eq!(g.dims(&[Dims::Vector(2)]).unwrap(), [Dims::Vector(3)]);
        assert_eq!(output(g.as_mut(), 0., &[&[1., 10.]]), [21., 43., 65.]);
        assert_eq!(g.dims(&[Dims::Matrix(2, 2)]).unwrap(), [Dims::Matrix(3, 2)]);
        // K * [1 0;0 1] = K
        assert_eq!(
            output_as(g.as_mut(), 0., &[(Dims::Matrix(2, 2), &[1., 0., 0., 1.])]),
            [1., 3., 5., 2., 4., 6.]
        );
        let e = g.dims(&[Dims::Vector(3)]).unwrap_err();
        assert!(e.contains("3-by-2") && e.contains("[3]"), "{e}");

        let uk = [("Gain", "[1 2;3 4;5 6]"), ("Multiplication", "Matrix(u*K)")];
        let mut g = block(GAIN, &uk).unwrap();
        // [1 10 100] * [1 2;3 4;5 6] = [531 642]
        assert_eq!(g.dims(&[Dims::Vector(3)]).unwrap(), [Dims::Vector(2)]);
        assert_eq!(output(g.as_mut(), 0., &[&[1., 10., 100.]]), [531., 642.]);

        let mut g = block(GAIN, &[("Gain", "3"), ("Multiplication", "Matrix(K*u)")]).unwrap();
        assert_eq!(output(g.as_mut(), 0., &[&[1., 2.]]), [3., 6.]);
    }

    // Sum page: "List of signs" with | spacers or a count; one input sums
    // its elements.
    #[test]
    fn sum_signs_counts_and_sum_of_elements() {
        let sum = "simulink/Math Operations/Sum";
        let mut s = block(sum, &[("Inputs", "+|-+")]).unwrap();
        assert_eq!(s.ports().inputs.len(), 3);
        assert_eq!(
            output(s.as_mut(), 0., &[&[1., 2.], &[10.], &[100., 200.]]),
            [91., 192.]
        );
        let mut s = block(sum, &[("Inputs", "3")]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[1.], &[2.], &[3.]]), [6.]);
        let mut s = block(sum, &[("Inputs", "-")]).unwrap();
        assert_eq!(s.dims(&[Dims::Vector(3)]).unwrap(), [Dims::SCALAR]);
        assert_eq!(output(s.as_mut(), 0., &[&[1., 2., 3.]]), [-6.]);
        let mut s = block(sum, &[]).unwrap();
        assert!(s.dims(&[Dims::Vector(2), Dims::Vector(3)]).is_err());
    }

    // Product page: * and / per input; one input multiplies its elements.
    #[test]
    fn product_operators() {
        let product = "simulink/Math Operations/Product";
        let mut p = block(product, &[("Inputs", "*/*")]).unwrap();
        assert_eq!(
            output(p.as_mut(), 0., &[&[6., 8.], &[2.], &[5., 10.]]),
            [15., 40.]
        );
        let mut p = block(product, &[("Inputs", "1")]).unwrap();
        assert_eq!(output(p.as_mut(), 0., &[&[2., 3., 4.]]), [24.]);
        let mut p = block(product, &[("Inputs", "/")]).unwrap();
        assert_eq!(output(p.as_mut(), 0., &[&[2., 4.]]), [0.125]);
        let e = block(product, &[("Multiplication", "Matrix(*)")]).err();
        assert!(e.unwrap().contains("not supported yet"));
    }

    #[test]
    fn abs_sign_saturation_and_switch() {
        let mut a = block("simulink/Math Operations/Abs", &[]).unwrap();
        assert_eq!(output(a.as_mut(), 0., &[&[-2., 0., 3.]]), [2., 0., 3.]);
        let mut s = block("simulink/Math Operations/Sign", &[]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[-2., 0., 3.]]), [-1., 0., 1.]);
        // Saturation page: defaults 0.5 and -0.5.
        let saturation = "simulink/Discontinuities/Saturation";
        let mut s = block(saturation, &[]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[-2., 0.1, 3.]]), [-0.5, 0.1, 0.5]);
        let e = block(saturation, &[("UpperLimit", "-1")]).err();
        assert!(e.unwrap().contains("lower limit"));
        // Switch page: default criterion u2 >= Threshold with Threshold 0.
        let switch = "simulink/Signal Routing/Switch";
        let mut s = block(switch, &[]).unwrap();
        assert_eq!(
            output(s.as_mut(), 0., &[&[1., 2.], &[0., -1.], &[7.]]),
            [1., 7.]
        );
        let mut s = block(switch, &[("Criteria", "u2 > Threshold")]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[1.], &[0.], &[7.]]), [7.]);
        let mut s = block(switch, &[("Criteria", "u2 ~= 0")]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[1.], &[-3.], &[7.]]), [1.]);
    }

    /// Output 0 of `b` in a major or a minor step for one-element inputs.
    fn step(b: &mut dyn SimBlock, major: bool, inputs: &[f64]) -> (f64, Vec<f64>) {
        let store = vec![
            inputs
                .iter()
                .map(|u| Signal {
                    rows: 1,
                    cols: 1,
                    data: vec![*u],
                    im: Vec::new(),
                })
                .collect(),
        ];
        let ins: Vec<(usize, usize)> = (0..inputs.len()).map(|i| (0, i)).collect();
        let mut outs = vec![Signal::zeros(Dims::SCALAR)];
        let mut c = Ctx::new(0., major, &[], &mut [], &store, &ins, &mut outs);
        b.outputs(&mut c).unwrap();
        let mut z = vec![0.; b.n_zc()];
        b.zero_crossings(&mut c, &mut z).unwrap();
        (outs[0].data[0], z)
    }

    // Located zero crossings: the mode chosen at a major step holds in the
    // minor steps (Abs keeps its sign, Sign its value, Switch its branch);
    // the zero-crossing signal is the input (Switch: u2 - Threshold).
    #[test]
    fn latched_modes_hold_through_minor_steps() {
        let mut a = block("simulink/Math Operations/Abs", &[]).unwrap();
        a.dims(&[Dims::SCALAR]).unwrap();
        a.locate_zero_crossings(ZcControl::Local);
        assert_eq!(a.n_zc(), 1);
        assert_eq!(step(a.as_mut(), true, &[2.]), (2., vec![2.]));
        assert_eq!(step(a.as_mut(), false, &[-1.]), (-1., vec![-1.]));
        assert_eq!(step(a.as_mut(), true, &[-1.]).0, 1.);
        let mut s = block("simulink/Math Operations/Sign", &[]).unwrap();
        s.dims(&[Dims::SCALAR]).unwrap();
        s.locate_zero_crossings(ZcControl::All);
        assert_eq!(step(s.as_mut(), true, &[-2.]).0, -1.);
        assert_eq!(step(s.as_mut(), false, &[3.]).0, -1.);
        // Not located: the current input decides in every step.
        s.locate_zero_crossings(ZcControl::Off);
        assert_eq!(s.n_zc(), 0);
        assert_eq!(step(s.as_mut(), false, &[3.]).0, 1.);
        let switch = "simulink/Signal Routing/Switch";
        let mut w = block(switch, &[("Threshold", "0.5")]).unwrap();
        w.dims(&[Dims::SCALAR; 3]).unwrap();
        w.locate_zero_crossings(ZcControl::Local);
        assert_eq!(
            step(w.as_mut(), true, &[1., 0.7, 7.]),
            (1., vec![0.7 - 0.5])
        );
        assert_eq!(step(w.as_mut(), false, &[1., 0.2, 7.]).0, 1.);
        assert_eq!(step(w.as_mut(), true, &[1., 0.2, 7.]).0, 7.);
        let mut w = block(switch, &[("ZeroCross", "off")]).unwrap();
        w.dims(&[Dims::SCALAR; 3]).unwrap();
        w.locate_zero_crossings(ZcControl::Local);
        assert_eq!(w.n_zc(), 0);
    }

    // Trigonometric Function page: the function named by Operator, element
    // by element; asin and acos saturate out-of-range inputs to 1 or -1
    // unless the protection is removed.
    #[test]
    fn trigonometric_functions() {
        let trig = "simulink/Math Operations/Trigonometric Function";
        let mut t = block(trig, &[]).unwrap();
        assert_eq!(output(t.as_mut(), 0., &[&[0., 0.5]]), [0., 0.5f64.sin()]);
        let mut t = block(trig, &[("Operator", "cos")]).unwrap();
        assert_eq!(output(t.as_mut(), 0., &[&[0.]]), [1.]);
        let mut t = block(trig, &[("Operator", "atanh")]).unwrap();
        assert_eq!(output(t.as_mut(), 0., &[&[0.5]]), [0.5f64.atanh()]);
        let mut t = block(trig, &[("Operator", "acos")]).unwrap();
        assert_eq!(
            output(t.as_mut(), 0., &[&[2., -3.]]),
            [0., std::f64::consts::PI]
        );
        let open = [
            ("Operator", "asin"),
            ("RemoveProtectionAgainstOutOfRangeInput", "on"),
        ];
        let mut t = block(trig, &open).unwrap();
        assert!(output(t.as_mut(), 0., &[&[2.]])[0].is_nan());
        // cos + jsin is the complex-output operator (m1::trigonometry).
        assert!(block(trig, &[("Operator", "cos + jsin")]).is_ok());
        let e = block(trig, &[("Operator", "sec")]).err().unwrap();
        assert!(e.contains("'Operator'"), "{e}");
        let e = block(trig, &[("ApproximationMethod", "CORDIC")]).err();
        assert!(e.unwrap().contains("not supported yet"));
    }

    // Algebraic Constraint page: Constraint 'f(z) = 0' or 'f(z) = z'; the
    // initial guess is the first value of z; no direct feedthrough.
    #[test]
    fn algebraic_constraint_dialog() {
        let path = "simulink/Math Operations/Algebraic Constraint";
        let mut a = block(path, &[("InitialGuess", "[1 2]")]).unwrap();
        assert_eq!(a.ports(), Ports::new(&[false], 1));
        // The guess gives the width until the input is known.
        assert_eq!(a.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(2)]);
        assert!(a.start(&run_info()).unwrap_err().contains("[1]"));
        assert_eq!(output(a.as_mut(), 0., &[&[0., 0.]]), [1., 2.]);
        assert!(a.start(&run_info()).is_ok());
        assert!(a.dims(&[Dims::Vector(3)]).is_err());
        assert!(a.dims(&[Dims::Matrix(2, 1)]).is_err());
        // A scalar guess expands to the width of f(z).
        let mut a = block(path, &[("InitialGuess", "3")]).unwrap();
        assert_eq!(output(a.as_mut(), 0., &[&[0., 0., 0.]]), [3., 3., 3.]);
        let rec = |constraint: &str| {
            let row = crate::blocksim::library::lookup(path).unwrap();
            let mut rec = BlockRec::from_library(row, "A");
            let i = rec.param_index("Constraint").unwrap();
            rec.params[i].1 = constraint.into();
            rec
        };
        assert_eq!(constraint(&rec("f(z) = 0")), Ok(Some(Constraint::Zero)));
        assert_eq!(constraint(&rec("f(z)=z")), Ok(Some(Constraint::Z)));
        assert!(constraint(&rec("f(z) = 1")).is_err());
        let gain = crate::blocksim::library::lookup(GAIN).unwrap();
        assert_eq!(constraint(&BlockRec::from_library(gain, "G")), Ok(None));
        let e = block(path, &[("Solver", "Trust region")]).err().unwrap();
        assert!(e.contains("not supported yet"), "{e}");
        let e = block(path, &[("Tolerance", "1e-3")]).err().unwrap();
        assert!(e.contains("not supported yet"), "{e}");
        let e = block(path, &[("InitialGuess", "[1 2;3 4]")]).err().unwrap();
        assert!(e.contains("2-by-2"), "{e}");
        let e = block(path, &[("InitialGuess", "inf")]).err().unwrap();
        assert!(e.contains("finite"), "{e}");
    }

    fn run_info() -> RunInfo {
        RunInfo {
            start: 0.,
            stop: 1.,
            fixed_step: None,
            max_log_values: 1000,
        }
    }
}
