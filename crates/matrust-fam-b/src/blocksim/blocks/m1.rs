//! Stage 2 piece m1: the element-wise Math Operations blocks Math Function,
//! Trigonometric Function (atan2 and sincos; the one-input functions live in
//! `math`), Sqrt / Signed Sqrt / Reciprocal Sqrt, Rounding Function, MinMax,
//! MinMax Running Resettable and Polynomial. Divide is a preset of Product
//! (library row only). Real signals only: an option that needs a complex
//! signal is refused by name. Behaviour follows each block's public
//! reference page (https://www.mathworks.com/help/simulink/slref/<block>.html).
use super::{Params, common_dims, math};
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, choose_modes,
};
use crate::blocksim::signal::{Dims, Signal, at, expand_all};

/// Refuses OutputSignalType 'complex' (complex signals are a later piece).
fn real_output(p: &Params) -> R<()> {
    if p.choice("OutputSignalType", &["auto", "real", "complex"])? == 2 {
        return Err(
            "OutputSignalType 'complex' is not supported yet (only 'auto' and 'real')".into(),
        );
    }
    Ok(())
}

/// The Math Function operators in dialog order.
const MATH_OPERATORS: [&str; 14] = [
    "exp",
    "log",
    "10^u",
    "log10",
    "magnitude^2",
    "square",
    "pow",
    "conj",
    "reciprocal",
    "hypot",
    "rem",
    "mod",
    "transpose",
    "hermitian",
];

/// MATLAB `mod`: the remainder with the sign of the divisor; `mod(x, 0)` is x.
fn modulo(x: f64, y: f64) -> f64 {
    if y == 0. {
        return x;
    }
    let r = x % y;
    if r != 0. && (r < 0.) != (y < 0.) {
        r + y
    } else {
        r
    }
}

/// Math Function: one of the functions of its `Operator` list on each
/// element (pow, hypot, rem and mod of two inputs with scalar expansion;
/// transpose and hermitian swap the dimensions). On real signals conj is
/// the identity and hermitian is transpose; log, log10 and pow give NaN
/// where the real result does not exist.
pub struct MathFunction {
    op: usize,
    rate: SampleTime,
    /// Input dimensions (transpose and hermitian).
    input: Dims,
}

impl MathFunction {
    pub fn new(p: &mut Params) -> R<Self> {
        let op = p.choice("Operator", &MATH_OPERATORS)?;
        real_output(p)?;
        if p.choice("AlgorithmType", &["Exact", "Newton-Raphson"])? == 1 {
            return Err(
                "AlgorithmType 'Newton-Raphson' is not supported yet (only 'Exact')".into(),
            );
        }
        Ok(Self {
            op,
            rate: p.sample_time("SampleTime")?,
            input: Dims::SCALAR,
        })
    }

    fn binary(&self) -> bool {
        matches!(MATH_OPERATORS[self.op], "pow" | "hypot" | "rem" | "mod")
    }

    fn unary(&self, x: f64) -> f64 {
        match MATH_OPERATORS[self.op] {
            "exp" => x.exp(),
            "log" => x.ln(),
            "10^u" => 10f64.powf(x),
            "log10" => x.log10(),
            "magnitude^2" | "square" => x * x,
            "reciprocal" => 1. / x,
            _ => x,
        }
    }

    fn pair(&self, x: f64, y: f64) -> f64 {
        match MATH_OPERATORS[self.op] {
            "pow" => x.powf(y),
            "hypot" => x.hypot(y),
            // fmod is exact: x - fix(x/y)*y, NaN for y = 0 as MATLAB rem.
            "rem" => x % y,
            _ => modulo(x, y),
        }
    }
}

impl SimBlock for MathFunction {
    fn ports(&self) -> Ports {
        Ports::new(if self.binary() { &[true; 2] } else { &[true] }, 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.input = inputs[0];
        Ok(vec![match MATH_OPERATORS[self.op] {
            _ if self.binary() => expand_all(inputs.iter().copied())?,
            "transpose" | "hermitian" => match inputs[0] {
                Dims::Vector(n) => Dims::Matrix(1, n),
                Dims::Matrix(r, c) => Dims::Matrix(c, r),
            },
            _ => inputs[0],
        }])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        if self.binary() {
            let v = c.u(1);
            for (i, y) in c.y(0).iter_mut().enumerate() {
                *y = self.pair(at(u, i), at(v, i));
            }
            return Ok(());
        }
        if let ("transpose" | "hermitian", Dims::Matrix(r, cols)) =
            (MATH_OPERATORS[self.op], self.input)
        {
            // y(j, i) = u(i, j); y has `cols` rows.
            let y = c.y(0);
            for i in 0..r {
                for j in 0..cols {
                    y[j + i * cols] = u[i + j * r];
                }
            }
            return Ok(());
        }
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = self.unary(at(u, i));
        }
        Ok(())
    }
}

/// The Trigonometric Function block: atan2 and sincos here, the functions
/// of one real input in [`math::Trigonometry`].
pub fn trigonometry(p: &mut Params) -> R<Box<dyn SimBlock>> {
    let name = p.text("Operator")?.trim().to_ascii_lowercase();
    let sincos = match name.as_str() {
        "atan2" => false,
        "sincos" => true,
        "cos + jsin" => {
            p.default_only("ApproximationMethod")?;
            p.default_only("AngleUnit")?;
            if p.choice("OutputSignalType", &["auto", "real", "complex"])? == 1 {
                return Err(
                    "Operator 'cos + jsin' outputs a complex signal; OutputSignalType 'real' is not allowed".into(),
                );
            }
            return Ok(Box::new(CosJSin {
                rate: p.sample_time("SampleTime")?,
            }));
        }
        _ => return Ok(Box::new(math::Trigonometry::new(p)?)),
    };
    p.default_only("ApproximationMethod")?;
    p.default_only("AngleUnit")?;
    real_output(p)?;
    Ok(Box::new(TrigPair {
        sincos,
        rate: p.sample_time("SampleTime")?,
    }))
}

/// Trigonometric Function 'cos + jsin' (stage 2 q4): exp(ju) =
/// cos u + j sin u of a real input, element by element.
pub struct CosJSin {
    rate: SampleTime,
}

impl SimBlock for CosJSin {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs[0]])
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        if inputs.iter().any(|&c| c) {
            return Some(Err(
                "Operator 'cos + jsin' takes a real input; this input is complex".into(),
            ));
        }
        Some(Ok(vec![true]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let (y, y_im) = c.y_parts(0);
        for (i, (re, im)) in y.iter_mut().zip(y_im.iter_mut()).enumerate() {
            let (s, co) = at(u, i).sin_cos();
            *re = co;
            *im = s;
        }
        Ok(())
    }
}

/// Trigonometric Function atan2 (two inputs y, x: the four-quadrant angle
/// atan2(u1, u2), scalar expansion) or sincos (one input, outputs sin u and
/// cos u).
pub struct TrigPair {
    sincos: bool,
    rate: SampleTime,
}

impl SimBlock for TrigPair {
    fn ports(&self) -> Ports {
        if self.sincos {
            Ports::new(&[true], 2)
        } else {
            Ports::new(&[true; 2], 1)
        }
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(if self.sincos {
            vec![inputs[0]; 2]
        } else {
            vec![expand_all(inputs.iter().copied())?]
        })
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        if self.sincos {
            for (i, y) in c.y(0).iter_mut().enumerate() {
                *y = at(u, i).sin();
            }
            for (i, y) in c.y(1).iter_mut().enumerate() {
                *y = at(u, i).cos();
            }
            return Ok(());
        }
        let x = c.u(1);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = at(u, i).atan2(at(x, i));
        }
        Ok(())
    }
}

/// Sqrt, Signed Sqrt and Reciprocal Sqrt (`Operator` sqrt, signedSqrt,
/// rSqrt): sqrt(u), sign(u)*sqrt(|u|), 1/sqrt(u). A negative input of sqrt
/// or rSqrt gives NaN (real output).
pub struct Sqrt {
    /// 0: sqrt, 1: signedSqrt, 2: rSqrt.
    op: usize,
    rate: SampleTime,
}

impl Sqrt {
    pub fn new(p: &mut Params) -> R<Self> {
        let op = p.choice("Operator", &["sqrt", "signedSqrt", "rSqrt"])?;
        real_output(p)?;
        if p.choice("AlgorithmType", &["Exact", "Newton-Raphson"])? == 1 {
            return Err(
                "AlgorithmType 'Newton-Raphson' is not supported yet (only 'Exact')".into(),
            );
        }
        Ok(Self {
            op,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Sqrt {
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
            *y = match self.op {
                0 => x.sqrt(),
                1 => x.signum() * x.abs().sqrt(),
                _ => 1. / x.sqrt(),
            };
        }
        Ok(())
    }
}

/// Rounding Function: floor, ceil, round (half away from zero) or fix of
/// each element.
pub struct Rounding {
    f: fn(f64) -> f64,
    rate: SampleTime,
}

impl Rounding {
    pub fn new(p: &mut Params) -> R<Self> {
        let fs: [fn(f64) -> f64; 4] = [f64::floor, f64::ceil, f64::round, f64::trunc];
        Ok(Self {
            f: fs[p.choice("Operator", &["floor", "ceil", "round", "fix"])?],
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Rounding {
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
            *y = (self.f)(at(u, i));
        }
        Ok(())
    }
}

/// Whether `a` beats `b` for min (`max` false) or max.
fn beats(max: bool, a: f64, b: f64) -> bool {
    if max { a > b } else { a < b }
}

/// MinMax: with one input the min or max of its elements, with several the
/// element-wise min or max (scalar expansion). Zero crossing: the chosen
/// candidate latches at major steps; one signal per output element and
/// other candidate (the chosen one minus it, sign-flipped for min) marks
/// where another candidate takes over.
pub struct MinMax {
    max: bool,
    n: usize,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// Candidates per output element.
    m: usize,
    /// Per output element: the chosen candidate.
    sel: Vec<usize>,
}

impl MinMax {
    pub fn new(p: &mut Params) -> R<Self> {
        let text = p.text("Inputs")?.trim();
        let n = text
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=crate::blocksim::library::MAX_PORTS).contains(n))
            .ok_or_else(|| {
                format!(
                    "invalid setting '{text}' for parameter 'Inputs': use a positive whole number of inputs"
                )
            })?;
        Ok(Self {
            max: p.choice("Function", &["min", "max"])? == 1,
            n,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            m: 0,
            sel: Vec::new(),
        })
    }

    fn candidate(&self, inputs: &[&[f64]], i: usize, j: usize) -> f64 {
        if self.n == 1 {
            at(inputs[0], j)
        } else {
            at(inputs[j], i)
        }
    }
}

impl SimBlock for MinMax {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.n], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let out = if self.n == 1 {
            if inputs[0].is_empty() {
                return Err("the input of a one-input MinMax block must not be empty".into());
            }
            self.m = inputs[0].len();
            Dims::SCALAR
        } else {
            self.m = self.n;
            expand_all(inputs.iter().copied())?
        };
        self.sel = vec![0; out.len()];
        Ok(vec![out])
    }
    fn n_zc(&self) -> usize {
        if self.latched {
            self.sel.len() * self.m.saturating_sub(1)
        } else {
            0
        }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let inputs: Vec<&[f64]> = (0..self.n).map(|k| c.u(k)).collect();
        let choose = choose_modes(c, self.latched);
        for i in 0..self.sel.len() {
            if choose {
                let mut best = 0;
                for j in 1..self.m {
                    let (a, b) = (
                        self.candidate(&inputs, i, j),
                        self.candidate(&inputs, i, best),
                    );
                    if beats(self.max, a, b) || (b.is_nan() && !a.is_nan()) {
                        best = j;
                    }
                }
                self.sel[i] = best;
            }
            c.y(0)[i] = self.candidate(&inputs, i, self.sel[i]);
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let inputs: Vec<&[f64]> = (0..self.n).map(|k| c.u(k)).collect();
        let sign = if self.max { 1. } else { -1. };
        let mut k = 0;
        for i in 0..self.sel.len() {
            let chosen = self.candidate(&inputs, i, self.sel[i]);
            for j in (0..self.m).filter(|j| *j != self.sel[i]) {
                z[k] = sign * (chosen - self.candidate(&inputs, i, j));
                k += 1;
            }
        }
        Ok(())
    }
}

/// MinMax Running Resettable: y = min or max of u and the previous output
/// (the initial condition at first and wherever the reset input R is
/// nonzero), element-wise with scalar expansion. The previous output is
/// held between major steps like a Memory block.
pub struct MinMaxRunning {
    max: bool,
    initial: Signal,
    width: usize,
    rate: SampleTime,
}

impl MinMaxRunning {
    pub fn new(p: &mut Params) -> R<Self> {
        let max = p.choice("Function", &["min", "max"])? == 1;
        let initial = p.nonempty("vinit")?;
        if initial.data.iter().any(|x| x.is_nan()) {
            return Err("parameter 'vinit' must not contain NaN".into());
        }
        Ok(Self {
            max,
            width: initial.len(),
            initial,
            rate: SampleTime::Inherited,
        })
    }

    fn value(&self, u: &[f64], reset: &[f64], xd: &[f64], i: usize) -> f64 {
        let previous = if at(reset, i) != 0. {
            at(&self.initial.data, i)
        } else {
            xd[i]
        };
        let x = at(u, i);
        if beats(self.max, x, previous) || previous.is_nan() {
            x
        } else {
            previous
        }
    }
}

impl SimBlock for MinMaxRunning {
    fn ports(&self) -> Ports {
        Ports::new(&[true; 2], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn n_dstates(&self) -> usize {
        self.width
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        for (i, x) in xd.iter_mut().enumerate() {
            *x = at(&self.initial.data, i);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, reset) = (c.u(0), c.u(1));
        for i in 0..self.width {
            let y = self.value(u, reset, c.xd, i);
            c.y(0)[i] = y;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let (u, reset) = (c.u(0), c.u(1));
        for i in 0..self.width {
            c.xd[i] = self.value(u, reset, c.xd, i);
        }
        Ok(())
    }
}

/// Polynomial: polyval(coefs, u) on each element (Horner), highest power
/// first.
pub struct Polynomial {
    coefs: Vec<f64>,
}

impl Polynomial {
    pub fn new(p: &mut Params) -> R<Self> {
        let coefs = p.finite("coefs")?;
        if coefs.rows != 1 && coefs.cols != 1 {
            return Err("parameter 'coefs' must be a vector".into());
        }
        Ok(Self { coefs: coefs.data })
    }
}

impl SimBlock for Polynomial {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs[0]])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            *y = self.coefs.iter().fold(0., |acc, a| acc * x + a);
        }
        Ok(())
    }
}

// stage 2 q2
/// Weighted Sample Time Math: with the block's resolved (inherited) sample
/// period Ts and weight w, '+' u + Ts*w, '-' u - Ts*w, '*' u*(Ts*w),
/// '/' u/(Ts*w), 'Ts Only' Ts*w, '1/Ts Only' 1/(Ts*w) (reference page).
/// The resolved sample time must be discrete. 'Ts Only' and '1/Ts Only'
/// output a scalar (they do not read u).
pub struct WeightedSampleTimeMath {
    /// 0 '+', 1 '-', 2 '*', 3 '/', 4 'Ts Only', 5 '1/Ts Only'.
    op: usize,
    weight: f64,
    resolved: SampleTime,
}

impl WeightedSampleTimeMath {
    pub fn new(p: &mut Params) -> R<Self> {
        let op = p.choice("TsampMathOp", &["+", "-", "*", "/", "Ts Only", "1/Ts Only"])?;
        let weight = p.scalar("weightValue")?;
        if !weight.is_finite() {
            return Err("parameter 'weightValue' must be a finite real scalar".into());
        }
        p.default_only("TsampMathImp")?;
        p.default_only("OutDataTypeStr")?;
        Ok(Self {
            op,
            weight,
            resolved: SampleTime::Inherited,
        })
    }
}

impl SimBlock for WeightedSampleTimeMath {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![if self.op >= 4 {
            Dims::SCALAR
        } else {
            inputs[0]
        }])
    }
    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.resolved = own;
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        match self.resolved {
            SampleTime::Discrete { .. } => Ok(()),
            SampleTime::Constant => Err("the Weighted Sample Time Math block needs a discrete sample time; it resolved to constant (inf)".into()),
            _ => Err("the Weighted Sample Time Math block needs a discrete sample time; it resolved to continuous".into()),
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let SampleTime::Discrete { period, .. } = self.resolved else {
            return Err("the Weighted Sample Time Math block has no discrete sample time".into());
        };
        let tw = period * self.weight;
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = match self.op {
                0 => at(u, i) + tw,
                1 => at(u, i) - tw,
                2 => at(u, i) * tw,
                3 => at(u, i) / tw,
                4 => tw,
                _ => 1. / tw,
            };
        }
        Ok(())
    }
}
