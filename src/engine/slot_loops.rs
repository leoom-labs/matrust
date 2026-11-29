//! Loop-local scalar CFG (amendment 1, option b).
//! A guard switches the current instruction to the existing evaluator. Branches,
//! loop snapshots and counters stay in the CFG; no statement/header is replayed.
//! Simple statements outside the subset are `General` instructions: the slots
//! are flushed, the statement runs on the general path, and the slots are
//! re-validated and reloaded before the next slot-form instruction.
//! Compilation and guard evaluation are pure; general kernels own every fallback.
use super::{
    Engine, Execution, Value,
    control_flow::IterationValues,
    scalar_loops::{self, Scalar},
};
use crate::{
    Array, LogicalMatrix, Matrix, Result,
    syntax::{Expr, Statement, StatementKind, Token},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};

#[derive(Clone)]
enum E {
    Literal(Scalar),
    Slot(usize),
    Load(usize, Vec<E>),
    Unary(bool, Box<E>),
    Not(Box<E>),
    Binary(Token, Box<E>, Box<E>),
    Builtin(Builtin, Vec<E>),
}
#[derive(Clone, Copy)]
enum Builtin {
    Abs,
    Sqrt,
    Exp,
    Log,
    Sin,
    Cos,
    Tan,
    Floor,
    Ceil,
    Round,
    Fix,
    Mod,
    Rem,
    Min,
    Max,
    Sign,
}
impl Builtin {
    fn named(name: &str, n: usize) -> Option<Self> {
        Some(match (name, n) {
            ("abs", 1) => Self::Abs,
            ("sqrt", 1) => Self::Sqrt,
            ("exp", 1) => Self::Exp,
            ("log", 1) => Self::Log,
            ("sin", 1) => Self::Sin,
            ("cos", 1) => Self::Cos,
            ("tan", 1) => Self::Tan,
            ("floor", 1) => Self::Floor,
            ("ceil", 1) => Self::Ceil,
            ("round", 1) => Self::Round,
            ("fix", 1) => Self::Fix,
            ("sign", 1) => Self::Sign,
            ("mod", 2) => Self::Mod,
            ("rem", 2) => Self::Rem,
            ("min", 2) => Self::Min,
            ("max", 2) => Self::Max,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Abs => "abs",
            Self::Sqrt => "sqrt",
            Self::Exp => "exp",
            Self::Log => "log",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Tan => "tan",
            Self::Floor => "floor",
            Self::Ceil => "ceil",
            Self::Round => "round",
            Self::Fix => "fix",
            Self::Mod => "mod",
            Self::Rem => "rem",
            Self::Min => "min",
            Self::Max => "max",
            Self::Sign => "sign",
        }
    }
}

#[derive(Clone, Copy)]
enum GuardReason {
    MissingVar,
    NonScalar,
    LogicalIndex,
    LogicalTarget,
    LogicalStore,
    OutOfBounds,
    Complex,
    NanTruth,
    BinaryGuard,
    Builtin(Builtin),
    CondLogicalOp,
    RangeGuard,
    IterValueGuard,
    NdArray,
    LogicalArray,
    NonNumericIter,
}
impl GuardReason {
    fn format(self) -> String {
        match self {
            Self::MissingVar => "missing-var".into(),
            Self::NonScalar => "non-scalar".into(),
            Self::LogicalIndex => "logical-index".into(),
            Self::LogicalTarget => "logical-target".into(),
            Self::LogicalStore => "logical-store".into(),
            Self::OutOfBounds => "out-of-bounds".into(),
            Self::Complex => "complex".into(),
            Self::NanTruth => "nan-truth".into(),
            Self::BinaryGuard => "binary-guard".into(),
            Self::Builtin(b) => format!("builtin:{}", b.name()),
            Self::CondLogicalOp => "cond-logical-op".into(),
            Self::RangeGuard => "range-guard".into(),
            Self::IterValueGuard => "iter-value-guard".into(),
            Self::NdArray => "nd-array".into(),
            Self::LogicalArray => "logical-array".into(),
            Self::NonNumericIter => "non-numeric-iter".into(),
        }
    }
}
/// A whitelisted builtin of real double scalars through the kernel the general
/// path applies to a 1x1 double (bit-identical). None where that path gives a
/// complex result (sqrt/log of a negative), so the statement falls back.
#[inline(always)]
fn builtin(f: Builtin, x: f64, y: f64) -> Option<f64> {
    use crate::matrix::kernel;
    Some(match f {
        Builtin::Abs => kernel::abs(x),
        Builtin::Sqrt if x < 0. => return None,
        Builtin::Sqrt => kernel::sqrt(x),
        Builtin::Exp => kernel::exp(x),
        Builtin::Log if x < 0. => return None,
        Builtin::Log => kernel::log(x),
        Builtin::Sin => kernel::sin(x),
        Builtin::Cos => kernel::cos(x),
        Builtin::Tan => kernel::tan(x),
        Builtin::Floor => kernel::floor(x),
        Builtin::Ceil => kernel::ceil(x),
        Builtin::Round => kernel::round(x),
        Builtin::Fix => f64::trunc(x),
        Builtin::Sign => super::elementary::sign_value(x),
        Builtin::Mod => super::elementary::mod_value(x, y),
        Builtin::Rem => super::elementary::rem_value(x, y),
        Builtin::Min => super::reductions::pair_min(x, y),
        Builtin::Max => super::reductions::pair_max(x, y),
    })
}

// The flat form of an `E` tree: one op per operator over `f64` registers, so
// the double path has no tree walk, no `Scalar` class and no `Token` match.
// It assumes what the loop almost always has (scalar operands of the expected
// class, matrices as index targets, subscripts in range, real results). When
// an assumption fails the program returns None, having changed only
// temporaries, and the tree evaluator (`State::eval`) decides: it gives the
// value in the rare valid cases outside the flat form and the guard reason
// otherwise. A flat result is the tree's result: the same IEEE operations on
// the same operands, and the node count the tree walk would have charged.

/// A register of `State::regs`: `TEMPS` temporaries, then the scalar value of
/// every slot, then the plan's constants.
type R = u32;
/// Temporaries of one program: an operator at tree depth d writes register
/// `base + d` (the tree is at most 32 deep; a store adds two subscripts).
const TEMPS: usize = 40;
/// Slot tag bits. Readable as a real scalar from its register (a scalar, or
/// the element of a 1x1 matrix mirrored there).
const NUM: u8 = 1;
/// ... and of class double (not a logical scalar).
const DOUBLE: u8 = 2;
/// Holds a matrix in `State::mats`.
const MAT: u8 = 4;

#[derive(Clone, Copy)]
enum X {
    Add(R, R, R),
    Sub(R, R, R),
    Mul(R, R, R),
    Div(R, R, R),
    Pow(R, R, R),
    Neg(R, R),
    Eq(R, R, R),
    Ne(R, R, R),
    Lt(R, R, R),
    Le(R, R, R),
    Gt(R, R, R),
    Ge(R, R, R),
    And(R, R, R),
    Or(R, R, R),
    Not(R, R),
    /// Logical value of the right side of `&&`/`||`.
    Truth(R, R),
    /// `a && ...`: a false left side is the result; continue at `to` and
    /// leave out the `skip` nodes of the right side.
    AndSkip {
        dst: R,
        a: R,
        to: u16,
        skip: u16,
    },
    /// `a || ...`: the same for a true left side.
    OrSkip {
        dst: R,
        a: R,
        to: u16,
        skip: u16,
    },
    Load1 {
        dst: R,
        i: R,
        view: u8,
    },
    Load2 {
        dst: R,
        i: R,
        j: R,
        view: u8,
    },
    /// Loads with subscripts `x + c` / `x - c`, c a small integer literal:
    /// `di`/`dj` (c or -c) are added here instead of by an `Add`/`Sub` op.
    /// It is the same IEEE addition (`x - c` is `x + -c` bit for bit), and
    /// adding 0 changes no subscript the test accepts.
    Load1At {
        dst: R,
        i: R,
        view: u8,
        di: i8,
    },
    Load2At {
        dst: R,
        i: R,
        j: R,
        view: u8,
        di: i8,
        dj: i8,
    },
    /// Element offset of an indexed store (the last op of its program).
    Offset1 {
        i: R,
        view: u8,
        di: i8,
    },
    Offset2 {
        i: R,
        j: R,
        view: u8,
        di: i8,
        dj: i8,
    },
    Abs(R, R),
    Sqrt(R, R),
    Min(R, R, R),
    Max(R, R, R),
    Call1(Builtin, R, R),
    Call2(Builtin, R, R, R),
}
/// Class of a flat result. Only a bare slot read has a class the code alone
/// does not decide.
#[derive(Clone, Copy)]
enum Class {
    Double,
    Logical,
    Slot(usize),
}
struct Prog {
    ops: Box<[X]>,
    /// (slot, tag bit): what the registers read straight from slots must hold.
    need: Box<[(u32, u8)]>,
    /// Slots of the matrices the load and store ops index, by view number.
    views: Box<[u32]>,
    out: R,
    class: Class,
    /// Nodes of the whole tree (short-circuit skips are taken off at run time).
    nodes: usize,
}
/// Dimensions and data of one matrix slot, read once per program run.
#[derive(Clone, Copy)]
struct View<'a> {
    data: &'a [f64],
    rows: usize,
    rows_f: f64,
    cols_f: f64,
    len_f: f64,
}
impl<'a> View<'a> {
    const NONE: View<'static> = View {
        data: &[],
        rows: 0,
        rows_f: 0.,
        cols_f: 0.,
        len_f: 0.,
    };
    fn of(m: &'a Matrix) -> Self {
        let (rows, cols) = (m.rows(), m.cols());
        View {
            data: m.data(),
            rows,
            rows_f: rows as f64,
            cols_f: cols as f64,
            len_f: (rows * cols) as f64,
        }
    }
}
/// Zero-based subscript: the test `State::offset` makes
/// (`x >= 1. && x <= bound && x.fract() == 0.`) without the `trunc` call.
/// In that range the conversion truncates exactly, so equality after the
/// round trip is the integer test.
#[inline(always)]
fn subscript(x: f64, bound: f64) -> Option<usize> {
    if x >= 1. && x <= bound {
        let k = x as i64;
        if k as f64 == x {
            return Some((k - 1) as usize);
        }
    }
    None
}
#[inline(always)]
fn flag(b: bool) -> f64 {
    f64::from(u8::from(b))
}
/// Debug builds check every flat result against the tree evaluator.
const CROSS_CHECK: bool = cfg!(debug_assertions);
/// Runs a flat program. Some((nodes skipped by short circuits, store offset)),
/// or None when a guard fires (only temporaries were written).
#[inline(never)]
fn run_flat(ops: &[X], regs: &mut [f64], views: &[View<'_>]) -> Option<(usize, usize)> {
    let (mut pc, mut skipped, mut offset) = (0, 0, 0);
    while let Some(&op) = ops.get(pc) {
        pc += 1;
        match op {
            X::Add(d, a, b) => regs[d as usize] = regs[a as usize] + regs[b as usize],
            X::Sub(d, a, b) => regs[d as usize] = regs[a as usize] - regs[b as usize],
            X::Mul(d, a, b) => regs[d as usize] = regs[a as usize] * regs[b as usize],
            X::Div(d, a, b) => regs[d as usize] = regs[a as usize] / regs[b as usize],
            X::Pow(d, a, b) => {
                let (a, b) = (regs[a as usize], regs[b as usize]);
                if super::complex_math::real_power_is_complex(a, b) {
                    return None;
                }
                regs[d as usize] = a.powf(b);
            }
            X::Neg(d, a) => regs[d as usize] = -regs[a as usize],
            X::Eq(d, a, b) => regs[d as usize] = flag(regs[a as usize] == regs[b as usize]),
            X::Ne(d, a, b) => regs[d as usize] = flag(regs[a as usize] != regs[b as usize]),
            X::Lt(d, a, b) => regs[d as usize] = flag(regs[a as usize] < regs[b as usize]),
            X::Le(d, a, b) => regs[d as usize] = flag(regs[a as usize] <= regs[b as usize]),
            X::Gt(d, a, b) => regs[d as usize] = flag(regs[a as usize] > regs[b as usize]),
            X::Ge(d, a, b) => regs[d as usize] = flag(regs[a as usize] >= regs[b as usize]),
            X::And(d, a, b) => {
                let (a, b) = (regs[a as usize], regs[b as usize]);
                if a.is_nan() || b.is_nan() {
                    return None;
                }
                regs[d as usize] = flag((a != 0.) & (b != 0.));
            }
            X::Or(d, a, b) => {
                let (a, b) = (regs[a as usize], regs[b as usize]);
                if a.is_nan() || b.is_nan() {
                    return None;
                }
                regs[d as usize] = flag((a != 0.) | (b != 0.));
            }
            X::Not(d, a) => {
                let a = regs[a as usize];
                if a.is_nan() {
                    return None;
                }
                regs[d as usize] = flag(a == 0.);
            }
            X::Truth(d, a) => {
                let a = regs[a as usize];
                if a.is_nan() {
                    return None;
                }
                regs[d as usize] = flag(a != 0.);
            }
            X::AndSkip { dst, a, to, skip } => {
                let a = regs[a as usize];
                if a.is_nan() {
                    return None;
                }
                if a == 0. {
                    regs[dst as usize] = 0.;
                    skipped += skip as usize;
                    pc = to as usize;
                }
            }
            X::OrSkip { dst, a, to, skip } => {
                let a = regs[a as usize];
                if a.is_nan() {
                    return None;
                }
                if a != 0. {
                    regs[dst as usize] = 1.;
                    skipped += skip as usize;
                    pc = to as usize;
                }
            }
            X::Load1 { dst, i, view } => {
                let v = &views[view as usize];
                let k = subscript(regs[i as usize], v.len_f)?;
                regs[dst as usize] = *v.data.get(k)?;
            }
            X::Load2 { dst, i, j, view } => {
                let v = &views[view as usize];
                let row = subscript(regs[i as usize], v.rows_f)?;
                let col = subscript(regs[j as usize], v.cols_f)?;
                regs[dst as usize] = *v.data.get(col * v.rows + row)?;
            }
            X::Load1At { dst, i, view, di } => {
                let v = &views[view as usize];
                let k = subscript(regs[i as usize] + f64::from(di), v.len_f)?;
                regs[dst as usize] = *v.data.get(k)?;
            }
            X::Load2At {
                dst,
                i,
                j,
                view,
                di,
                dj,
            } => {
                let v = &views[view as usize];
                let row = subscript(regs[i as usize] + f64::from(di), v.rows_f)?;
                let col = subscript(regs[j as usize] + f64::from(dj), v.cols_f)?;
                regs[dst as usize] = *v.data.get(col * v.rows + row)?;
            }
            X::Offset1 { i, view, di } => {
                let v = &views[view as usize];
                offset = subscript(regs[i as usize] + f64::from(di), v.len_f)?;
            }
            X::Offset2 { i, j, view, di, dj } => {
                let v = &views[view as usize];
                let row = subscript(regs[i as usize] + f64::from(di), v.rows_f)?;
                offset = subscript(regs[j as usize] + f64::from(dj), v.cols_f)? * v.rows + row;
            }
            X::Abs(d, a) => regs[d as usize] = builtin(Builtin::Abs, regs[a as usize], 0.)?,
            X::Sqrt(d, a) => regs[d as usize] = builtin(Builtin::Sqrt, regs[a as usize], 0.)?,
            X::Min(d, a, b) => {
                regs[d as usize] = builtin(Builtin::Min, regs[a as usize], regs[b as usize])?;
            }
            X::Max(d, a, b) => {
                regs[d as usize] = builtin(Builtin::Max, regs[a as usize], regs[b as usize])?;
            }
            X::Call1(f, d, a) => regs[d as usize] = builtin(f, regs[a as usize], 0.)?,
            X::Call2(f, d, a, b) => {
                regs[d as usize] = builtin(f, regs[a as usize], regs[b as usize])?;
            }
        }
    }
    Some((skipped, offset))
}
/// The constants of a plan, shared by its programs (one register per bit
/// pattern).
struct Pool {
    slots: usize,
    consts: Vec<f64>,
    index: BTreeMap<u64, R>,
}
/// Lowers the trees of one statement to a flat program.
struct Flat<'a> {
    pool: &'a mut Pool,
    ops: Vec<X>,
    need: Vec<(u32, u8)>,
    views: Vec<u32>,
}
impl<'a> Flat<'a> {
    fn new(pool: &'a mut Pool) -> Self {
        Flat {
            pool,
            ops: Vec::new(),
            need: Vec::new(),
            views: Vec::new(),
        }
    }
    fn temp(base: usize) -> Option<R> {
        (base < TEMPS).then_some(base as R)
    }
    fn slot(k: usize) -> Option<R> {
        R::try_from(TEMPS + k).ok()
    }
    fn constant(&mut self, v: f64) -> Option<R> {
        if let Some(r) = self.pool.index.get(&v.to_bits()) {
            return Some(*r);
        }
        let r = R::try_from(TEMPS + self.pool.slots + self.pool.consts.len()).ok()?;
        self.pool.consts.push(v);
        self.pool.index.insert(v.to_bits(), r);
        Some(r)
    }
    /// The slot must have tag bit `bit` (DOUBLE includes NUM).
    fn need(&mut self, k: usize, bit: u8) -> Option<()> {
        let k = u32::try_from(k).ok()?;
        match self.need.iter_mut().find(|(slot, _)| *slot == k) {
            Some((_, have)) if bit == DOUBLE => *have = DOUBLE,
            Some(_) => (),
            None => self.need.push((k, bit)),
        }
        Some(())
    }
    fn view(&mut self, k: usize) -> Option<u8> {
        let k = u32::try_from(k).ok()?;
        let n = match self.views.iter().position(|slot| *slot == k) {
            Some(n) => n,
            None => {
                self.views.push(k);
                self.views.len() - 1
            }
        };
        u8::try_from(n).ok()
    }
    /// A subscript: (register, constant to add, nodes of the tree). `x + c`
    /// and `x - c` with an integer literal 1..=127 leave the addition to the
    /// load (see `X::Load1At`); any other tree is a double operand.
    fn index(&mut self, e: &E, base: usize) -> Option<(R, i8, usize)> {
        if let E::Binary(op @ (Token::Plus | Token::Minus), x, c) = e
            && let E::Literal(Scalar::Double(c)) = c.as_ref()
            && (1. ..=127.).contains(c)
            && c.fract() == 0.
        {
            let (r, _, nodes) = self.expr(x, base)?;
            let c = *c as i8;
            return Some((r, if op == &Token::Plus { c } else { -c }, nodes + 2));
        }
        let (r, class, nodes) = self.expr(e, base)?;
        self.double(class)?;
        Some((r, 0, nodes))
    }
    /// The subscripts of a load or store: registers, constants, nodes.
    fn indices(&mut self, args: &[E], base: usize) -> Option<([R; 2], [i8; 2], usize)> {
        let (mut at, mut add, mut nodes) = ([0; 2], [0; 2], 0);
        for (n, arg) in args.iter().enumerate() {
            let (r, c, count) = self.index(arg, base + n)?;
            *at.get_mut(n)? = r;
            add[n] = c;
            nodes += count;
        }
        Some((at, add, nodes))
    }
    /// The operand must be of class double (a subscript, a builtin argument,
    /// a stored value). A logical one is a guard every time: no flat form.
    fn double(&mut self, class: Class) -> Option<()> {
        match class {
            Class::Double => Some(()),
            Class::Logical => None,
            Class::Slot(k) => self.need(k, DOUBLE),
        }
    }
    /// (result register, class, nodes of the tree).
    fn expr(&mut self, e: &E, base: usize) -> Option<(R, Class, usize)> {
        Some(match e {
            E::Literal(Scalar::Double(v)) => (self.constant(*v)?, Class::Double, 1),
            E::Literal(Scalar::Logical(b)) => (self.constant(flag(*b))?, Class::Logical, 1),
            E::Slot(k) => {
                self.need(*k, NUM)?;
                (Self::slot(*k)?, Class::Slot(*k), 1)
            }
            E::Load(k, args) => {
                let view = self.view(*k)?;
                let dst = Self::temp(base)?;
                let ([i, j], [di, dj], nodes) = self.indices(args, base)?;
                self.ops.push(match (args.len(), di == 0 && dj == 0) {
                    (1, true) => X::Load1 { dst, i, view },
                    (1, false) => X::Load1At { dst, i, view, di },
                    (2, true) => X::Load2 { dst, i, j, view },
                    (2, false) => X::Load2At {
                        dst,
                        i,
                        j,
                        view,
                        di,
                        dj,
                    },
                    _ => return None,
                });
                (dst, Class::Double, nodes + 1)
            }
            E::Unary(negative, x) => {
                let (r, _, nodes) = self.expr(x, base)?;
                if *negative {
                    let dst = Self::temp(base)?;
                    self.ops.push(X::Neg(dst, r));
                    (dst, Class::Double, nodes + 1)
                } else {
                    (r, Class::Double, nodes + 1)
                }
            }
            E::Not(x) => {
                let (r, _, nodes) = self.expr(x, base)?;
                let dst = Self::temp(base)?;
                self.ops.push(X::Not(dst, r));
                (dst, Class::Logical, nodes + 1)
            }
            E::Binary(op @ (Token::ShortAnd | Token::ShortOr), a, b) => {
                let (left, _, left_nodes) = self.expr(a, base)?;
                let dst = Self::temp(base)?;
                let jump = self.ops.len();
                self.ops.push(X::Truth(dst, left));
                let (right, _, right_nodes) = self.expr(b, base)?;
                self.ops.push(X::Truth(dst, right));
                let (to, skip) = (
                    u16::try_from(self.ops.len()).ok()?,
                    u16::try_from(right_nodes).ok()?,
                );
                let a = left;
                self.ops[jump] = if op == &Token::ShortAnd {
                    X::AndSkip { dst, a, to, skip }
                } else {
                    X::OrSkip { dst, a, to, skip }
                };
                (dst, Class::Logical, left_nodes + right_nodes + 1)
            }
            E::Binary(op, a, b) => {
                let (x, _, left_nodes) = self.expr(a, base)?;
                let (y, _, right_nodes) = self.expr(b, base + 1)?;
                let d = Self::temp(base)?;
                let (op, class) = match op {
                    Token::Plus => (X::Add(d, x, y), Class::Double),
                    Token::Minus => (X::Sub(d, x, y), Class::Double),
                    Token::Star | Token::DotStar => (X::Mul(d, x, y), Class::Double),
                    Token::Slash | Token::DotSlash => (X::Div(d, x, y), Class::Double),
                    Token::Backslash | Token::DotBackslash => (X::Div(d, y, x), Class::Double),
                    Token::Power | Token::DotPower => (X::Pow(d, x, y), Class::Double),
                    Token::Equal => (X::Eq(d, x, y), Class::Logical),
                    Token::NotEqual => (X::Ne(d, x, y), Class::Logical),
                    Token::Less => (X::Lt(d, x, y), Class::Logical),
                    Token::LessEqual => (X::Le(d, x, y), Class::Logical),
                    Token::Greater => (X::Gt(d, x, y), Class::Logical),
                    Token::GreaterEqual => (X::Ge(d, x, y), Class::Logical),
                    Token::And => (X::And(d, x, y), Class::Logical),
                    Token::Or => (X::Or(d, x, y), Class::Logical),
                    _ => return None,
                };
                self.ops.push(op);
                (d, class, left_nodes + right_nodes + 1)
            }
            E::Builtin(f, args) => {
                let d = Self::temp(base)?;
                let (mut at, mut nodes) = ([0; 2], 1);
                for (n, arg) in args.iter().enumerate() {
                    let (r, class, count) = self.expr(arg, base + n)?;
                    self.double(class)?;
                    *at.get_mut(n)? = r;
                    nodes += count;
                }
                let [x, y] = at;
                self.ops.push(match (f, args.len()) {
                    (Builtin::Abs, 1) => X::Abs(d, x),
                    (Builtin::Sqrt, 1) => X::Sqrt(d, x),
                    (Builtin::Min, 2) => X::Min(d, x, y),
                    (Builtin::Max, 2) => X::Max(d, x, y),
                    (_, 1) => X::Call1(*f, d, x),
                    (_, 2) => X::Call2(*f, d, x, y),
                    _ => return None,
                });
                (d, Class::Double, nodes)
            }
        })
    }
    fn finish(self, out: R, class: Class, nodes: usize) -> Prog {
        Prog {
            ops: self.ops.into(),
            need: self.need.into(),
            views: self.views.into(),
            out,
            class,
            nodes,
        }
    }
    /// The value of `e` (an assignment's right side, a condition, a range bound).
    fn value(pool: &'a mut Pool, e: &E) -> Option<Prog> {
        let mut flat = Self::new(pool);
        let (out, class, nodes) = flat.expr(e, 0)?;
        Some(flat.finish(out, class, nodes))
    }
    /// `slot(args) = e`: the value, then the offset in the tree's order.
    fn store(pool: &'a mut Pool, k: usize, args: &[E], e: &E) -> Option<Prog> {
        let mut flat = Self::new(pool);
        let (out, class, mut nodes) = flat.expr(e, 0)?;
        flat.double(class)?;
        let view = flat.view(k)?;
        let ([i, j], [di, dj], count) = flat.indices(args, 1)?;
        nodes += count;
        flat.ops.push(match args.len() {
            1 => X::Offset1 { i, view, di },
            2 => X::Offset2 { i, j, view, di, dj },
            _ => return None,
        });
        Some(flat.finish(out, Class::Double, nodes))
    }
}

// Built once per loop body; boxing For/Range would add a pointer chase per loop start.
#[allow(clippy::large_enum_variant)]
enum Op<'a> {
    Assign(usize, E),
    AssignMatrix(usize, usize, usize, Vec<E>),
    Store(usize, Vec<E>, E),
    If(Vec<(usize, E, Block<'a>)>, Block<'a>),
    For(usize, Header, Block<'a>),
    While(&'a Expr, E, Block<'a>),
    Break,
    Continue,
    /// A simple evaluation outside the scalar subset: run by the general
    /// evaluator between a flush and a re-validated reload of the slots.
    General(String),
}
/// A tree and its flat program (None: only the tree applies).
type Lowered = (E, Option<Prog>);
#[allow(clippy::large_enum_variant)]
enum Header {
    Range(Lowered, Option<Lowered>, Lowered),
    Value(Lowered),
}
struct Block<'a> {
    ast: &'a [Statement],
    ops: Vec<Op<'a>>,
}
struct Compiler<'a> {
    engine: &'a mut Engine,
    names: BTreeMap<String, usize>,
    writes: BTreeSet<String>,
    calls: BTreeSet<String>,
    reason: Option<String>,
    /// Statements lowered to the scalar subset / to `General`.
    fast: usize,
    general: usize,
    /// Why the first `General` statement left the subset (trace only).
    general_reason: Option<String>,
    /// The failure being returned depends on runtime state (variables,
    /// bindings, shadowing), not on the code alone.
    dynamic: bool,
    /// Some `General` statement left the subset for a runtime reason.
    general_dynamic: bool,
    /// A failure depended on the evaluation depth: never cache the rejection.
    volatile: bool,
    /// Names whose workspace state the compilation read.
    seen: std::cell::RefCell<BTreeSet<String>>,
    /// Constant and builtin names checked for shadowing, with the answer of
    /// `slot_unshadowed` (true: nothing shadows the name).
    shadow_checked: BTreeMap<String, bool>,
}
/// Names that observe or change the caller's names or name resolution. One
/// anywhere in a loop body (outside anonymous function bodies) keeps the whole
/// loop on the general path, as before `General` statements existed.
const NAME_OBSERVERS: &[&str] = &[
    "eval",
    "evalin",
    "evalc",
    "assignin",
    "clear",
    "clearvars",
    "load",
    "global",
    "persistent",
    "exist",
    "who",
    "whos",
    "inputname",
    "cd",
    "addpath",
    "rmpath",
    "path",
    "rehash",
    "import",
    "run",
    "profile",
];
/// The first name-observer call/name in `e`; `var` says which names are
/// variables here (indexing a variable named `path` observes nothing).
fn observer(e: &Expr, var: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    let named = |n: &str| NAME_OBSERVERS.iter().find(|d| **d == n && !var(n)).copied();
    let many = |es: &[Expr]| es.iter().find_map(|x| observer(x, var));
    match e {
        Expr::Name(n) => named(n),
        Expr::FunctionHandle(n) => NAME_OBSERVERS.iter().find(|d| **d == n).copied(),
        Expr::Call(n, args) | Expr::CellContents(n, args) => named(n).or_else(|| many(args)),
        Expr::Unary(_, x)
        | Expr::Not(x)
        | Expr::Transpose(x)
        | Expr::NonConjugateTranspose(x)
        | Expr::Field(x, _) => observer(x, var),
        Expr::Binary(_, a, b) | Expr::DynamicField(a, b) => {
            observer(a, var).or_else(|| observer(b, var))
        }
        Expr::Range(a, b, c) => observer(a, var)
            .or_else(|| b.as_deref().and_then(|b| observer(b, var)))
            .or_else(|| observer(c, var)),
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows.iter().find_map(|r| many(r)),
        Expr::Index(x, args) | Expr::Brace(x, args) | Expr::Apply(x, args) => {
            observer(x, var).or_else(|| many(args))
        }
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::NameValue(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All
        | Expr::Anonymous(_) => None,
    }
}
fn evaluation_observer(
    e: &crate::syntax::Evaluation,
    var: &dyn Fn(&str) -> bool,
) -> Option<&'static str> {
    use crate::syntax::PathStep;
    let many = |es: &[Expr]| es.iter().find_map(|x| observer(x, var));
    observer(&e.expr, var)
        .or_else(|| e.indexed_target.as_ref().and_then(|(_, args)| many(args)))
        .or_else(|| {
            e.path_target.as_ref().and_then(|(_, steps)| {
                steps.iter().find_map(|st| match st {
                    PathStep::Paren(args) | PathStep::Brace(args) => many(args),
                    PathStep::Dynamic(x) => observer(x, var),
                    PathStep::Field(_) => None,
                })
            })
        })
        .or_else(|| {
            e.list_target
                .as_ref()
                .and_then(|l| l.iter().flatten().find_map(|x| observer(x, var)))
        })
}
fn written(body: &[Statement], names: &mut BTreeSet<String>) {
    for s in body {
        match &s.kind {
            StatementKind::Evaluate(e) => {
                for n in e.targets.iter().flatten() {
                    names.insert(n.clone());
                }
                if let Some((n, _)) = &e.indexed_target {
                    names.insert(n.clone());
                }
                if let Some((n, _)) = &e.path_target {
                    names.insert(n.clone());
                }
                for t in e.list_target.iter().flatten().flatten() {
                    if let Expr::Name(n) = t {
                        names.insert(n.clone());
                    }
                }
            }
            StatementKind::For { name, body, .. } => {
                names.insert(name.clone());
                written(body, names);
            }
            StatementKind::While { body, .. } => written(body, names),
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    written(&b.body, names);
                }
                written(otherwise, names);
            }
            _ => (),
        }
    }
}
impl Compiler<'_> {
    fn set_reject(&mut self, why: impl FnOnce() -> String) {
        if trace_enabled() && self.reason.is_none() {
            self.reason = Some(why());
        }
    }
    /// A rejection that depends on runtime state, not only on the code.
    fn set_dynamic_reject(&mut self, why: impl FnOnce() -> String) {
        self.dynamic = true;
        self.set_reject(why);
    }
    fn note(&self, n: &str) {
        let mut seen = self.seen.borrow_mut();
        if !seen.contains(n) {
            seen.insert(n.into());
        }
    }
    /// Only for constant and builtin names: any other name may be a file
    /// in dead code, which a cached rejection must never look up.
    fn unshadowed(&mut self, n: &str) -> bool {
        self.note(n);
        let free = super::user_functions::slot_unshadowed(self.engine, n);
        if !self.shadow_checked.contains_key(n) {
            self.shadow_checked.insert(n.into(), free);
        }
        free
    }
    fn slot(&mut self, name: &str) -> usize {
        self.note(name);
        let next = self.names.len();
        *self.names.entry(name.into()).or_insert(next)
    }
    /// A variable that cannot be a slot (global/persistent binding, complex
    /// or container value now): statements using it run as `General`.
    fn unslotted(&mut self, n: &str) -> bool {
        self.note(n);
        let why = if super::lang_more::slot_bound(self.engine, n) {
            "global-or-persistent"
        } else if self.engine.complex_variables.contains_key(n) {
            "complex"
        } else if let Some(arr) = self.engine.container_variables.get(n) {
            match arr {
                Array::Cell(_) => "cell",
                Array::Struct(_) => "struct-field",
                Array::Handle(_) => "fn-handle",
                Array::Character(_) | Array::Str(_) => "string",
                Array::Typed(_) => "typed-array",
                _ => "container",
            }
        } else {
            return false;
        };
        self.set_dynamic_reject(|| why.into());
        true
    }
    fn variable(&self, n: &str) -> bool {
        self.note(n);
        self.writes.contains(n)
            || self.engine.variables.contains_key(n)
            || self.engine.logical_variables.contains_key(n)
            || self.engine.complex_variables.contains_key(n)
            || self.engine.container_variables.contains_key(n)
    }
    fn expr(&mut self, e: &Expr, depth: usize) -> Option<E> {
        if depth >= 32 || self.engine.evaluation_depth + depth >= 128 {
            if depth < 32 {
                self.volatile = true;
                self.dynamic = true;
            }
            self.set_reject(|| "expr-depth".into());
            return None;
        }
        Some(match e {
            Expr::Number(x) => E::Literal(Scalar::Double(*x)),
            Expr::Name(n) if n == "end" => {
                self.set_reject(|| "end-index".into());
                return None;
            }
            Expr::Name(n) => {
                if self.variable(n) {
                    if self.unslotted(n) {
                        return None;
                    }
                    E::Slot(self.slot(n))
                } else {
                    // The constant names first: any other name is a call or
                    // a script and is not looked up here (as in `Expr::Call`).
                    let value = match n.as_str() {
                        "true" => Scalar::Logical(true),
                        "false" => Scalar::Logical(false),
                        "pi" => Scalar::Double(std::f64::consts::PI),
                        "eps" => Scalar::Double(f64::EPSILON),
                        "Inf" | "inf" => Scalar::Double(f64::INFINITY),
                        "NaN" | "nan" => Scalar::Double(crate::MATLAB_NAN),
                        _ => {
                            self.set_dynamic_reject(|| format!("call:{n}"));
                            return None;
                        }
                    };
                    if !self.unshadowed(n) {
                        self.set_dynamic_reject(|| format!("shadowed:{n}"));
                        return None;
                    }
                    E::Literal(value)
                }
            }
            Expr::Unary(neg, x) => E::Unary(*neg, Box::new(self.expr(x, depth + 1)?)),
            Expr::Not(x) => E::Not(Box::new(self.expr(x, depth + 1)?)),
            Expr::Binary(op, a, b)
                if matches!(
                    op,
                    Token::Plus
                        | Token::Minus
                        | Token::Star
                        | Token::Slash
                        | Token::Power
                        | Token::DotStar
                        | Token::DotSlash
                        | Token::DotPower
                        | Token::Backslash
                        | Token::DotBackslash
                        | Token::And
                        | Token::Or
                        | Token::Equal
                        | Token::NotEqual
                        | Token::Less
                        | Token::LessEqual
                        | Token::Greater
                        | Token::GreaterEqual
                        | Token::ShortAnd
                        | Token::ShortOr
                ) =>
            {
                E::Binary(
                    op.clone(),
                    Box::new(self.expr(a, depth + 1)?),
                    Box::new(self.expr(b, depth + 1)?),
                )
            }
            Expr::Call(n, args) => {
                self.calls.insert(n.clone());
                // Without an entry variable this could be a function call
                // before the first assignment. Do not freeze that binding.
                self.note(n);
                if self.writes.contains(n) && !self.engine.contains_array(n) {
                    self.set_dynamic_reject(|| format!("uninit-call:{n}"));
                    return None;
                }
                if self.variable(n) {
                    if self.unslotted(n) {
                        return None;
                    }
                    if !(1..=2).contains(&args.len()) {
                        self.set_dynamic_reject(|| "index-ndim".into());
                        return None;
                    }
                    let slot = self.slot(n);
                    E::Load(
                        slot,
                        args.iter()
                            .map(|e| self.expr(e, depth + 1))
                            .collect::<Option<_>>()?,
                    )
                } else {
                    let Some(builtin) = Builtin::named(n, args.len()) else {
                        self.set_dynamic_reject(|| format!("call:{n}"));
                        return None;
                    };
                    if self.writes.contains(n) {
                        self.set_dynamic_reject(|| format!("written-call:{n}"));
                        return None;
                    }
                    if !self.unshadowed(n) {
                        self.set_dynamic_reject(|| format!("shadowed:{n}"));
                        return None;
                    }
                    E::Builtin(
                        builtin,
                        args.iter()
                            .map(|e| self.expr(e, depth + 1))
                            .collect::<Option<_>>()?,
                    )
                }
            }
            other => {
                self.set_reject(|| {
                    match other {
                        Expr::All => "colon-index",
                        Expr::Range(..) => "range-expr",
                        Expr::Imaginary(_) => "complex",
                        Expr::String(_) | Expr::DoubleQuoted(_) => "string",
                        Expr::NameValue(_) => "name-value",
                        Expr::Transpose(_) | Expr::NonConjugateTranspose(_) => "transpose",
                        Expr::Matrix(_) => "matrix-literal",
                        Expr::CellLiteral(_) | Expr::CellContents(..) | Expr::Brace(..) => "cell",
                        Expr::Field(..) | Expr::DynamicField(..) => "struct-field",
                        Expr::Index(base, _) => match base.as_ref() {
                            Expr::Field(..) | Expr::DynamicField(..) => "struct-field",
                            Expr::CellContents(..) | Expr::Brace(..) => "cell",
                            _ => "expr-index",
                        },
                        Expr::FunctionHandle(_) | Expr::Anonymous(_) => "fn-handle",
                        Expr::Apply(..) => "apply",
                        Expr::Binary(..) => "binary-op",
                        _ => "expr-other",
                    }
                    .into()
                });
                return None;
            }
        })
    }
    /// A simple evaluation in the scalar subset, or None (reason recorded).
    fn evaluation<'a>(&mut self, e: &crate::syntax::Evaluation) -> Option<Op<'a>> {
        if !e.quiet {
            self.set_reject(|| "echo".into());
            return None;
        }
        if e.cell_content_target {
            self.set_reject(|| "cell".into());
            return None;
        }
        if let Some((_, steps)) = &e.path_target {
            self.set_reject(|| {
                if steps.iter().any(|st| {
                    matches!(
                        st,
                        crate::syntax::PathStep::Field(_) | crate::syntax::PathStep::Dynamic(_)
                    )
                }) {
                    "struct-field"
                } else if steps
                    .iter()
                    .any(|st| matches!(st, crate::syntax::PathStep::Brace(_)))
                {
                    "cell"
                } else {
                    "path-target"
                }
                .into()
            });
            return None;
        }
        if e.list_target.is_some() {
            self.set_reject(|| "multi-output".into());
            return None;
        }
        let target = e
            .indexed_target
            .as_ref()
            .map(|(n, _)| n)
            .or(e.targets.first().and_then(Option::as_ref));
        if target.is_some_and(|n| self.unslotted(n)) {
            return None;
        }
        if e.indexed_target.is_none()
            && let [Some(n)] = e.targets.as_slice()
            && let Expr::Matrix(rows) = &e.expr
        {
            if Engine::validate_workspace_name(n).is_err() {
                self.set_reject(|| "bad-var-name".into());
                return None;
            }
            let r = rows.len();
            let c = rows.first().map_or(0, Vec::len);
            if r == 0
                || c == 0
                || rows.iter().any(|row| row.len() != c)
                || Matrix::checked_len(r, c).is_err()
            {
                self.set_reject(|| "matrix-literal".into());
                return None;
            }
            let mut elems = Vec::with_capacity(r * c);
            for row in rows {
                for el in row {
                    elems.push(self.expr(el, 0)?);
                }
            }
            return Some(Op::AssignMatrix(self.slot(n), r, c, elems));
        }
        let rhs = self.expr(&e.expr, 0)?;
        Some(if let Some((n, args)) = &e.indexed_target {
            if !(1..=2).contains(&args.len()) {
                self.set_reject(|| "index-ndim".into());
                return None;
            }
            if Engine::validate_workspace_name(n).is_err() {
                self.set_reject(|| "bad-var-name".into());
                return None;
            }
            let slot = self.slot(n);
            Op::Store(
                slot,
                args.iter()
                    .map(|e| self.expr(e, 0))
                    .collect::<Option<_>>()?,
                rhs,
            )
        } else if let [Some(n)] = e.targets.as_slice() {
            if Engine::validate_workspace_name(n).is_err() {
                self.set_reject(|| "bad-var-name".into());
                return None;
            }
            Op::Assign(self.slot(n), rhs)
        } else {
            self.set_reject(|| {
                if e.targets.is_empty() {
                    "bare-expr"
                } else if e.targets.len() > 1 {
                    "multi-output"
                } else {
                    "discard-target"
                }
                .into()
            });
            return None;
        })
    }
    fn header(&mut self, e: &Expr) -> Option<Header> {
        Some(if let Expr::Range(a, b, c) = e {
            Header::Range(
                (self.expr(a, 0)?, None),
                b.as_ref()
                    .map(|b| self.expr(b, 0))
                    .transpose_option()?
                    .map(|b| (b, None)),
                (self.expr(c, 0)?, None),
            )
        } else {
            Header::Value((self.expr(e, 0)?, None))
        })
    }
    fn block<'a>(&mut self, ast: &'a [Statement], depth: usize) -> Option<Block<'a>> {
        if depth >= 64 {
            self.set_reject(|| "block-depth".into());
            return None;
        }
        let mut ops = Vec::with_capacity(ast.len());
        for s in ast {
            let op = match &s.kind {
                StatementKind::Evaluate(e) => {
                    let var = |n: &str| self.variable(n);
                    if let Some(n) = evaluation_observer(e, &var) {
                        self.set_dynamic_reject(|| format!("names:{n}"));
                        return None;
                    }
                    // Outside the subset: the statement runs on the general path
                    // (no partial slots or call bindings from the failed attempt).
                    let (names, calls) = (self.names.clone(), self.calls.clone());
                    let reason = self.reason.take();
                    let dynamic = std::mem::take(&mut self.dynamic);
                    let op = self.evaluation(e);
                    let why = std::mem::replace(&mut self.reason, reason);
                    let op_dynamic = std::mem::replace(&mut self.dynamic, dynamic);
                    match op {
                        Some(op) => {
                            self.fast += 1;
                            op
                        }
                        None => {
                            self.names = names;
                            self.calls = calls;
                            self.general += 1;
                            self.general_dynamic |= op_dynamic;
                            let why = why.unwrap_or_else(|| "general".into());
                            if self.general_reason.is_none() {
                                self.general_reason = Some(why.clone());
                            }
                            Op::General(why)
                        }
                    }
                }
                StatementKind::If {
                    branches,
                    otherwise,
                } => {
                    let mut lowered = Vec::new();
                    for b in branches {
                        lowered.push((
                            b.byte,
                            self.expr(&b.condition, 0)?,
                            self.block(&b.body, depth + 1)?,
                        ));
                    }
                    Op::If(lowered, self.block(otherwise, depth + 1)?)
                }
                StatementKind::For { name, values, body } => {
                    if Engine::validate_workspace_name(name).is_err() {
                        self.set_reject(|| "bad-var-name".into());
                        return None;
                    }
                    Op::For(
                        self.slot(name),
                        self.header(values)?,
                        self.block(body, depth + 1)?,
                    )
                }
                StatementKind::While { condition, body } => Op::While(
                    condition,
                    self.expr(condition, 0)?,
                    self.block(body, depth + 1)?,
                ),
                StatementKind::Break => Op::Break,
                StatementKind::Continue => Op::Continue,
                other => {
                    self.set_reject(|| {
                        match other {
                            StatementKind::Return => "return",
                            StatementKind::Switch { .. } => "switch",
                            StatementKind::Try { .. } => "try",
                            StatementKind::Declaration { .. } => "declaration",
                            StatementKind::SerialBlock { .. } => "parfor",
                            StatementKind::Function(_) => "nested-fn",
                            _ => "stmt-other",
                        }
                        .into()
                    });
                    return None;
                }
            };
            ops.push(op);
        }
        Some(Block { ast, ops })
    }
}
trait TransposeOption<T> {
    fn transpose_option(self) -> Option<Option<T>>;
}
impl<T> TransposeOption<T> for Option<Option<T>> {
    fn transpose_option(self) -> Option<Option<T>> {
        match self {
            Some(Some(v)) => Some(Some(v)),
            Some(None) => None,
            None => Some(None),
        }
    }
}

struct State {
    names: Vec<String>,
    /// What each slot holds: 0 (nothing), NUM | DOUBLE (double scalar), NUM
    /// (logical scalar, 0 or 1), MAT (matrix), NUM | DOUBLE | MAT (1x1 matrix).
    tags: Vec<u8>,
    /// Register file of the flat programs: temporaries, the scalar of every
    /// NUM slot (register `TEMPS + slot`), the plan's constants.
    regs: Vec<f64>,
    /// The matrix of every MAT slot.
    mats: Vec<Option<Matrix>>,
    /// Values live in the slots (true) or in the workspace maps (false).
    fast: bool,
    /// Flushed for one statement: re-validate and reload before the next
    /// non-general instruction.
    pending: bool,
    /// General for the rest of this loop run.
    stuck: bool,
    /// Runtime guards in this loop run (see GUARD_LIMIT).
    guards: usize,
    /// Byte of the statement that flushed (trace location).
    at: usize,
}
/// After this many runtime guards in one loop run the loop stays general
/// (no flush/reload thrash on a guard that fires every iteration).
const GUARD_LIMIT: usize = 64;
impl State {
    fn set_double(&mut self, k: usize, v: f64) {
        if self.tags[k] & MAT != 0 {
            self.mats[k] = None;
        }
        self.regs[TEMPS + k] = v;
        self.tags[k] = NUM | DOUBLE;
    }
    fn set_scalar(&mut self, k: usize, v: Scalar) {
        match v {
            Scalar::Double(v) => self.set_double(k, v),
            Scalar::Logical(b) => {
                self.set_double(k, flag(b));
                self.tags[k] = NUM;
            }
        }
    }
    fn set_matrix(&mut self, k: usize, m: Matrix) {
        self.tags[k] = if m.len() == 1 {
            self.regs[TEMPS + k] = m.data()[0];
            NUM | DOUBLE | MAT
        } else {
            MAT
        };
        self.mats[k] = Some(m);
    }
    /// Takes the variable of slot `k` out of the workspace maps.
    fn load(&mut self, engine: &mut Engine, k: usize) {
        if let Some(m) = engine.variables.remove(&self.names[k]) {
            self.set_matrix(k, m);
        } else if let Some(m) = engine.logical_variables.remove(&self.names[k]) {
            self.set_scalar(k, Scalar::Logical(m.data()[0] != 0));
        } else {
            self.mats[k] = None;
            self.tags[k] = 0;
        }
    }
    fn scalar(&self, k: usize) -> std::result::Result<Scalar, GuardReason> {
        match self.tags[k] {
            0 => Err(GuardReason::MissingVar),
            MAT => Err(GuardReason::NonScalar),
            NUM => Ok(Scalar::Logical(self.regs[TEMPS + k] != 0.)),
            _ => Ok(Scalar::Double(self.regs[TEMPS + k])),
        }
    }
    /// Runs a flat program on the register file: Some((nodes, store offset))
    /// with the result in `regs[p.out]`, or None (see `X`): nothing but
    /// temporaries changed and the tree evaluator decides.
    #[inline]
    fn flat(&mut self, p: &Prog) -> Option<(usize, usize)> {
        for &(k, bit) in p.need.iter() {
            if self.tags[k as usize] & bit == 0 {
                return None;
            }
        }
        if p.ops.is_empty() {
            // A bare slot or constant.
            return Some((p.nodes, 0));
        }
        let (skipped, offset) = if p.views.is_empty() {
            run_flat(&p.ops, &mut self.regs, &[])?
        } else {
            let mut few: [View<'_>; 4] = [View::NONE; 4];
            let mut many: Vec<View<'_>>;
            let views = if p.views.len() <= few.len() {
                &mut few[..p.views.len()]
            } else {
                many = vec![View::NONE; p.views.len()];
                &mut many[..]
            };
            for (view, k) in views.iter_mut().zip(p.views.iter()) {
                *view = View::of(self.mats[*k as usize].as_ref()?);
            }
            run_flat(&p.ops, &mut self.regs, views)?
        };
        Some((p.nodes - skipped, offset))
    }
    /// The class of a flat result (`p` just ran).
    fn flat_scalar(&self, p: &Prog) -> Scalar {
        let v = self.regs[p.out as usize];
        match p.class {
            Class::Double => Scalar::Double(v),
            Class::Logical => Scalar::Logical(v != 0.),
            Class::Slot(k) if self.tags[k] & DOUBLE != 0 => Scalar::Double(v),
            Class::Slot(_) => Scalar::Logical(v != 0.),
        }
    }
    /// `e` on the flat program when there is one and it applies, else on the tree.
    fn value(
        &mut self,
        e: &E,
        p: Option<&Prog>,
        nodes: &mut usize,
    ) -> std::result::Result<Scalar, GuardReason> {
        if let Some(p) = p
            && let Some((count, _)) = self.flat(p)
        {
            let v = self.flat_scalar(p);
            if CROSS_CHECK {
                self.cross_check(e, v, count);
            }
            *nodes += count;
            return Ok(v);
        }
        self.eval(e, nodes)
    }
    /// A flat result must be the tree's: same bits, class and node count.
    fn cross_check(&self, e: &E, v: Scalar, count: usize) {
        let mut nodes = 0;
        let same = match (self.eval(e, &mut nodes), v) {
            (Ok(Scalar::Double(a)), Scalar::Double(b)) => a.to_bits() == b.to_bits(),
            (Ok(Scalar::Logical(a)), Scalar::Logical(b)) => a == b,
            _ => false,
        };
        assert!(
            same && nodes == count,
            "slot loop: flat and tree evaluation differ"
        );
    }
    fn eval(&self, e: &E, nodes: &mut usize) -> std::result::Result<Scalar, GuardReason> {
        let v = match e {
            E::Literal(v) => *v,
            E::Slot(k) => self.scalar(*k)?,
            E::Load(k, args) => {
                let offset = self.offset(*k, args, nodes)?;
                match &self.mats[*k] {
                    Some(m) => Scalar::Double(m.data()[offset]),
                    None => Scalar::Double(self.regs[TEMPS + *k]),
                }
            }
            E::Unary(neg, x) => {
                let x = self.eval(x, nodes)?.number();
                Scalar::Double(if *neg { -x } else { x })
            }
            E::Not(x) => {
                Scalar::Logical(!self.eval(x, nodes)?.truth().ok_or(GuardReason::NanTruth)?)
            }
            E::Binary(op @ (Token::ShortAnd | Token::ShortOr), a, b) => {
                let a = self.eval(a, nodes)?.truth().ok_or(GuardReason::NanTruth)?;
                Scalar::Logical(
                    if (op == &Token::ShortAnd && !a) || (op == &Token::ShortOr && a) {
                        a
                    } else {
                        self.eval(b, nodes)?.truth().ok_or(GuardReason::NanTruth)?
                    },
                )
            }
            E::Binary(op, a, b) => {
                let a = self.eval(a, nodes)?;
                let b = self.eval(b, nodes)?;
                if matches!(op, Token::Power | Token::DotPower) {
                    let (a, b) = (a.number(), b.number());
                    if super::complex_math::real_power_is_complex(a, b) {
                        return Err(GuardReason::Complex);
                    }
                    Scalar::Double(a.powf(b))
                } else {
                    scalar_loops::binary(op, a, b).ok_or(GuardReason::BinaryGuard)?
                }
            }
            E::Builtin(f, args) => {
                let mut values = [0.; 2];
                for (v, e) in values.iter_mut().zip(args) {
                    // Logical arguments keep the general kernel's class rules.
                    let Scalar::Double(x) = self.eval(e, nodes)? else {
                        return Err(GuardReason::Builtin(*f));
                    };
                    *v = x;
                }
                Scalar::Double(builtin(*f, values[0], values[1]).ok_or(GuardReason::Builtin(*f))?)
            }
        };
        *nodes += 1;
        Ok(v)
    }
    fn offset(
        &self,
        k: usize,
        args: &[E],
        nodes: &mut usize,
    ) -> std::result::Result<usize, GuardReason> {
        let (rows, cols) = match (&self.mats[k], self.tags[k]) {
            (Some(m), _) => (m.rows(), m.cols()),
            (None, 0) => return Err(GuardReason::MissingVar),
            (None, NUM) => return Err(GuardReason::LogicalTarget),
            (None, _) => (1, 1),
        };
        let mut index = |e: &E, bound: usize| -> std::result::Result<usize, GuardReason> {
            let Scalar::Double(x) = self.eval(e, nodes)? else {
                return Err(GuardReason::LogicalIndex);
            };
            if x >= 1. && x <= bound as f64 && x.fract() == 0. {
                Ok(x as usize - 1)
            } else {
                Err(GuardReason::OutOfBounds)
            }
        };
        match args {
            [i] => index(i, rows * cols),
            [i, j] => {
                let i = index(i, rows)?;
                Ok(index(j, cols)? * rows + i)
            }
            _ => Err(GuardReason::OutOfBounds),
        }
    }
    fn flush(&mut self, engine: &mut Engine) {
        for (k, n) in self.names.iter().enumerate() {
            let x = self.regs[TEMPS + k];
            match (self.mats[k].take(), std::mem::replace(&mut self.tags[k], 0)) {
                (Some(m), _) => {
                    engine.variables.insert(n.clone(), m);
                }
                (None, 0) => (),
                (None, NUM) => {
                    engine.variables.remove(n);
                    engine
                        .logical_variables
                        .insert(n.clone(), LogicalMatrix::scalar(x != 0.));
                }
                (None, _) => {
                    engine.logical_variables.remove(n);
                    engine.variables.insert(n.clone(), Matrix::scalar(x));
                }
            }
        }
    }
    /// Moves every slot to the workspace maps so the general evaluator sees
    /// the loop's current values; the slots are taken back (re-validated)
    /// before the next slot-form instruction unless the run is stuck.
    fn suspend(&mut self, engine: &mut Engine, at: usize) {
        self.flush(engine);
        self.fast = false;
        self.pending = !self.stuck;
        self.at = at;
        // A flushed loop is like no slot loop: callees may use their own.
        engine.slot_loop_active = false;
    }
    /// A runtime guard: the current instruction runs on the general path.
    fn fallback(&mut self, engine: &mut Engine, at: usize, reason: GuardReason) {
        if self.fast {
            if trace_enabled() {
                record_trace(engine, TraceKind::Guard, at, reason.format());
            }
            self.guards += 1;
            if self.guards >= GUARD_LIMIT {
                self.stuck = true;
            }
            self.suspend(engine, at);
        }
    }
    /// Re-enters the slot form after a flushed statement: every slot name must
    /// still be slot-shaped (real double 2-D or logical scalar, not global or
    /// persistent), every binding and every constant/builtin name the plan
    /// was compiled against unchanged (the statement or a callee may have
    /// changed the path, the folder or the lookup caches), the workspace
    /// still within the bounds `prepare` reserves (`column`: the largest
    /// column of the running `for` headers) and the loop still eligible.
    /// Otherwise general for the rest of this run.
    fn resume(&mut self, engine: &mut Engine, plan: &Plan, column: usize) {
        let changed = eligible_check(engine)
            .err()
            .map(str::to_string)
            .or_else(|| {
                self.names
                    .iter()
                    .find(|n| {
                        super::lang_more::slot_bound(engine, n)
                            || engine.complex_variables.contains_key(*n)
                            || engine.container_variables.contains_key(*n)
                            || match (engine.variables.get(*n), engine.logical_variables.get(*n)) {
                                (Some(m), None) => m.is_nd(),
                                (None, Some(m)) => m.len() != 1 || m.is_nd(),
                                (None, None) => false,
                                (Some(_), Some(_)) => true,
                            }
                    })
                    .map(|n| format!("resume-class:{n}"))
            })
            .or_else(|| {
                plan.bindings
                    .iter()
                    .find(|(n, present)| engine.contains_array(n) != *present)
                    .map(|(n, _)| format!("resume-binding:{n}"))
            })
            .or_else(|| {
                reserve_check(
                    engine,
                    self.names.iter(),
                    column.max(plan.max_literal_bytes),
                )
                .err()
                .map(|reason| format!("resume-{reason}"))
            })
            .or_else(|| {
                // The resolver the general path asks before every call and
                // name: its lookups are cached and read again after the path,
                // the folder or the caches changed. (`slot_unshadowed` reads
                // the files of every path folder each time: too slow here.)
                plan.constants
                    .iter()
                    .find(|n| !matches!(engine.resolve_function(n), Ok(None)))
                    .map(|n| format!("resume-shadowed:{n}"))
            });
        if let Some(reason) = changed {
            self.stuck = true;
            if trace_enabled() {
                record_trace(engine, TraceKind::Guard, self.at, reason);
            }
            return;
        }
        for k in 0..self.names.len() {
            self.load(engine, k);
        }
        self.fast = true;
        engine.slot_loop_active = true;
    }
    fn values(
        &mut self,
        engine: &Engine,
        h: &Header,
        nodes: &mut usize,
    ) -> std::result::Result<IterationValues, GuardReason> {
        match h {
            Header::Range(a, b, c) => {
                let first = scalar_loops::value(self.value(&a.0, a.1.as_ref(), nodes)?);
                let last = scalar_loops::value(self.value(&c.0, c.1.as_ref(), nodes)?);
                let step = match b {
                    Some(b) => Some(scalar_loops::value(self.value(
                        &b.0,
                        b.1.as_ref(),
                        nodes,
                    )?)),
                    None => None,
                };
                let (start, step, count, character) = engine
                    .range_scalars(first, step, last)
                    .map_err(|_| GuardReason::RangeGuard)?;
                Ok(IterationValues::Range {
                    start,
                    step,
                    count,
                    character,
                })
            }
            Header::Value((E::Slot(k), _)) => match &self.mats[*k] {
                Some(m) => {
                    *nodes += m.len();
                    Ok(IterationValues::Array(
                        Array::Numeric(m.clone())
                            .without_coordinate_facts(&engine.cancel)
                            .map_err(|_| GuardReason::IterValueGuard)?,
                    ))
                }
                None => Err(GuardReason::IterValueGuard),
            },
            Header::Value((e, p)) => {
                let Scalar::Double(value) = self.value(e, p.as_ref(), nodes)? else {
                    return Err(GuardReason::IterValueGuard);
                };
                Ok(IterationValues::Array(Array::Numeric(Matrix::scalar(
                    value,
                ))))
            }
        }
    }
}

// Each instruction owns only the AST expression/evaluation it dispatches. There
// are no borrowed source pointers in a plan, and no recursive AST continuation.
enum Code {
    Enter,
    Step(usize),
    /// A slot-form statement (its own step: no `Step` before it).
    Evaluate(usize, crate::syntax::Evaluation, Fast),
    /// Always the general evaluator; the slots are flushed around it.
    General {
        ast: crate::syntax::Evaluation,
        reason: String,
    },
    Condition {
        at: usize,
        ast: Expr,
        fast: Lowered,
        /// `&`, `|` or `~` at the top: the general path's own short-circuit rules.
        specialized: bool,
        no: usize,
        keyword: &'static str,
    },
    Init {
        at: usize,
        ast: Expr,
        fast: Header,
        slot: usize,
        next: usize,
        end: usize,
    },
    Next {
        at: usize,
        slot: usize,
        end: usize,
    },
    ExitFor,
    Jump(usize),
}
enum Fast {
    Assign(usize, Lowered),
    AssignMatrix(usize, usize, usize, Vec<Lowered>),
    /// The program gives the value and the element offset.
    Store(usize, Vec<E>, Lowered),
}
struct Instruction {
    depth: usize,
    code: Code,
}
pub(super) struct Plan {
    names: BTreeMap<String, usize>,
    // Recheck only bindings that influenced compilation on each entry. Written
    // names are slots even before their first assignment.
    bindings: Vec<(String, bool)>,
    constants: Vec<String>,
    code: Vec<Instruction>,
    root_slot: Option<usize>,
    /// Constant registers of the flat programs (after the slot registers).
    pool: Vec<f64>,
    /// Largest matrix literal (in bytes) assigned by `Fast::AssignMatrix` in this plan.
    max_literal_bytes: usize,
}
/// A rejected loop: not compiled again while `check` (the workspace state of
/// every name the compilation read; None when only the code decided) holds.
pub(super) struct Rejection {
    reason: String,
    check: Option<Vec<(String, NameState)>>,
}
#[derive(PartialEq)]
struct NameState {
    double: bool,
    logical: bool,
    complex: bool,
    container: Option<std::mem::Discriminant<Array>>,
    bound: bool,
    shadow: Shadow,
}
/// What the shadowing check of a constant or builtin name found.
#[derive(Clone, Copy, PartialEq)]
enum Shadow {
    /// Not checked, or a variable now.
    Unchecked,
    /// `slot_unshadowed` found a function or a file of this name. Checked
    /// again the same read-only way: the resolver would read and parse that
    /// file, which may be dead code (the general path never loads it then).
    Shadowed,
    /// `slot_unshadowed` found nothing. Checked again with the resolver's
    /// cached lookup, as `resume` does; the value is whether it finds no
    /// function.
    Free(bool),
}
impl NameState {
    /// `checked`: how the compilation saw the name (the value in `Free` is
    /// not read).
    fn of(engine: &mut Engine, n: &str, checked: Shadow) -> Self {
        let shadow = match checked {
            _ if engine.contains_array(n) => Shadow::Unchecked,
            Shadow::Unchecked => Shadow::Unchecked,
            Shadow::Shadowed if !super::user_functions::slot_unshadowed(engine, n) => {
                Shadow::Shadowed
            }
            Shadow::Shadowed => Shadow::Free(true),
            Shadow::Free(_) => Shadow::Free(matches!(engine.resolve_function(n), Ok(None))),
        };
        Self {
            double: engine.variables.contains_key(n),
            logical: engine.logical_variables.contains_key(n),
            complex: engine.complex_variables.contains_key(n),
            container: engine
                .container_variables
                .get(n)
                .map(std::mem::discriminant),
            bound: super::lang_more::slot_bound(engine, n),
            shadow,
        }
    }
}
#[derive(Clone)]
enum Entry {
    Plan(Arc<Plan>),
    Reject(Arc<Rejection>),
}
/// Key: (body address, loop byte, is `for`). Empty bodies are never cached
/// (every empty slice has the same dangling address).
type Key = (usize, usize, bool);
#[derive(Default)]
pub(super) struct Cache {
    entries: BTreeMap<Key, (Option<Weak<super::user_functions::Program>>, Entry)>,
    locations: BTreeMap<(usize, usize), String>,
    /// Loop compilations (cache misses) in this engine.
    compiles: usize,
}
/// Slot-loop compilations so far in `engine` (test hook).
#[doc(hidden)]
pub fn compile_count(engine: &Engine) -> usize {
    engine.slot_plans.compiles
}
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl Cache {
    pub(super) fn clear_sourceless(&mut self) {
        self.entries.retain(|_, (owner, _)| owner.is_some());
        self.locations.retain(|(owner, _), _| *owner != 0);
    }
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.locations.clear();
    }
}
struct Builder {
    code: Vec<Instruction>,
    pool: Pool,
}
impl Builder {
    fn lowered(&mut self, e: E) -> Lowered {
        let p = Flat::value(&mut self.pool, &e);
        (e, p)
    }
    fn condition(&mut self, at: usize, ast: &Expr, e: E, keyword: &'static str) -> Code {
        Code::Condition {
            at,
            specialized: matches!(ast, Expr::Binary(Token::And | Token::Or, ..) | Expr::Not(_)),
            ast: ast.clone(),
            fast: self.lowered(e),
            no: 0,
            keyword,
        }
    }
    fn push(&mut self, depth: usize, code: Code) -> usize {
        let pc = self.code.len();
        self.code.push(Instruction { depth, code });
        pc
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.code[at].code {
            Code::Jump(n) => *n = target,
            Code::Condition { no, .. } => *no = target,
            Code::Next { end, .. } => *end = target,
            Code::Init { end, .. } => *end = target,
            _ => unreachable!(),
        }
    }
    fn block(&mut self, b: Block<'_>, depth: usize, breaks: &mut Vec<usize>, again: usize) {
        if !b.ops.is_empty() {
            self.push(depth, Code::Enter);
        }
        for (op, ast) in b.ops.into_iter().zip(b.ast) {
            let at = ast.span.start;
            if !matches!(op, Op::Assign(..) | Op::AssignMatrix(..) | Op::Store(..)) {
                self.push(depth, Code::Step(at));
            }
            match op {
                Op::Assign(k, e) => {
                    let StatementKind::Evaluate(ast) = &ast.kind else {
                        unreachable!()
                    };
                    let fast = Fast::Assign(k, self.lowered(e));
                    self.push(depth, Code::Evaluate(at, ast.clone(), fast));
                }
                Op::AssignMatrix(k, r, c, elems) => {
                    let StatementKind::Evaluate(ast) = &ast.kind else {
                        unreachable!()
                    };
                    let lowered = elems.into_iter().map(|e| self.lowered(e)).collect();
                    let fast = Fast::AssignMatrix(k, r, c, lowered);
                    self.push(depth, Code::Evaluate(at, ast.clone(), fast));
                }
                Op::Store(k, args, e) => {
                    let StatementKind::Evaluate(ast) = &ast.kind else {
                        unreachable!()
                    };
                    let p = Flat::store(&mut self.pool, k, &args, &e);
                    let fast = Fast::Store(k, args, (e, p));
                    self.push(depth, Code::Evaluate(at, ast.clone(), fast));
                }
                Op::If(branches, otherwise) => {
                    let StatementKind::If {
                        branches: ast_branches,
                        ..
                    } = &ast.kind
                    else {
                        unreachable!()
                    };
                    let mut exits = Vec::new();
                    for ((at, e, b), ast_branch) in branches.into_iter().zip(ast_branches) {
                        let test = self.condition(at, &ast_branch.condition, e, "if");
                        let test = self.push(depth, test);
                        self.block(b, depth + 1, breaks, again);
                        exits.push(self.push(depth, Code::Jump(0)));
                        self.patch(test, self.code.len());
                    }
                    self.block(otherwise, depth + 1, breaks, again);
                    for exit in exits {
                        self.patch(exit, self.code.len());
                    }
                }
                Op::For(slot, h, b) => {
                    let StatementKind::For { values, .. } = &ast.kind else {
                        unreachable!()
                    };
                    let h = match h {
                        Header::Range(a, b, c) => Header::Range(
                            self.lowered(a.0),
                            b.map(|b| self.lowered(b.0)),
                            self.lowered(c.0),
                        ),
                        // A bare slot is a matrix to iterate, not a scalar.
                        Header::Value((e @ E::Slot(_), _)) => Header::Value((e, None)),
                        Header::Value((e, _)) => Header::Value(self.lowered(e)),
                    };
                    let init = self.push(
                        depth,
                        Code::Init {
                            at,
                            ast: values.clone(),
                            fast: h,
                            slot,
                            next: self.code.len() + 1,
                            end: 0,
                        },
                    );
                    let next = self.push(depth, Code::Next { at, slot, end: 0 });
                    let mut nested = Vec::new();
                    self.block(b, depth + 1, &mut nested, next);
                    self.push(depth, Code::Jump(next));
                    let exit = self.push(depth, Code::ExitFor);
                    self.patch(next, exit);
                    self.patch(init, exit);
                    for jump in nested {
                        self.patch(jump, exit);
                    }
                }
                Op::While(ast, e, b) => {
                    let test = self.condition(at, ast, e, "while");
                    let test = self.push(depth, test);
                    let mut nested = Vec::new();
                    self.block(b, depth + 1, &mut nested, test);
                    self.push(depth, Code::Jump(test));
                    let end = self.code.len();
                    self.patch(test, end);
                    for jump in nested {
                        self.patch(jump, end);
                    }
                }
                Op::General(reason) => {
                    let StatementKind::Evaluate(ast) = &ast.kind else {
                        unreachable!()
                    };
                    self.push(
                        depth,
                        Code::General {
                            ast: ast.clone(),
                            reason,
                        },
                    );
                }
                Op::Break => {
                    breaks.push(self.push(depth, Code::Jump(0)));
                }
                Op::Continue => {
                    self.push(depth, Code::Jump(again));
                }
            }
        }
    }
}
/// The instruction at `pc` starts a `General` statement: stay flushed.
fn general_next(code: &[Instruction], pc: usize) -> bool {
    match &code[pc].code {
        Code::General { .. } => true,
        Code::Step(_) => matches!(
            code.get(pc + 1).map(|i| &i.code),
            Some(Code::General { .. })
        ),
        _ => false,
    }
}
struct Frame {
    values: IterationValues,
    i: usize,
    retained: usize,
}
impl State {
    fn evaluate(
        &mut self,
        engine: &mut Engine,
        ast: &crate::syntax::Evaluation,
        fast: &Fast,
        at: usize,
        out: &mut Execution,
    ) -> Result<()> {
        if self.fast {
            let mut nodes = 0;
            let guard = match fast {
                Fast::Assign(k, (e, p)) => match self.value(e, p.as_ref(), &mut nodes) {
                    Ok(v) => {
                        engine.check_cancel()?;
                        engine.charge(nodes)?;
                        self.set_scalar(*k, v);
                        return Ok(());
                    }
                    Err(reason) => reason,
                },
                Fast::AssignMatrix(k, r, c, elems) => {
                    let mut data = vec![0.0; r * c];
                    let mut err = None;
                    for (idx, (e, p)) in elems.iter().enumerate() {
                        match self.value(e, p.as_ref(), &mut nodes) {
                            Ok(Scalar::Double(v)) => {
                                data[(idx % *c) * *r + (idx / *c)] = v;
                            }
                            Ok(Scalar::Logical(_)) => {
                                err = Some(GuardReason::LogicalStore);
                                break;
                            }
                            Err(reason) => {
                                err = Some(reason);
                                break;
                            }
                        }
                    }
                    match err {
                        None => {
                            engine.check_cancel()?;
                            engine.charge(nodes.saturating_add(*r * *c))?;
                            if *r == 1 && *c == 1 {
                                self.set_double(*k, data[0]);
                            } else {
                                self.set_matrix(*k, Matrix::from_column_vec(*r, *c, data)?);
                            }
                            return Ok(());
                        }
                        Some(reason) => reason,
                    }
                }
                Fast::Store(k, args, (e, p)) => {
                    let flat = match p {
                        Some(p) => self.flat(p).map(|(count, offset)| {
                            let v = self.regs[p.out as usize];
                            if CROSS_CHECK {
                                let mut tree = 0;
                                let value = self.eval(e, &mut tree);
                                let place = self.offset(*k, args, &mut tree).ok();
                                assert!(
                                    matches!(value, Ok(Scalar::Double(x)) if x.to_bits() == v.to_bits())
                                        && place == Some(offset)
                                        && tree == count,
                                    "slot loop: flat and tree store differ"
                                );
                            }
                            nodes = count;
                            (v, offset)
                        }),
                        None => None,
                    };
                    let guarded = match flat {
                        Some(found) => Ok(found),
                        None => (|| {
                            let Scalar::Double(v) = self.eval(e, &mut nodes)? else {
                                return Err(GuardReason::LogicalStore);
                            };
                            Ok((v, self.offset(*k, args, &mut nodes)?))
                        })(),
                    };
                    match guarded {
                        Ok((v, offset)) => {
                            let Some(m) = &mut self.mats[*k] else {
                                // `x(1) = v` on a scalar slot.
                                engine.check_cancel()?;
                                engine.charge(nodes)?;
                                engine.charge(1)?;
                                engine.check_cancel()?;
                                self.set_double(*k, v);
                                #[cfg(test)]
                                scalar_loops::FAST_STORES.set(scalar_loops::FAST_STORES.get() + 1);
                                return Ok(());
                            };
                            // One uniqueness test per store: charge as for an
                            // owned matrix, then let the write decide. Shared
                            // storage takes the charge back (the general
                            // store charges its own) whatever it returned.
                            let len = m.len();
                            let charged = engine.evaluated_elements;
                            let budget = (|| {
                                engine.check_cancel()?;
                                engine.charge(nodes)?;
                                engine.charge(len)?;
                                engine.check_cancel()
                            })();
                            let stored = match &budget {
                                Ok(()) => m.write_unique(&[(offset, v)]),
                                Err(_) => m.owns_storage(),
                            };
                            if !stored {
                                engine.evaluated_elements = charged;
                                return self.shared_store(engine, ast, at, out);
                            }
                            budget?;
                            if len == 1 {
                                self.regs[TEMPS + *k] = v;
                            }
                            #[cfg(test)]
                            scalar_loops::FAST_STORES.set(scalar_loops::FAST_STORES.get() + 1);
                            return Ok(());
                        }
                        Err(reason) => reason,
                    }
                }
            };
            self.fallback(engine, at, guard);
        }
        engine.execute_evaluate_statement(ast, out)
    }
    /// A valid real element store into a matrix whose storage is shared (for
    /// example `b = a;` before the loop). The general assignment kernel makes
    /// the one budgeted, cancellable copy (same limits and error texts, the
    /// source stays unchanged) and writes the element; the slots then resume,
    /// so later stores write the now-owned copy in place.
    fn shared_store(
        &mut self,
        engine: &mut Engine,
        ast: &crate::syntax::Evaluation,
        at: usize,
        out: &mut Execution,
    ) -> Result<()> {
        self.suspend(engine, at);
        engine.execute_evaluate_statement(ast, out)
    }
    #[allow(clippy::too_many_arguments)]
    fn condition(
        &mut self,
        engine: &mut Engine,
        ast: &Expr,
        (e, p): &Lowered,
        specialized: bool,
        at: usize,
        keyword: &str,
        out: &mut Execution,
    ) -> Result<bool> {
        if self.fast {
            let mut nodes = 0;
            if specialized {
                self.fallback(engine, at, GuardReason::CondLogicalOp);
            } else {
                match self.value(e, p.as_ref(), &mut nodes) {
                    Ok(v) => {
                        engine.charge(nodes)?;
                        return Ok(v.number() != 0.);
                    }
                    Err(reason) => self.fallback(engine, at, reason),
                }
            }
        }
        let value = engine.condition_value(ast, keyword, out)?;
        engine.truth(&value)
    }
    fn put(
        &mut self,
        engine: &mut Engine,
        k: usize,
        value: Value,
        at: usize,
        out: &mut Execution,
    ) -> Result<()> {
        engine.check_cancel()?;
        if self.fast {
            match value {
                Value::Matrix(m) if !m.is_nd() => {
                    self.set_matrix(k, m);
                    return Ok(());
                }
                Value::Logical(m) if m.len() == 1 && !m.is_nd() => {
                    self.set_scalar(k, Scalar::Logical(m.data()[0] != 0));
                    return Ok(());
                }
                v => {
                    let reason = match &v {
                        Value::Matrix(_) => GuardReason::NdArray,
                        Value::Logical(_) => GuardReason::LogicalArray,
                        Value::Complex(_) => GuardReason::Complex,
                        _ => GuardReason::NonNumericIter,
                    };
                    self.fallback(engine, at, reason);
                    return engine.assign_workspace_array(
                        &self.names[k],
                        v.array(&engine.cancel)?,
                        true,
                        out,
                    );
                }
            }
        }
        engine.assign_workspace_array(&self.names[k], value.array(&engine.cancel)?, true, out)
    }
    fn execute(
        &mut self,
        engine: &mut Engine,
        plan: &Plan,
        root: Option<&IterationValues>,
        at: usize,
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<()> {
        // Root input is borrowed (already evaluated and charged by the AST).
        // Nested snapshots own their inputs and are charged until ExitFor.
        let mut frames: Vec<Frame> = Vec::new();
        let mut root_i = 0;
        let original_depth = engine.statement_depth;
        let original_loop_bytes = engine.loop_bytes;
        let result = (|| {
            if let (Some(k), Some(values)) = (plan.root_slot, root)
                && values.count() == 0
            {
                self.put(engine, k, values.empty(engine)?, at, out)?;
            }
            let mut pc = 0;
            while pc < plan.code.len() {
                if self.pending && !general_next(&plan.code, pc) {
                    self.pending = false;
                    let column = frames
                        .iter()
                        .map(|frame| column_bytes(Some(&frame.values)))
                        .fold(column_bytes(root), usize::max);
                    self.resume(engine, plan, column);
                }
                let instruction = &plan.code[pc];
                engine.statement_depth = original_depth + instruction.depth;
                match &instruction.code {
                    Code::Enter => {
                        if engine.statement_depth > 128 {
                            return Err(
                                "Combined block/function execution exceeds 128 levels".into()
                            );
                        }
                    }
                    Code::Step(at) => {
                        engine.control_step(*at, byte)?;
                        engine.lng_statement_start();
                    }
                    Code::Evaluate(at, ast, fast) => {
                        engine.control_step(*at, byte)?;
                        engine.lng_statement_start();
                        self.evaluate(engine, ast, fast, *byte, out)?;
                    }
                    Code::General { ast, reason } => {
                        if trace_enabled() {
                            record_trace(engine, TraceKind::General, *byte, reason.clone());
                        }
                        if self.fast {
                            self.suspend(engine, *byte);
                        }
                        engine.execute_evaluate_statement(ast, out)?;
                    }
                    Code::Condition {
                        at,
                        ast,
                        fast,
                        specialized,
                        no,
                        keyword,
                    } => {
                        engine.control_step(*at, byte)?;
                        if !self.condition(engine, ast, fast, *specialized, *at, keyword, out)? {
                            pc = *no;
                            continue;
                        }
                    }
                    Code::Init {
                        at,
                        ast,
                        fast,
                        slot,
                        next,
                        end,
                    } => {
                        let mut nodes = 0;
                        let values = if self.fast {
                            match self.values(engine, fast, &mut nodes) {
                                Ok(values) => {
                                    engine.charge(nodes)?;
                                    if matches!(fast, Header::Range(..)) {
                                        engine.charge(values.count())?;
                                    }
                                    values
                                }
                                Err(reason) => {
                                    self.fallback(engine, *at, reason);
                                    super::control_flow::iteration_values(engine, ast, out)?
                                }
                            }
                        } else {
                            super::control_flow::iteration_values(engine, ast, out)?
                        };
                        let retained = values.bytes();
                        if let Some(max) = engine.limits.loop_bytes
                            && engine.loop_bytes.saturating_add(retained) > max
                        {
                            return Err(super::limits::loop_bytes_error(max));
                        }
                        engine.loop_bytes += retained;
                        if values.count() == 0 {
                            self.put(engine, *slot, values.empty(engine)?, *at, out)?;
                        }
                        let empty = values.count() == 0;
                        frames.push(Frame {
                            values,
                            i: 0,
                            retained,
                        });
                        pc = if empty { *end } else { *next };
                        continue;
                    }
                    Code::Next { at, slot, end } => {
                        let (values, i) = if pc == 0 {
                            (root.expect("root for"), &mut root_i)
                        } else {
                            let frame = frames.last_mut().expect("for frame");
                            (&frame.values, &mut frame.i)
                        };
                        if *i == values.count() {
                            pc = *end;
                            continue;
                        }
                        engine.control_step(*at, byte)?;
                        // Ranges keep their counter independently of the slot.
                        let range = match values {
                            IterationValues::Range {
                                start,
                                step,
                                character: false,
                                ..
                            } => Some(start + step * *i as f64),
                            _ => None,
                        };
                        if self.fast
                            && let Some(value) = range
                        {
                            self.set_double(*slot, value);
                        } else if let Some(value) = range
                            && engine
                                .variables
                                .get_mut(&self.names[*slot])
                                .is_some_and(|m| m.len() == 1 && m.write_unique(&[(0, value)]))
                        {
                            // Outside the slot form (flushed or stuck): reuse an
                            // exclusively owned 1x1 double in place, as
                            // `execute_for` does, instead of a workspace assignment.
                        } else {
                            let value = values.column(*i, engine)?;
                            self.put(engine, *slot, value, *at, out)?;
                        }
                        *i += 1;
                    }
                    Code::ExitFor => {
                        let frame = frames.pop().expect("for frame");
                        engine.loop_bytes -= frame.retained;
                    }
                    Code::Jump(to) => {
                        pc = *to;
                        continue;
                    }
                }
                pc += 1;
            }
            Ok(())
        })();
        engine.statement_depth = original_depth;
        engine.loop_bytes = original_loop_bytes;
        result
    }
}

const TRACE_LIMIT: u64 = 100;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TraceKind {
    Reject,
    Guard,
    General,
}
impl TraceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reject => "reject",
            Self::Guard => "guard",
            Self::General => "general",
        }
    }
}

/// `MATRUST_SLOT_TRACE=1` emits slot-loop reject and guard events to stderr.
/// Read once per process; off = zero cost beyond one branch.
pub(super) fn trace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MATRUST_SLOT_TRACE").is_some_and(|v| v == "1"))
}

fn trace_table() -> &'static std::sync::Mutex<BTreeMap<(TraceKind, String, String), u64>> {
    type TraceTable = std::sync::Mutex<BTreeMap<(TraceKind, String, String), u64>>;
    static TABLE: std::sync::OnceLock<TraceTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
}

fn record_trace(engine: &mut Engine, kind: TraceKind, at: usize, reason: String) {
    if !trace_enabled() {
        return;
    }
    let owner = engine
        .functions
        .active_program()
        .map_or(0, |p| Arc::as_ptr(p) as usize);
    let location = if let Some(loc) = engine.slot_plans.locations.get(&(owner, at)) {
        loc.clone()
    } else {
        let (file, line) = engine.probe_location(at);
        let loc = format!("{file}:{line}");
        engine.slot_plans.locations.insert((owner, at), loc.clone());
        loc
    };
    let mut table = trace_table().lock().unwrap_or_else(|e| e.into_inner());
    let count = table
        .entry((kind, location.clone(), reason.clone()))
        .or_insert(0);
    *count += 1;
    if *count <= TRACE_LIMIT {
        eprintln!("slot-trace: {} {} {}", kind.as_str(), location, reason);
    }
}

pub fn flush_trace() {
    if !trace_enabled() {
        return;
    }
    let mut table = trace_table().lock().unwrap_or_else(|e| e.into_inner());
    for ((kind, location, reason), count) in std::mem::take(&mut *table) {
        if count > TRACE_LIMIT {
            eprintln!(
                "slot-trace: {} {} {} count={}",
                kind.as_str(),
                location,
                reason,
                count
            );
        }
    }
}

/// `MATRUST_SLOT_LOOPS=0` forces the AST loop path for the whole process; unset
/// or any other value keeps slot loops on. Read once.
fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MATRUST_SLOT_LOOPS").is_none_or(|v| v != "0"))
}
fn eligible_check(engine: &Engine) -> std::result::Result<(), &'static str> {
    #[cfg(test)]
    if scalar_loops::GENERAL_ONLY.get() {
        return Err("eligible:general-only");
    }
    if !enabled() {
        return Err("eligible:disabled");
    }
    if engine.slot_loop_active {
        return Err("eligible:active");
    }
    if engine.probe_mode {
        return Err("eligible:probe");
    }
    if engine.profiler.enabled {
        return Err("eligible:profiler");
    }
    if engine.lg3_eval_active() {
        return Err("eligible:eval");
    }
    if engine.functions.lng.nested_frame().is_some() {
        return Err("eligible:nested-fn");
    }
    Ok(())
}
/// Bytes of one column a loop variable receives from `values`.
fn column_bytes(values: Option<&IterationValues>) -> usize {
    match values {
        Some(IterationValues::Array(Array::Numeric(m))) => m.rows().saturating_mul(8),
        _ => 8,
    }
}
/// Slot assignments skip the workspace limits, so before values leave the
/// maps (loop entry and every re-entry) there must be room under the
/// variable-count cap for every slot name without a variable and under the
/// memory budget for the reserve below.
fn reserve_check<'a>(
    engine: &Engine,
    names: impl Iterator<Item = &'a String> + Clone,
    header_column_bytes: usize,
) -> std::result::Result<(), &'static str> {
    let new = names
        .clone()
        .filter(|n| {
            !engine.variables.contains_key(*n) && !engine.logical_variables.contains_key(*n)
        })
        .count();
    // A loop variable may receive a whole column. Reserve a conservative
    // upper bound for every local slot before taking values out of the maps.
    let largest_column = names
        .clone()
        .filter_map(|n| engine.variables.get(n))
        .map(|m| m.rows().saturating_mul(8))
        .max()
        .unwrap_or(8)
        .max(8)
        .max(header_column_bytes);
    let reserve = names.count().saturating_mul(largest_column);
    if engine.workspace_count() + new > 10000 {
        return Err("workspace-count");
    }
    if engine.workspace_bytes().saturating_add(reserve)
        > super::limits::memory_bytes(&engine.limits)
    {
        return Err("workspace-bytes");
    }
    Ok(())
}
fn prepare(
    engine: &mut Engine,
    names: BTreeMap<String, usize>,
    pool: &[f64],
    header_column_bytes: usize,
) -> std::result::Result<State, &'static str> {
    reserve_check(engine, names.keys(), header_column_bytes)?;
    for n in names.keys() {
        if super::lang_more::slot_bound(engine, n) {
            return Err("global-or-persistent");
        }
        if engine.variables.contains_key(n) && engine.logical_variables.contains_key(n) {
            return Err("dual-var");
        }
        if engine.complex_variables.contains_key(n) {
            return Err("complex");
        }
        if let Some(arr) = engine.container_variables.get(n) {
            return Err(match arr {
                Array::Cell(_) => "cell",
                Array::Struct(_) => "struct-field",
                Array::Handle(_) => "fn-handle",
                Array::Character(_) | Array::Str(_) => "string",
                Array::Typed(_) => "typed-array",
                _ => "container",
            });
        }
        if engine.variables.get(n).is_some_and(Matrix::is_nd) {
            return Err("nd-array");
        }
        if engine
            .logical_variables
            .get(n)
            .is_some_and(|m| m.len() != 1 || m.is_nd())
        {
            return Err("logical-array");
        }
    }
    let mut regs = vec![0.; TEMPS + names.len()];
    regs.extend_from_slice(pool);
    let mut state = State {
        names: vec![String::new(); names.len()],
        tags: vec![0; names.len()],
        regs,
        mats: vec![None; names.len()],
        fast: true,
        pending: false,
        stuck: false,
        guards: 0,
        at: 0,
    };
    for (n, k) in names {
        state.names[k] = n;
        state.load(engine, k);
    }
    Ok(state)
}

fn compile(
    engine: &mut Engine,
    name: Option<&str>,
    condition: Option<&Expr>,
    body: &[Statement],
    at: usize,
) -> Option<Arc<Plan>> {
    let key = (body.as_ptr() as usize, at, name.is_some());
    let cacheable = !body.is_empty();
    let program = engine.functions.active_program().map(Arc::downgrade);
    if let Some((owner, entry)) = cacheable
        .then(|| engine.slot_plans.entries.get(&key).cloned())
        .flatten()
    {
        let same_source = match (program.as_ref(), owner.as_ref()) {
            (None, None) => true,
            (Some(p), Some(owner)) => Weak::ptr_eq(p, owner) && owner.strong_count() != 0,
            _ => false,
        };
        if same_source {
            match entry {
                // The resolver's cached lookups, as `resume` uses
                // (`slot_unshadowed` reads every path folder each time).
                Entry::Plan(plan)
                    if plan
                        .bindings
                        .iter()
                        .all(|(n, present)| engine.contains_array(n) == *present)
                        && plan
                            .constants
                            .iter()
                            .all(|n| matches!(engine.resolve_function(n), Ok(None))) =>
                {
                    return Some(plan);
                }
                Entry::Reject(r)
                    if r.check.as_ref().is_none_or(|check| {
                        check
                            .iter()
                            .all(|(n, state)| NameState::of(engine, n, state.shadow) == *state)
                    }) =>
                {
                    record_trace(engine, TraceKind::Reject, at, r.reason.clone());
                    return None;
                }
                _ => (),
            }
        }
    }
    engine.slot_plans.compiles += 1;
    let mut writes = BTreeSet::new();
    written(body, &mut writes);
    if let Some(n) = name {
        writes.insert(n.into());
    }
    let mut c = Compiler {
        engine,
        names: BTreeMap::new(),
        writes: writes.clone(),
        calls: BTreeSet::new(),
        reason: None,
        fast: 0,
        general: 0,
        general_reason: None,
        dynamic: false,
        general_dynamic: false,
        volatile: false,
        seen: Default::default(),
        shadow_checked: BTreeMap::new(),
    };
    let root_slot = name.map(|n| c.slot(n));
    let expr = if let Some(condition) = condition {
        let Some(e) = c.expr(condition, 0) else {
            let reason = c.reason.take().unwrap_or_else(|| "condition".into());
            let dynamic = c.dynamic;
            return reject(c, at, cacheable.then_some((key, program)), dynamic, reason);
        };
        Some(e)
    } else {
        None
    };
    let Some(block) = c.block(body, 0) else {
        let reason = c.reason.take().unwrap_or_else(|| "body".into());
        let dynamic = c.dynamic;
        return reject(c, at, cacheable.then_some((key, program)), dynamic, reason);
    };
    // All general: nothing to gain from slots (flush/reload per statement).
    if c.general > 0 && c.fast == 0 {
        let reason = c
            .general_reason
            .take()
            .unwrap_or_else(|| "all-general".into());
        let dynamic = c.general_dynamic;
        return reject(c, at, cacheable.then_some((key, program)), dynamic, reason);
    }
    if c.names
        .keys()
        .any(|n| super::lang_more::slot_bound(c.engine, n))
    {
        let reason = "global-or-persistent".into();
        return reject(c, at, cacheable.then_some((key, program)), true, reason);
    }
    let mut builder = Builder {
        code: Vec::new(),
        pool: Pool {
            slots: c.names.len(),
            consts: Vec::new(),
            index: BTreeMap::new(),
        },
    };
    let mut breaks = Vec::new();
    let head = if let Some(slot) = root_slot {
        builder.push(0, Code::Next { at, slot, end: 0 })
    } else {
        let test = builder.condition(at, condition?, expr?, "while");
        builder.push(0, test)
    };
    builder.block(block, 1, &mut breaks, head);
    builder.push(0, Code::Jump(head));
    let end = builder.code.len();
    builder.patch(head, end);
    for jump in breaks {
        builder.patch(jump, end);
    }
    let identifiers = identifiers(&builder.code);
    let bindings = identifiers
        .iter()
        .filter(|n| !writes.contains(*n) || c.calls.contains(*n))
        .map(|n| (n.clone(), c.engine.contains_array(n)))
        .collect();
    // Constants and builtin call bindings are cheap to revalidate without
    // loading or parsing a file (including untaken branches).
    let constants = identifiers
        .into_iter()
        .filter(|n| !c.engine.contains_array(n) && !writes.contains(n))
        .collect();
    let max_literal_bytes = builder
        .code
        .iter()
        .filter_map(|i| match &i.code {
            Code::Evaluate(_, _, Fast::AssignMatrix(_, r, c, _)) => {
                Some(r.saturating_mul(*c).saturating_mul(8))
            }
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let plan = Arc::new(Plan {
        names: c.names,
        bindings,
        constants,
        code: builder.code,
        root_slot,
        pool: builder.pool.consts,
        max_literal_bytes,
    });
    if cacheable {
        store(c.engine, key, program, Entry::Plan(plan.clone()));
    }
    Some(plan)
}
fn store(
    engine: &mut Engine,
    key: Key,
    program: Option<Weak<super::user_functions::Program>>,
    entry: Entry,
) {
    let entries = &mut engine.slot_plans.entries;
    entries.retain(|_, (owner, _)| owner.as_ref().is_none_or(|owner| owner.strong_count() != 0));
    entries.insert(key, (program, entry));
}
/// Records (traces and caches) a rejected compilation. `dynamic`: the
/// failure depends on runtime state, so the cached rejection holds only
/// while every name the compilation read is in the same state.
fn reject(
    c: Compiler<'_>,
    at: usize,
    cache: Option<(Key, Option<Weak<super::user_functions::Program>>)>,
    dynamic: bool,
    reason: String,
) -> Option<Arc<Plan>> {
    let Compiler {
        engine,
        seen,
        shadow_checked,
        volatile,
        ..
    } = c;
    if let Some((key, program)) = cache
        && !volatile
    {
        let check = dynamic.then(|| {
            seen.into_inner()
                .into_iter()
                .map(|n| {
                    let checked = match shadow_checked.get(&n) {
                        None => Shadow::Unchecked,
                        Some(false) => Shadow::Shadowed,
                        Some(true) => Shadow::Free(true),
                    };
                    let state = NameState::of(engine, &n, checked);
                    (n, state)
                })
                .collect()
        });
        store(
            engine,
            key,
            program,
            Entry::Reject(Arc::new(Rejection {
                reason: reason.clone(),
                check,
            })),
        );
    }
    record_trace(engine, TraceKind::Reject, at, reason);
    None
}
fn identifiers(code: &[Instruction]) -> Vec<String> {
    fn visit(e: &Expr, out: &mut BTreeSet<String>) {
        match e {
            Expr::Name(n) => {
                out.insert(n.clone());
            }
            Expr::Call(n, args) => {
                out.insert(n.clone());
                for a in args {
                    visit(a, out);
                }
            }
            Expr::Unary(_, e) | Expr::Not(e) => visit(e, out),
            Expr::Binary(_, a, b) => {
                visit(a, out);
                visit(b, out);
            }
            Expr::Range(a, b, c) => {
                visit(a, out);
                if let Some(b) = b {
                    visit(b, out);
                }
                visit(c, out);
            }
            _ => (),
        }
    }
    let mut names = BTreeSet::new();
    for i in code {
        match &i.code {
            Code::Evaluate(_, a, _) => {
                visit(&a.expr, &mut names);
                if let Some((_, args)) = &a.indexed_target {
                    for a in args {
                        visit(a, &mut names);
                    }
                }
            }
            Code::Condition { ast, .. } | Code::Init { ast, .. } => visit(ast, &mut names),
            _ => (),
        }
    }
    names.into_iter().collect()
}
fn run(
    engine: &mut Engine,
    plan: Arc<Plan>,
    values: Option<&IterationValues>,
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<bool> {
    let header_column_bytes = column_bytes(values).max(plan.max_literal_bytes);
    let mut state = match prepare(engine, plan.names.clone(), &plan.pool, header_column_bytes) {
        Ok(state) => state,
        Err(reason) => {
            if trace_enabled() {
                record_trace(engine, TraceKind::Reject, at, reason.into());
            }
            return Ok(false);
        }
    };
    engine.slot_loop_active = true;
    let result = state.execute(engine, &plan, values, at, byte, out);
    // No fallible operation before restoring every moved-out value, even on
    // cancellation or an error in an untouched/read-only slot.
    if state.fast {
        state.flush(engine);
    }
    engine.slot_loop_active = false;
    result.map(|()| true)
}
pub(super) fn run_for(
    engine: &mut Engine,
    name: &str,
    values: &IterationValues,
    body: &[Statement],
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<bool> {
    if let Err(reason) = eligible_check(engine) {
        if trace_enabled() {
            record_trace(engine, TraceKind::Reject, at, reason.into());
        }
        return Ok(false);
    }
    if Engine::validate_workspace_name(name).is_err() {
        if trace_enabled() {
            record_trace(engine, TraceKind::Reject, at, "bad-var-name".into());
        }
        return Ok(false);
    }
    let header_reject = match values {
        IterationValues::Range {
            character: false, ..
        } => None,
        IterationValues::Range {
            character: true, ..
        } => Some("char-range"),
        IterationValues::Array(Array::Numeric(m)) if !m.is_nd() => None,
        IterationValues::Array(Array::Numeric(_)) => Some("nd-array"),
        IterationValues::Array(Array::Complex(_)) => Some("complex"),
        IterationValues::Array(Array::Logical(_)) => Some("logical-iter"),
        IterationValues::Array(Array::Cell(_)) => Some("cell"),
        IterationValues::Array(Array::Struct(_)) => Some("struct-field"),
        IterationValues::Array(Array::Character(_) | Array::Str(_)) => Some("string"),
        IterationValues::Array(_) => Some("non-numeric-iter"),
    };
    if let Some(reason) = header_reject {
        if trace_enabled() {
            record_trace(engine, TraceKind::Reject, at, reason.into());
        }
        return Ok(false);
    }
    let Some(plan) = compile(engine, Some(name), None, body, at) else {
        return Ok(false);
    };
    run(engine, plan, Some(values), at, byte, out)
}
pub(super) fn run_while(
    engine: &mut Engine,
    condition: &Expr,
    body: &[Statement],
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<bool> {
    if let Err(reason) = eligible_check(engine) {
        if trace_enabled() {
            record_trace(engine, TraceKind::Reject, at, reason.into());
        }
        return Ok(false);
    }
    let Some(plan) = compile(engine, None, Some(condition), body, at) else {
        return Ok(false);
    };
    run(engine, plan, None, at, byte, out)
}
