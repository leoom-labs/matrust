//! Stage 2 piece k1: Logic and Bit Operations. Relational Operator, Compare
//! To Constant / Zero, Logical Operator, Interval Test (and Dynamic), Detect
//! Change / Increase / Decrease / Rise / Fall, Combinatorial Logic, Bitwise
//! Operator and Shift Arithmetic. Behaviour, ports and defaults follow each
//! block's public reference page
//! (https://www.mathworks.com/help/simulink/slref/<block>.html). Logic
//! outputs are boolean (1/0) unless the dialog names another type; inputs
//! count as true when nonzero. The comparison blocks with a ZeroCross
//! setting latch their outputs at major steps when their crossings are
//! located (signal u1 - u2, or u - constant, per element).
use std::cell::Cell;

use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock, ZcControl, choose_modes};
use crate::blocksim::signal::{DType, Dims, Signal, at};
use crate::typed_array::NumericClass;

/// The relational operators of the comparison blocks, in dialog order.
const RELOPS: [&str; 6] = ["==", "~=", "<", "<=", ">=", ">"];

fn b2f(b: bool) -> f64 {
    f64::from(u8::from(b))
}

fn relate(op: usize, a: f64, b: f64) -> bool {
    match op {
        0 => a == b,
        1 => a != b,
        2 => a < b,
        3 => a <= b,
        4 => a >= b,
        _ => a > b,
    }
}

/// The output type of a logic block: the type 'OutDataTypeStr' names, or
/// boolean for its 'Inherit: Logical ...' / 'Logical ...' texts.
fn logic_type(p: &Params) -> R<DType> {
    Ok(DType::parse(p.text("OutDataTypeStr")?).unwrap_or(DType::Boolean))
}

/// What a comparison block computes per element.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Test {
    /// A relational operator (index into [`RELOPS`]).
    Rel(usize),
    IsInf,
    IsNan,
    IsFinite,
}

/// Relational Operator (two inputs, or one for isInf / isNaN / isFinite),
/// Compare To Constant and Compare To Zero (one input against a constant).
pub struct Compare {
    test: Test,
    /// The right operand of Compare To Constant / Zero.
    constant: Option<Signal>,
    out: DType,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// The latched output per element.
    mode: Vec<f64>,
}

impl Compare {
    pub fn relational(p: &mut Params) -> R<Self> {
        let mut ops: Vec<&str> = RELOPS.to_vec();
        ops.extend(["isInf", "isNaN", "isFinite"]);
        let test = match p.choice("Operator", &ops)? {
            6 => Test::IsInf,
            7 => Test::IsNan,
            8 => Test::IsFinite,
            i => Test::Rel(i),
        };
        p.flag("InputSameDT")?;
        Self::with(p, test, None)
    }
    pub fn to_constant(p: &mut Params) -> R<Self> {
        let op = p.choice("relop", &RELOPS)?;
        let c = p.nonempty("const")?;
        if c.data.iter().any(|x| x.is_nan()) {
            return Err("parameter 'const' must not be NaN".into());
        }
        Self::with(p, Test::Rel(op), Some(c))
    }
    pub fn to_zero(p: &mut Params) -> R<Self> {
        let op = p.choice("relop", &RELOPS)?;
        let zero = Signal {
            rows: 1,
            cols: 1,
            data: vec![0.],
            im: Vec::new(),
        };
        Self::with(p, Test::Rel(op), Some(zero))
    }
    fn with(p: &mut Params, test: Test, constant: Option<Signal>) -> R<Self> {
        let rate = match p.rec.param("SampleTime") {
            Some(_) => p.sample_time("SampleTime")?,
            None => SampleTime::Inherited,
        };
        Ok(Self {
            test,
            constant,
            out: logic_type(p)?,
            rate,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            mode: Vec::new(),
        })
    }
    fn n_inputs(&self) -> usize {
        match (self.test, &self.constant) {
            (_, Some(_)) | (Test::IsInf | Test::IsNan | Test::IsFinite, _) => 1,
            (Test::Rel(_), None) => 2,
        }
    }
    fn operands(&self, c: &Ctx, i: usize) -> (f64, f64) {
        let a = at(c.u(0), i);
        let b = match &self.constant {
            Some(k) => at(&k.data, i),
            None => at(c.u(1), i),
        };
        (a, b)
    }
}

impl SimBlock for Compare {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.n_inputs()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let params: Vec<&Signal> = self.constant.iter().collect();
        let dims = common_dims(&params, true, inputs)?;
        self.mode = vec![0.; dims.len()];
        Ok(vec![dims])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![self.out]))
    }
    fn n_zc(&self) -> usize {
        if self.latched { self.mode.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = matches!(self.test, Test::Rel(_)) && control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if choose_modes(c, self.latched) {
            for i in 0..self.mode.len() {
                let (a, b) = self.operands(c, i);
                self.mode[i] = b2f(match self.test {
                    Test::Rel(op) => relate(op, a, b),
                    Test::IsInf => a.is_infinite(),
                    Test::IsNan => a.is_nan(),
                    Test::IsFinite => a.is_finite(),
                });
            }
        }
        let n = self.mode.len();
        c.y(0)[..n].copy_from_slice(&self.mode);
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        for (i, zi) in z.iter_mut().enumerate().take(self.mode.len()) {
            let (a, b) = self.operands(c, i);
            *zi = a - b;
        }
        Ok(())
    }
}

/// The operators of the Logical Operator block, in dialog order.
const LOGIC_OPS: [&str; 7] = ["AND", "OR", "NAND", "NOR", "XOR", "NXOR", "NOT"];

/// The truth of a logical operator over `n` operands of which `k` are true
/// (NOT takes one operand).
fn combine_truth(op: usize, k: usize, n: usize) -> bool {
    match op {
        0 => k == n,
        1 => k > 0,
        2 => k < n,
        3 => k == 0,
        4 => k % 2 == 1,
        5 => k.is_multiple_of(2),
        _ => k == 0,
    }
}

/// Logical Operator: AND, OR, NAND, NOR, XOR (true for an odd number of
/// true operands), NXOR and NOT. Several inputs combine element by element
/// with scalar expansion; one input (not NOT) combines its own elements into
/// a scalar.
pub struct LogicalOperator {
    op: usize,
    inputs: usize,
    out: DType,
    rate: SampleTime,
    width: usize,
}

impl LogicalOperator {
    pub fn new(p: &mut Params) -> R<Self> {
        let op = p.choice("Operator", &LOGIC_OPS)?;
        let inputs = if op == 6 {
            1
        } else {
            let n = p.scalar("Inputs")?;
            if !(n >= 1. && n.fract() == 0. && n <= 1024.) {
                return Err(format!(
                    "parameter 'Inputs' must be a whole number of input ports from 1 to 1024, not {n}"
                ));
            }
            n as usize
        };
        p.choice("IconShape", &["rectangular", "distinctive"])?;
        p.flag("AllPortsSameDT")?;
        Ok(Self {
            op,
            inputs,
            out: logic_type(p)?,
            rate: p.sample_time("SampleTime")?,
            width: 1,
        })
    }
    fn reduces(&self) -> bool {
        self.inputs == 1 && self.op != 6
    }
}

impl SimBlock for LogicalOperator {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.inputs], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if self.reduces() {
            self.width = inputs.first().map_or(1, |d| d.len());
            return Ok(vec![Dims::SCALAR]);
        }
        let dims = common_dims(&[], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![self.out]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if self.reduces() {
            let u = c.u(0);
            let k = u.iter().filter(|x| **x != 0.).count();
            c.y(0)[0] = b2f(combine_truth(self.op, k, u.len()));
            return Ok(());
        }
        for i in 0..self.width {
            let k = (0..self.inputs).filter(|&j| at(c.u(j), i) != 0.).count();
            c.y(0)[i] = b2f(combine_truth(self.op, k, self.inputs));
        }
        Ok(())
    }
}

/// Interval Test (limits from the dialog, one input) and Interval Test
/// Dynamic (inputs up, u, lo): true when lo < u < up, each end included
/// when the interval is closed there.
pub struct IntervalTest {
    /// (lower, upper) limits of the static block; None: the inputs.
    limits: Option<(Signal, Signal)>,
    closed_left: bool,
    closed_right: bool,
    out: DType,
    width: usize,
}

impl IntervalTest {
    pub fn fixed(p: &mut Params) -> R<Self> {
        let up = p.nonempty("uplimit")?;
        let lo = p.nonempty("lowlimit")?;
        common_dims(&[&lo, &up], true, &[])?;
        let n = lo.len().max(up.len());
        if (0..n).any(|i| at(&lo.data, i).is_nan() || at(&up.data, i).is_nan()) {
            return Err("the interval limits must not be NaN".into());
        }
        Self::with(p, Some((lo, up)))
    }
    pub fn dynamic(p: &mut Params) -> R<Self> {
        Self::with(p, None)
    }
    fn with(p: &mut Params, limits: Option<(Signal, Signal)>) -> R<Self> {
        Ok(Self {
            limits,
            closed_left: p.flag("IntervalClosedLeft")?,
            closed_right: p.flag("IntervalClosedRight")?,
            out: logic_type(p)?,
            width: 1,
        })
    }
}

impl SimBlock for IntervalTest {
    fn ports(&self) -> Ports {
        if self.limits.is_some() {
            Ports::through()
        } else {
            Ports::new(&[true, true, true], 1)
        }
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let params: Vec<&Signal> = self.limits.iter().flat_map(|(l, u)| [l, u]).collect();
        let dims = common_dims(&params, true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![self.out]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..self.width {
            let (x, lo, up) = match &self.limits {
                Some((l, h)) => (at(c.u(0), i), at(&l.data, i), at(&h.data, i)),
                None => (at(c.u(1), i), at(c.u(2), i), at(c.u(0), i)),
            };
            let above = if self.closed_left { x >= lo } else { x > lo };
            let below = if self.closed_right { x <= up } else { x < up };
            c.y(0)[i] = b2f(above && below);
        }
        Ok(())
    }
}

/// Which change a Detect block reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectKind {
    /// u != previous u.
    Change,
    /// u > previous u.
    Increase,
    /// u < previous u.
    Decrease,
    /// u > 0 and previously not.
    RisePositive,
    /// u >= 0 and previously not.
    RiseNonnegative,
    /// u < 0 and previously not.
    FallNegative,
    /// u <= 0 and previously not.
    FallNonpositive,
}

impl DetectKind {
    /// The condition of the Rise / Fall blocks; None for the others (they
    /// keep the previous input value).
    fn condition(self, u: f64) -> Option<bool> {
        Some(match self {
            DetectKind::RisePositive => u > 0.,
            DetectKind::RiseNonnegative => u >= 0.,
            DetectKind::FallNegative => u < 0.,
            DetectKind::FallNonpositive => u <= 0.,
            _ => return None,
        })
    }
}

/// The Detect blocks: one discrete state per element holds the previous
/// input (Change / Increase / Decrease) or the previous value of the
/// block's condition (Rise / Fall); 'vinit' is its value before the first
/// step. The state advances at each sample hit (inherited sample time).
pub struct Detect {
    kind: DetectKind,
    initial: Signal,
    width: usize,
}

impl Detect {
    pub fn new(p: &mut Params, kind: DetectKind) -> R<Self> {
        let initial = p.finite("vinit")?;
        Ok(Self {
            kind,
            width: initial.len(),
            initial,
        })
    }
}

impl SimBlock for Detect {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![DType::Boolean]))
    }
    fn n_dstates(&self) -> usize {
        self.width
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        for (i, x) in xd.iter_mut().enumerate() {
            let v = at(&self.initial.data, i);
            *x = match self.kind.condition(0.) {
                Some(_) => b2f(v != 0.),
                None => v,
            };
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for i in 0..self.width {
            let (x, prev) = (at(u, i), c.xd[i]);
            let y = match self.kind {
                DetectKind::Change => x != prev,
                DetectKind::Increase => x > prev,
                DetectKind::Decrease => x < prev,
                k => k.condition(x) == Some(true) && prev == 0.,
            };
            c.y(0)[i] = b2f(y);
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, s) in c.xd.iter_mut().enumerate() {
            let x = at(u, i);
            *s = self.kind.condition(x).map_or(x, b2f);
        }
        Ok(())
    }
}

/// Combinatorial Logic: the input elements (true when nonzero, the first
/// the most significant bit) pick row 1 + sum(u_i * 2^(m-i)) of the truth
/// table, which has 2^m rows for an input of m elements; the output is that
/// row. The output is double (the default table's type).
pub struct CombinatorialLogic {
    table: Signal,
    bits: usize,
    rate: SampleTime,
}

impl CombinatorialLogic {
    pub fn new(p: &mut Params) -> R<Self> {
        let table = p.finite("TruthTable")?;
        let rows = table.rows;
        if !rows.is_power_of_two() || !(2..=1 << 20).contains(&rows) {
            return Err(format!(
                "the truth table must have 2^m rows for an input of m elements (m >= 1), not {rows}"
            ));
        }
        Ok(Self {
            bits: rows.trailing_zeros() as usize,
            table,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for CombinatorialLogic {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let width = inputs.first().map_or(1, |d| d.len());
        if width != self.bits {
            return Err(format!(
                "a truth table of {} rows needs an input of {} elements, not {width}",
                self.table.rows, self.bits
            ));
        }
        Ok(vec![Dims::Vector(self.table.cols)])
    }
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some(Ok(vec![DType::Double]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let row = c
            .u(0)
            .iter()
            .take(self.bits)
            .fold(0usize, |r, x| 2 * r + usize::from(*x != 0.));
        let rows = self.table.rows;
        for (j, y) in c.y(0).iter_mut().enumerate() {
            *y = self.table.data[j * rows + row];
        }
        Ok(())
    }
}

/// The bit width and signedness of an integer port type.
fn int_class(t: DType, block: &str) -> R<NumericClass> {
    match t {
        DType::Typed(c) if c.is_integer() => Ok(c),
        _ => Err(format!(
            "the {block} block needs an integer input (int8 .. uint64), not {}",
            t.name()
        )),
    }
}

/// A value of class `c` as its bit pattern (two's complement).
fn to_bits(v: f64, c: NumericClass) -> u128 {
    let width = 8 * c.size() as u32;
    (v as i128 as u128) & ((1u128 << width) - 1)
}

/// The value of class `c` with bit pattern `b`.
fn from_bits(b: u128, c: NumericClass) -> f64 {
    let width = 8 * c.size() as u32;
    let b = b & ((1u128 << width) - 1);
    if c.is_signed() && b >> (width - 1) == 1 {
        (b as i128 - (1i128 << width)) as f64
    } else {
        b as f64
    }
}

/// The operators of the Bitwise Operator block, in dialog order.
const BIT_OPS: [&str; 6] = ["AND", "OR", "NAND", "NOR", "XOR", "NOT"];

/// Bitwise Operator: AND, OR, NAND, NOR, XOR or NOT on the bit patterns of
/// integer inputs (two's complement). With 'UseBitMask' the one input meets
/// the mask element by element; otherwise 'NumInputPorts' inputs combine
/// element by element, or the elements of a single input combine into a
/// scalar. NOT has one input. The output has the input's type.
pub struct BitwiseOperator {
    op: usize,
    mask: Option<Signal>,
    inputs: usize,
    class: Cell<Option<NumericClass>>,
    width: usize,
}

impl BitwiseOperator {
    pub fn new(p: &mut Params) -> R<Self> {
        let op = p.choice("logicop", &BIT_OPS)?;
        let use_mask = p.flag("UseBitMask")? && op != 5;
        p.choice("BitMaskRealWorld", &["Stored Integer", "Real World Value"])?;
        let mask = if use_mask {
            let m = p.nonempty("BitMask")?;
            if m.data.iter().any(|x| !x.is_finite() || x.fract() != 0.) {
                return Err("parameter 'BitMask' must hold whole numbers".into());
            }
            Some(m)
        } else {
            None
        };
        let inputs = if use_mask || op == 5 {
            1
        } else {
            let n = p.scalar("NumInputPorts")?;
            if !(n >= 1. && n.fract() == 0. && n <= 1024.) {
                return Err(format!(
                    "parameter 'NumInputPorts' must be a whole number from 1 to 1024, not {n}"
                ));
            }
            n as usize
        };
        Ok(Self {
            op,
            mask,
            inputs,
            class: Cell::new(None),
            width: 1,
        })
    }
    fn reduces(&self) -> bool {
        self.inputs == 1 && self.mask.is_none() && self.op != 5
    }
    fn apply(&self, operands: impl Iterator<Item = u128>) -> u128 {
        let mut it = operands;
        let first = it.next().unwrap_or(0);
        if self.op == 5 {
            return !first;
        }
        let r = it.fold(first, |a, b| match self.op {
            0 | 2 => a & b,
            1 | 3 => a | b,
            _ => a ^ b,
        });
        if self.op == 2 || self.op == 3 { !r } else { r }
    }
}

impl SimBlock for BitwiseOperator {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.inputs], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if self.reduces() {
            self.width = inputs.first().map_or(1, |d| d.len());
            return Ok(vec![Dims::SCALAR]);
        }
        let params: Vec<&Signal> = self.mask.iter().collect();
        let dims = common_dims(&params, true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        Some((|| {
            let first = inputs.first().copied().unwrap_or_default();
            let c = int_class(first, "Bitwise Operator")?;
            if let Some(other) = inputs.iter().find(|t| **t != first) {
                return Err(format!(
                    "the inputs of a Bitwise Operator block must have one data type, not {} and {}",
                    first.name(),
                    other.name()
                ));
            }
            self.class.set(Some(c));
            Ok(vec![first])
        })())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let class = self
            .class
            .get()
            .ok_or("the Bitwise Operator input type is not known")?;
        if self.reduces() {
            let u = c.u(0);
            let r = self.apply(u.iter().map(|x| to_bits(*x, class)));
            c.y(0)[0] = from_bits(r, class);
            return Ok(());
        }
        for i in 0..self.width {
            let r = match &self.mask {
                Some(m) => self.apply(
                    [
                        to_bits(at(c.u(0), i), class),
                        to_bits(at(&m.data, i), class),
                    ]
                    .into_iter(),
                ),
                None => self.apply((0..self.inputs).map(|j| to_bits(at(c.u(j), i), class))),
            };
            c.y(0)[i] = from_bits(r, class);
        }
        Ok(())
    }
}

/// Shift Arithmetic: shifts the bits of an integer input left (bits
/// shifted out are lost, the value wraps in its type) or right (arithmetic:
/// a signed value keeps its sign, rounding towards -inf). 'Bidirectional'
/// shifts left for a positive count and right for a negative one. A double
/// or single input is scaled by 2^n instead. The count comes from the
/// dialog or from input 2. Shifting the binary point (a fixed-point output
/// type) is not supported.
pub struct ShiftArithmetic {
    /// -1 right, 1 left, 0 by the sign of the count.
    direction: i8,
    count: Option<Signal>,
    class: Cell<Option<DType>>,
    width: usize,
}

impl ShiftArithmetic {
    pub fn new(p: &mut Params) -> R<Self> {
        let from_port = p.choice("BitShiftNumberSource", &["Dialog", "Input port"])? == 1;
        let direction = match p.choice("BitShiftDirection", &["Left", "Right", "Bidirectional"])? {
            0 => 1,
            1 => -1,
            _ => 0,
        };
        let count = if from_port {
            None
        } else {
            let n = p.nonempty("BitShiftNumber")?;
            check_counts(&n.data, direction)?;
            Some(n)
        };
        p.default_only("BinPtShiftNumber")?;
        p.choice("DiagnosticForOORShift", &["None", "Warning", "Error"])?;
        p.flag("CheckOORBitShift")?;
        Ok(Self {
            direction,
            count,
            class: Cell::new(None),
            width: 1,
        })
    }
}

fn check_counts(counts: &[f64], direction: i8) -> R<()> {
    for &n in counts {
        if !n.is_finite() || n.fract() != 0. || (direction != 0 && n < 0.) {
            return Err(format!(
                "the number of bits to shift must be a whole number{}, not {n}",
                if direction != 0 { " >= 0" } else { "" }
            ));
        }
    }
    Ok(())
}

impl SimBlock for ShiftArithmetic {
    fn ports(&self) -> Ports {
        if self.count.is_some() {
            Ports::through()
        } else {
            Ports::new(&[true, true], 1)
        }
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let params: Vec<&Signal> = self.count.iter().collect();
        let dims = common_dims(&params, true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        let first = inputs.first().copied().unwrap_or_default();
        if first == DType::Boolean {
            return Some(Err(
                "the Shift Arithmetic block does not accept a boolean input".into(),
            ));
        }
        self.class.set(Some(first));
        Some(Ok(vec![first]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let dtype = self.class.get().unwrap_or_default();
        for i in 0..self.width {
            let x = at(c.u(0), i);
            let n = match &self.count {
                Some(k) => at(&k.data, i),
                None => {
                    let n = at(c.u(1), i);
                    check_counts(&[n], self.direction)?;
                    n
                }
            };
            // Signed shift: positive left, negative right.
            let s = if self.direction == 0 {
                n
            } else {
                f64::from(self.direction) * n
            };
            c.y(0)[i] = match dtype {
                DType::Typed(cl) if cl.is_integer() => {
                    let width = 8 * cl.size() as i64;
                    let s = s.clamp(-128., 128.) as i64;
                    let v = x as i128;
                    if s >= 0 {
                        if s >= width {
                            0.
                        } else {
                            from_bits(to_bits(x, cl) << s, cl)
                        }
                    } else {
                        (v >> (-s).min(127)) as f64
                    }
                }
                _ => x * 2f64.powf(s),
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_patterns_round_trip_in_twos_complement() {
        let i8c = NumericClass::parse("int8").unwrap();
        let u8c = NumericClass::parse("uint8").unwrap();
        assert_eq!(to_bits(-1., i8c), 0xff);
        assert_eq!(from_bits(0x80, i8c), -128.);
        assert_eq!(from_bits(!to_bits(5., u8c), u8c), 250.);
        let u64c = NumericClass::parse("uint64").unwrap();
        assert_eq!(from_bits(to_bits(2f64.powi(53), u64c), u64c), 2f64.powi(53));
    }
}
