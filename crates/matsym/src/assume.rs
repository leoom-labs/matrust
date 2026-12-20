//! Assumption store (c8): `assume`, `assumeAlso`, `assumptions`, and the three-valued query API
//! (`is_real`, `is_positive`, `is_integer`, `is_nonnegative`) other modules read.
//! Conditions are stored as given (`x > 0`, `in(x, 'integer')`, ...); per-symbol facts are derived
//! on query. Sums, products and powers propagate like SymPy's old assumptions system.

use std::sync::Arc;

use dashu_ratio::RBig;

use crate::SymError;
use crate::eval::Context;
use crate::expr::{Const, Expr, Func, LogicOp, Node, RelOp};

/// Per-session assumptions: every stored condition with the symbols it mentions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assumptions {
    conds: Vec<Expr>,
}

/// Types accepted by `assume(x, type)` and `in(x, type)`.
pub const TYPES: [&str; 4] = ["integer", "rational", "real", "positive"];

impl Assumptions {
    /// All conditions in insertion order.
    pub fn all(&self) -> &[Expr] {
        &self.conds
    }
    /// Conditions that mention symbol `name`.
    pub fn of(&self, name: &str) -> Vec<Expr> {
        self.conds
            .iter()
            .filter(|c| symbols(c).iter().any(|s| &**s == name))
            .cloned()
            .collect()
    }
    pub fn is_empty(&self) -> bool {
        self.conds.is_empty()
    }
    /// Drop every condition that mentions `name`.
    pub fn clear(&mut self, name: &str) {
        self.conds
            .retain(|c| !symbols(c).iter().any(|s| &**s == name));
    }
    pub fn clear_all(&mut self) {
        self.conds.clear();
    }
}

/// `in(x, 'type')` condition node (the type prints with quotes like the doc).
pub fn in_cond(x: &Expr, ty: &str) -> Expr {
    Expr::func(
        Func::Named(Arc::from("in")),
        vec![x.clone(), Expr::sym(&format!("'{ty}'"))],
    )
}

/// `(x, type)` of an `in(x, 'type')` node.
pub fn as_in(e: &Expr) -> Option<(&Expr, &str)> {
    if let Node::Fn(Func::Named(n), a) = e.node()
        && &**n == "in"
        && a.len() == 2
        && let Node::Sym(t) = a[1].node()
    {
        return Some((&a[0], t.trim_matches('\'')));
    }
    None
}

/// Symbol names in an expression (excluding quoted type tags), sorted and unique.
pub fn symbols(e: &Expr) -> Vec<Arc<str>> {
    let mut out = Vec::new();
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(n) if !n.starts_with('\'') => out.push(n.clone()),
            n => stack.extend(n.children().cloned()),
        }
    }
    out.sort();
    out.dedup();
    out
}

fn split_and(e: &Expr, out: &mut Vec<Expr>) {
    match e.node() {
        Node::Logic(LogicOp::And, v) => v.iter().for_each(|x| split_and(x, out)),
        _ => out.push(e.clone()),
    }
}

fn check_cond(c: &Expr) -> Result<(), SymError> {
    let ok = match c.node() {
        Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => true,
        _ => as_in(c).is_some(),
    };
    if !ok || symbols(c).is_empty() && !matches!(c.node(), Node::Bool(true)) {
        return Err(SymError::Invalid(
            "Assumptions must be conditions on symbolic variables, such as x > 0 or in(x, 'integer').".into(),
        ));
    }
    Ok(())
}

/// `assume(cond)` (`also = false`: replaces the assumptions on the symbols of `cond`) or
/// `assumeAlso(cond)` (adds). Conjunctions are stored as separate conditions.
pub fn assume(cond: &Expr, also: bool, ctx: &mut Context) -> Result<(), SymError> {
    let mut parts = Vec::new();
    split_and(cond, &mut parts);
    for p in &parts {
        check_cond(p)?;
    }
    let mut next = ctx.assumptions.clone();
    if !also {
        for s in symbols(cond) {
            next.clear(&s);
        }
    }
    for p in parts {
        if matches!(p.node(), Node::Bool(true)) {
            continue;
        }
        if !next.conds.contains(&p) {
            next.conds.push(p);
        }
    }
    let probe = Context {
        assumptions: next.clone(),
        ..ctx.clone()
    };
    for s in symbols(cond) {
        if !consistent(&s, &probe) {
            return Err(SymError::Invalid("Inconsistent assumptions.".into()));
        }
    }
    ctx.assumptions = next;
    Ok(())
}

/// `assume(x, type)`; type `'clear'` removes the assumptions on `x`.
pub fn assume_type(x: &Expr, ty: &str, also: bool, ctx: &mut Context) -> Result<(), SymError> {
    let Node::Sym(name) = x.node() else {
        return Err(SymError::Invalid(
            "First argument must be a symbolic variable.".into(),
        ));
    };
    let lower = ty.to_ascii_lowercase();
    if lower == "clear" {
        ctx.assumptions.clear(name);
        return Ok(());
    }
    let cond = match lower.as_str() {
        "positive" => Expr::rel(RelOp::Gt, x, &Expr::int(0)),
        "integer" | "rational" | "real" => in_cond(x, &lower),
        _ => {
            return Err(SymError::Invalid(format!(
                "Invalid assumption '{ty}'. Use 'integer', 'rational', 'real', 'positive' or 'clear'."
            )));
        }
    };
    assume(&cond, also, ctx)
}

/// Derived facts about one symbol.
#[derive(Clone, Debug, Default)]
struct Facts {
    real: bool,
    rational: bool,
    integer: bool,
    nonzero: bool,
    /// Equal to a non-real number (`x == 1i`).
    nonreal: bool,
    /// (bound, strict)
    lower: Option<(RBig, bool)>,
    upper: Option<(RBig, bool)>,
}

impl Facts {
    fn raise_lower(&mut self, v: RBig, strict: bool) {
        let better = match &self.lower {
            None => true,
            Some((b, s)) => v > *b || (v == *b && strict && !s),
        };
        if better {
            self.lower = Some((v, strict));
        }
    }
    fn lower_upper(&mut self, v: RBig, strict: bool) {
        let better = match &self.upper {
            None => true,
            Some((b, s)) => v < *b || (v == *b && strict && !s),
        };
        if better {
            self.upper = Some((v, strict));
        }
    }
}

fn real_number(e: &Expr) -> Option<RBig> {
    e.as_number().filter(|n| n.is_real()).map(|n| n.re.clone())
}

fn facts(name: &str, ctx: &Context) -> Facts {
    let mut f = Facts::default();
    for c in ctx.assumptions.all() {
        add_fact(&mut f, name, c);
    }
    if f.integer {
        f.rational = true;
    }
    if f.rational || f.lower.is_some() || f.upper.is_some() {
        f.real = true;
    }
    if let Some((b, s)) = &f.lower
        && (*b > RBig::ZERO || *b == RBig::ZERO && *s)
    {
        f.nonzero = true;
    }
    if let Some((b, s)) = &f.upper
        && (*b < RBig::ZERO || *b == RBig::ZERO && *s)
    {
        f.nonzero = true;
    }
    f
}

fn add_fact(f: &mut Facts, name: &str, c: &Expr) {
    if let Some((x, ty)) = as_in(c) {
        if matches!(x.node(), Node::Sym(s) if &**s == name) {
            match ty {
                "integer" => f.integer = true,
                "rational" => f.rational = true,
                "real" => f.real = true,
                "positive" => f.raise_lower(RBig::ZERO, true),
                _ => {}
            }
        }
        return;
    }
    let Node::Rel(op, a, b) = c.node() else {
        return;
    };
    let is_x = |e: &Expr| matches!(e.node(), Node::Sym(s) if &**s == name);
    let nonreal_number = |e: &Expr| e.as_number().is_some_and(|n| !n.is_real());
    if *op == RelOp::Eq && (is_x(a) && nonreal_number(b) || is_x(b) && nonreal_number(a)) {
        f.nonreal = true;
        f.nonzero = true;
        return;
    }
    // Normalise to `x op v`.
    let (op, v) = if is_x(a) {
        match real_number(b) {
            Some(v) => (*op, v),
            None => return,
        }
    } else if is_x(b) {
        let flipped = match op {
            RelOp::Lt => RelOp::Gt,
            RelOp::Le => RelOp::Ge,
            RelOp::Gt => RelOp::Lt,
            RelOp::Ge => RelOp::Le,
            o => *o,
        };
        match real_number(a) {
            Some(v) => (flipped, v),
            None => return,
        }
    } else {
        return;
    };
    match op {
        RelOp::Gt => f.raise_lower(v, true),
        RelOp::Ge => f.raise_lower(v, false),
        RelOp::Lt => f.lower_upper(v, true),
        RelOp::Le => f.lower_upper(v, false),
        RelOp::Eq => {
            f.raise_lower(v.clone(), false);
            f.lower_upper(v, false);
        }
        RelOp::Ne => {
            if v == RBig::ZERO {
                f.nonzero = true;
            }
        }
    }
}

fn consistent(name: &str, ctx: &Context) -> bool {
    let f = facts(name, ctx);
    if f.nonreal && f.real {
        return false;
    }
    if let (Some((lo, ls)), Some((hi, hs))) = (&f.lower, &f.upper) {
        if lo > hi || lo == hi && (*ls || *hs) {
            return false;
        }
        if lo == hi && *lo == RBig::ZERO && f.nonzero {
            return false;
        }
        if f.integer
            && let (Some(l), Some(h)) = (ceil_int(lo, *ls), floor_int(hi, *hs))
            && l > h
        {
            return false;
        }
    }
    true
}

fn ceil_int(v: &RBig, strict: bool) -> Option<dashu_int::IBig> {
    let (n, d) = (
        v.numerator().clone(),
        dashu_int::IBig::from(v.denominator().clone()),
    );
    let q = n.clone() / d.clone();
    let fl = if n.clone() < dashu_int::IBig::ZERO && q.clone() * d.clone() != n {
        q - 1
    } else {
        q
    };
    let exact = fl.clone() * d == n;
    Some(if exact && !strict { fl } else { fl + 1 })
}

fn floor_int(v: &RBig, strict: bool) -> Option<dashu_int::IBig> {
    let (n, d) = (
        v.numerator().clone(),
        dashu_int::IBig::from(v.denominator().clone()),
    );
    let q = n.clone() / d.clone();
    let fl = if n.clone() < dashu_int::IBig::ZERO && q.clone() * d.clone() != n {
        q - 1
    } else {
        q
    };
    let exact = fl.clone() * d == n;
    Some(if exact && strict { fl - 1 } else { fl })
}

/// Sign knowledge of a real value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Pos,
    Neg,
    Zero,
    NonNeg,
    NonPos,
    NonZero,
    Unknown,
}

impl Sign {
    fn of_number(v: &RBig) -> Sign {
        if *v > RBig::ZERO {
            Sign::Pos
        } else if *v < RBig::ZERO {
            Sign::Neg
        } else {
            Sign::Zero
        }
    }
    fn nonneg(self) -> bool {
        matches!(self, Sign::Pos | Sign::Zero | Sign::NonNeg)
    }
    fn nonpos(self) -> bool {
        matches!(self, Sign::Neg | Sign::Zero | Sign::NonPos)
    }
    fn neg(self) -> Sign {
        match self {
            Sign::Pos => Sign::Neg,
            Sign::Neg => Sign::Pos,
            Sign::NonNeg => Sign::NonPos,
            Sign::NonPos => Sign::NonNeg,
            s => s,
        }
    }
    fn mul(self, o: Sign) -> Sign {
        use Sign::*;
        match (self, o) {
            (Zero, _) | (_, Zero) => Zero,
            (Unknown, _) | (_, Unknown) => Unknown,
            (Pos, s) | (s, Pos) => s,
            (Neg, s) | (s, Neg) => s.neg(),
            (NonZero, NonZero) => NonZero,
            (NonNeg, NonNeg) | (NonPos, NonPos) => NonNeg,
            (NonNeg, NonPos) | (NonPos, NonNeg) => NonPos,
            _ => Unknown,
        }
    }
    fn add(self, o: Sign) -> Sign {
        use Sign::*;
        match (self, o) {
            (Zero, s) | (s, Zero) => s,
            (Pos, Pos) | (Pos, NonNeg) | (NonNeg, Pos) => Pos,
            (NonNeg, NonNeg) => NonNeg,
            (Neg, Neg) | (Neg, NonPos) | (NonPos, Neg) => Neg,
            (NonPos, NonPos) => NonPos,
            _ => Unknown,
        }
    }
}

/// Everything known about a value: realness, integrality, sign (meaningful when real).
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub real: Option<bool>,
    pub integer: Option<bool>,
    pub rational: Option<bool>,
    pub sign: Sign,
}

const UNKNOWN: Info = Info {
    real: None,
    integer: None,
    rational: None,
    sign: Sign::Unknown,
};

fn and3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

/// Facts about `e` under the session assumptions (depth-capped walk).
pub fn info(e: &Expr, ctx: &Context) -> Info {
    info_at(e, ctx, 0)
}

fn info_at(e: &Expr, ctx: &Context, depth: usize) -> Info {
    if depth > ctx.limits.max_depth {
        return UNKNOWN;
    }
    match e.node() {
        Node::Num(n) => {
            if !n.is_real() {
                return Info {
                    real: Some(false),
                    integer: Some(false),
                    rational: Some(false),
                    sign: Sign::NonZero,
                };
            }
            Info {
                real: Some(true),
                integer: Some(n.is_integer()),
                rational: Some(true),
                sign: Sign::of_number(&n.re),
            }
        }
        Node::Const(Const::Pi | Const::E) => Info {
            real: Some(true),
            integer: Some(false),
            rational: Some(false),
            sign: Sign::Pos,
        },
        Node::Const(_) => UNKNOWN,
        Node::Sym(s) => {
            let f = facts(s, ctx);
            let sign = match (&f.lower, &f.upper) {
                (Some((l, ls)), _) if *l > RBig::ZERO || *l == RBig::ZERO && *ls => Sign::Pos,
                (_, Some((h, hs))) if *h < RBig::ZERO || *h == RBig::ZERO && *hs => Sign::Neg,
                (Some((l, _)), Some((h, _))) if *l == RBig::ZERO && *h == RBig::ZERO => Sign::Zero,
                (Some((l, _)), _) if *l >= RBig::ZERO => {
                    if f.nonzero {
                        Sign::Pos
                    } else {
                        Sign::NonNeg
                    }
                }
                (_, Some((h, _))) if *h <= RBig::ZERO => {
                    if f.nonzero {
                        Sign::Neg
                    } else {
                        Sign::NonPos
                    }
                }
                _ if f.nonzero && f.real => Sign::NonZero,
                _ => Sign::Unknown,
            };
            Info {
                real: if f.nonreal {
                    Some(false)
                } else {
                    f.real.then_some(true)
                },
                integer: f.integer.then_some(true),
                rational: f.rational.then_some(true),
                sign,
            }
        }
        Node::Add(v) => {
            let mut acc = Info {
                real: Some(true),
                integer: Some(true),
                rational: Some(true),
                sign: Sign::Zero,
            };
            // One info per term (a second walk would be exponential in the nesting depth).
            let mut not_real = 0;
            for t in v {
                let i = info_at(t, ctx, depth + 1);
                if i.real != Some(true) {
                    not_real += 1;
                }
                acc.real = and3(acc.real, i.real);
                acc.integer = and3(acc.integer, i.integer).filter(|b| *b);
                acc.rational = and3(acc.rational, i.rational).filter(|b| *b);
                acc.sign = acc.sign.add(i.sign);
            }
            // A sum of a real and a non-real number is non-real; otherwise unknown.
            if acc.real == Some(false) {
                if not_real > 1 {
                    acc.real = None;
                }
                acc.sign = Sign::Unknown;
            }
            if acc.sign == Sign::Unknown
                && acc.real == Some(true)
                && let Some(s) = linear_sign(v, ctx)
            {
                acc.sign = s;
            }
            acc
        }
        Node::Mul(v) => {
            let mut acc = Info {
                real: Some(true),
                integer: Some(true),
                rational: Some(true),
                sign: Sign::Pos,
            };
            let mut nonreal = 0;
            for t in v {
                let i = info_at(t, ctx, depth + 1);
                if i.real == Some(false) {
                    nonreal += 1;
                }
                acc.real = and3(acc.real, i.real);
                acc.integer = and3(acc.integer, i.integer).filter(|b| *b);
                acc.rational = and3(acc.rational, i.rational).filter(|b| *b);
                acc.sign = acc.sign.mul(i.sign);
            }
            if nonreal > 0 {
                acc.real = if nonreal == 1 && acc.sign != Sign::Unknown {
                    Some(false)
                } else {
                    None
                };
                acc.sign = Sign::Unknown;
            }
            acc
        }
        Node::Pow(b, x) => pow_info(b, x, ctx, depth),
        Node::Fn(f, args) if args.len() == 1 => {
            let a = info_at(&args[0], ctx, depth + 1);
            match f {
                Func::Abs => Info {
                    real: Some(true),
                    integer: a.integer.filter(|b| *b),
                    rational: a.rational.filter(|b| *b),
                    sign: if matches!(a.sign, Sign::Pos | Sign::Neg | Sign::NonZero) {
                        Sign::Pos
                    } else {
                        Sign::NonNeg
                    },
                },
                Func::Exp if a.real == Some(true) => Info {
                    real: Some(true),
                    integer: None,
                    rational: None,
                    sign: Sign::Pos,
                },
                Func::Sin | Func::Cos | Func::Atan | Func::Sinh | Func::Tanh
                    if a.real == Some(true) =>
                {
                    Info {
                        real: Some(true),
                        integer: None,
                        rational: None,
                        sign: if *f == Func::Sinh || *f == Func::Atan || *f == Func::Tanh {
                            a.sign
                        } else {
                            Sign::Unknown
                        },
                    }
                }
                Func::Cosh if a.real == Some(true) => Info {
                    real: Some(true),
                    integer: None,
                    rational: None,
                    sign: Sign::Pos,
                },
                Func::Log if a.sign == Sign::Pos && a.real == Some(true) => Info {
                    real: Some(true),
                    integer: None,
                    rational: None,
                    sign: Sign::Unknown,
                },
                Func::Real | Func::Imag => Info {
                    real: Some(true),
                    integer: None,
                    rational: None,
                    sign: Sign::Unknown,
                },
                Func::Floor | Func::Ceil | Func::Round | Func::Fix if a.real == Some(true) => {
                    Info {
                        real: Some(true),
                        integer: Some(true),
                        rational: Some(true),
                        sign: Sign::Unknown,
                    }
                }
                Func::Sign if a.real == Some(true) => Info {
                    real: Some(true),
                    integer: Some(true),
                    rational: Some(true),
                    sign: a.sign,
                },
                _ => UNKNOWN,
            }
        }
        _ => UNKNOWN,
    }
}

fn pow_info(b: &Expr, x: &Expr, ctx: &Context, depth: usize) -> Info {
    let bi = info_at(b, ctx, depth + 1);
    let xi = info_at(x, ctx, depth + 1);
    let ex = x.as_number().filter(|n| n.is_real());
    let mut out = UNKNOWN;
    if let Some(n) = ex
        && n.is_integer()
    {
        let even = n
            .to_ibig()
            .is_some_and(|i| (i % dashu_int::IBig::from(2u8)) == dashu_int::IBig::ZERO);
        let negative = n.is_negative();
        if bi.real == Some(true) {
            out.real = if negative && !matches!(bi.sign, Sign::Pos | Sign::Neg | Sign::NonZero) {
                None
            } else {
                Some(true)
            };
            out.rational = bi.rational.filter(|b| *b);
            if !negative {
                out.integer = bi.integer.filter(|b| *b);
            }
            out.sign = if even {
                match bi.sign {
                    Sign::Pos | Sign::Neg | Sign::NonZero => Sign::Pos,
                    Sign::Zero => Sign::Zero,
                    _ => Sign::NonNeg,
                }
            } else {
                bi.sign
            };
            if negative && matches!(out.sign, Sign::Zero | Sign::NonNeg | Sign::NonPos) {
                out.sign = Sign::Unknown;
            }
        }
        return out;
    }
    if bi.real == Some(true) && xi.real == Some(true) {
        match bi.sign {
            Sign::Pos => {
                out.real = Some(true);
                out.sign = Sign::Pos;
            }
            Sign::NonNeg if xi.sign == Sign::Pos => {
                out.real = Some(true);
                out.sign = Sign::NonNeg;
            }
            _ => {}
        }
    }
    out
}

/// Three-valued: is `e` real?
pub fn is_real(e: &Expr, ctx: &Context) -> Option<bool> {
    info(e, ctx).real
}

/// Three-valued: is `e` an integer?
pub fn is_integer(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    if i.real == Some(false) {
        return Some(false);
    }
    i.integer
}

/// Three-valued: is `e` rational?
pub fn is_rational(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    if i.real == Some(false) {
        return Some(false);
    }
    i.rational
}

/// Three-valued: is `e` real and > 0?
pub fn is_positive(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    match (i.real, i.sign) {
        (Some(false), _) => Some(false),
        (Some(true), Sign::Pos) => Some(true),
        (Some(true), s) if s.nonpos() => Some(false),
        _ => None,
    }
}

/// Three-valued: is `e` real and < 0?
pub fn is_negative(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    match (i.real, i.sign) {
        (Some(false), _) => Some(false),
        (Some(true), Sign::Neg) => Some(true),
        (Some(true), s) if s.nonneg() => Some(false),
        _ => None,
    }
}

/// Three-valued: is `e` real and >= 0?
pub fn is_nonnegative(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    match (i.real, i.sign) {
        (Some(false), _) => Some(false),
        (Some(true), s) if s.nonneg() => Some(true),
        (Some(true), Sign::Neg) => Some(false),
        _ => None,
    }
}

/// Three-valued: is `e` real and <= 0?
pub fn is_nonpositive(e: &Expr, ctx: &Context) -> Option<bool> {
    let i = info(e, ctx);
    match (i.real, i.sign) {
        (Some(false), _) => Some(false),
        (Some(true), s) if s.nonpos() => Some(true),
        (Some(true), Sign::Pos) => Some(false),
        _ => None,
    }
}

/// Three-valued: is `e` zero?
pub fn is_zero(e: &Expr, ctx: &Context) -> Option<bool> {
    if e.is_zero() {
        return Some(true);
    }
    if known_nonzero(e, ctx, 0) {
        return Some(false);
    }
    let i = info(e, ctx);
    match i.sign {
        Sign::Zero => Some(true),
        Sign::Pos | Sign::Neg | Sign::NonZero => Some(false),
        _ => None,
    }
}

/// Nonzero without realness (`assume(x ~= 0)` on a complex x): symbols with a nonzero fact,
/// nonzero numbers and constants, products and powers of those.
fn known_nonzero(e: &Expr, ctx: &Context, depth: usize) -> bool {
    if depth > ctx.limits.max_depth {
        return false;
    }
    match e.node() {
        Node::Num(n) => !n.is_zero(),
        Node::Const(Const::Pi | Const::E) => true,
        Node::Sym(s) => facts(s, ctx).nonzero,
        Node::Mul(v) => v.iter().all(|t| known_nonzero(t, ctx, depth + 1)),
        Node::Pow(b, x) => {
            x.as_number().is_some_and(|n| n.is_real()) && known_nonzero(b, ctx, depth + 1)
        }
        _ => false,
    }
}

/// Bounds `(lower, upper)` of `c*x` or a number, each `(value, strict)`.
type Bound = Option<(RBig, bool)>;

fn term_bounds(t: &Expr, ctx: &Context) -> Option<(Bound, Bound)> {
    if let Some(v) = real_number(t) {
        return Some((Some((v.clone(), false)), Some((v, false))));
    }
    let (c, x) = match t.node() {
        Node::Sym(_) => (RBig::ONE, t.clone()),
        Node::Mul(f) if f.len() == 2 => (real_number(&f[0])?, f[1].clone()),
        _ => return None,
    };
    let Node::Sym(name) = x.node() else {
        return None;
    };
    let f = facts(name, ctx);
    let scale = |b: &Bound| b.as_ref().map(|(v, s)| (v * &c, *s));
    if c > RBig::ZERO {
        Some((scale(&f.lower), scale(&f.upper)))
    } else {
        Some((scale(&f.upper), scale(&f.lower)))
    }
}

/// Sign of a sum of numbers and `c*x` terms from the symbols' interval bounds.
fn linear_sign(v: &[Expr], ctx: &Context) -> Option<Sign> {
    let mut lo: Bound = Some((RBig::ZERO, false));
    let mut hi: Bound = Some((RBig::ZERO, false));
    for t in v {
        let (l, h) = term_bounds(t, ctx)?;
        lo = match (lo, l) {
            (Some((a, sa)), Some((b, sb))) => Some((a + b, sa || sb)),
            _ => None,
        };
        hi = match (hi, h) {
            (Some((a, sa)), Some((b, sb))) => Some((a + b, sa || sb)),
            _ => None,
        };
    }
    if let (Some((l, false)), Some((h, false))) = (&lo, &hi)
        && *l == RBig::ZERO
        && *h == RBig::ZERO
    {
        return Some(Sign::Zero);
    }
    if let Some((l, strict)) = &lo {
        if *l > RBig::ZERO || *l == RBig::ZERO && *strict {
            return Some(Sign::Pos);
        }
        if *l == RBig::ZERO {
            return Some(Sign::NonNeg);
        }
    }
    if let Some((h, strict)) = &hi {
        if *h < RBig::ZERO || *h == RBig::ZERO && *strict {
            return Some(Sign::Neg);
        }
        if *h == RBig::ZERO {
            return Some(Sign::NonPos);
        }
    }
    None
}
