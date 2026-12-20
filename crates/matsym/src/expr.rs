//! Expression tree: `Expr(Arc<..>)` with cached structural hash, size and depth; canonical constructors
//! with automatic simplification only (docs/ref/symbolic-engine.md "Expression tree").
//!
//! Invariants of canonical nodes:
//! - `Add`: >= 2 terms, flattened, like terms merged, at most one `Num` (never 0), sorted by `Ord`.
//! - `Mul`: >= 2 factors, flattened, equal bases merged, at most one `Num` coefficient (first, never 1
//!   unless alone with `Inf`), the other factors sorted by `Ord`.
//! - `Pow`: exponent never 0 or 1, base never 1; integer powers of numbers are folded.
//! - `-Inf` is `Mul([-1, Inf])`; `i` is `Num(0 + 1i)`; `E^x` is `Fn(Exp, [x])`.
//!
//! All walks (eq, cmp, drop) are iterative, so 10^5-deep trees never overflow the stack.
//! Infallible constructors (`add`, `mul`, `pow`, std ops) use `Limits::default()` and, when a bound hits,
//! keep the unevaluated node (e.g. `2^(10^9)` stays a `Pow`) instead of failing.

use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::num::{Number, root_split};
use crate::{Limits, SymError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Const {
    Pi,
    E,
    Inf,
    NaN,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl RelOp {
    pub fn symbol(self) -> &'static str {
        match self {
            RelOp::Eq => "==",
            RelOp::Ne => "~=",
            RelOp::Lt => "<",
            RelOp::Le => "<=",
            RelOp::Gt => ">",
            RelOp::Ge => ">=",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogicOp {
    And,
    Or,
    Not,
    Xor,
}

macro_rules! funcs {
    ($($v:ident => $n:literal),* $(,)?) => {
        /// Known functions (evaluated by elem.rs later) plus `Named` for undefined functions like `f(x)`.
        /// `sqrt` is not a function: it is `Pow(x, 1/2)`.
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Func {
            $($v,)*
            Named(Arc<str>),
        }
        impl Func {
            /// MATLAB name.
            pub fn name(&self) -> &str {
                match self {
                    $(Func::$v => $n,)*
                    Func::Named(s) => s,
                }
            }
            /// Known function for a MATLAB name, else `Named`.
            pub fn from_name(name: &str) -> Func {
                match name {
                    $($n => Func::$v,)*
                    _ => Func::Named(Arc::from(name)),
                }
            }
        }
    };
}

funcs! {
    Sin => "sin", Cos => "cos", Tan => "tan", Cot => "cot", Sec => "sec", Csc => "csc",
    Asin => "asin", Acos => "acos", Atan => "atan", Acot => "acot", Asec => "asec", Acsc => "acsc",
    Sinh => "sinh", Cosh => "cosh", Tanh => "tanh", Coth => "coth", Sech => "sech", Csch => "csch",
    Asinh => "asinh", Acosh => "acosh", Atanh => "atanh", Acoth => "acoth", Asech => "asech",
    Acsch => "acsch", Exp => "exp", Log => "log", Abs => "abs", Sign => "sign", Real => "real",
    Imag => "imag", Conj => "conj", Floor => "floor", Ceil => "ceil", Round => "round", Fix => "fix",
    Mod => "mod", Rem => "rem", Gamma => "gamma", Factorial => "factorial", Nchoosek => "nchoosek",
    Heaviside => "heaviside", Dirac => "dirac",
    KroneckerDelta => "kroneckerDelta", RectangularPulse => "rectangularPulse",
    TriangularPulse => "triangularPulse", Piecewise => "piecewise",
    Gammaln => "gammaln", Igamma => "igamma", Pochhammer => "pochhammer", Beta => "beta",
    Erf => "erf", Erfc => "erfc", Erfi => "erfi", Erfinv => "erfinv", Erfcinv => "erfcinv",
    Dawson => "dawson", Psi => "psi",
}

impl Func {
    pub fn is_named(&self) -> bool {
        matches!(self, Func::Named(_))
    }
}

impl PartialOrd for Func {
    fn partial_cmp(&self, other: &Func) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Func {
    /// By name, known functions before a `Named` one of the same name.
    fn cmp(&self, other: &Func) -> Ordering {
        self.name()
            .cmp(other.name())
            .then(self.is_named().cmp(&other.is_named()))
    }
}

#[derive(Debug)]
pub enum Node {
    Num(Number),
    Sym(Arc<str>),
    Const(Const),
    Add(Vec<Expr>),
    Mul(Vec<Expr>),
    Pow(Expr, Expr),
    Fn(Func, Vec<Expr>),
    Rel(RelOp, Expr, Expr),
    Logic(LogicOp, Vec<Expr>),
    Bool(bool),
}

impl Node {
    fn tag(&self) -> u8 {
        match self {
            Node::Num(_) => 0,
            Node::Const(_) => 1,
            Node::Sym(_) => 2,
            Node::Fn(..) => 3,
            Node::Pow(..) => 4,
            Node::Mul(_) => 5,
            Node::Add(_) => 6,
            Node::Rel(..) => 7,
            Node::Logic(..) => 8,
            Node::Bool(_) => 9,
        }
    }

    /// Children in order (Pow: base, exponent; Rel: lhs, rhs).
    pub fn children(&self) -> Children<'_> {
        match self {
            Node::Add(v) | Node::Mul(v) | Node::Fn(_, v) | Node::Logic(_, v) => {
                Children::Slice(v.iter())
            }
            Node::Pow(a, b) | Node::Rel(_, a, b) => Children::Pair([a, b].into_iter()),
            _ => Children::Slice([].iter()),
        }
    }
}

/// Iterator over the direct children of a [`Node`].
pub enum Children<'a> {
    Slice(std::slice::Iter<'a, Expr>),
    Pair(std::array::IntoIter<&'a Expr, 2>),
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Expr;
    fn next(&mut self) -> Option<&'a Expr> {
        match self {
            Children::Slice(it) => it.next(),
            Children::Pair(it) => it.next(),
        }
    }
}

#[derive(Debug)]
struct Inner {
    node: Node,
    hash: u64,
    size: usize,
    depth: usize,
}

impl Drop for Inner {
    /// Iterative drop: a 10^5-deep chain must not recurse.
    fn drop(&mut self) {
        let mut stack: Vec<Expr> = Vec::new();
        take_children(&mut self.node, &mut stack);
        while let Some(e) = stack.pop() {
            if let Some(mut inner) = Arc::into_inner(e.0) {
                take_children(&mut inner.node, &mut stack);
            }
        }
    }
}

fn take_children(node: &mut Node, out: &mut Vec<Expr>) {
    match node {
        Node::Add(v) | Node::Mul(v) | Node::Fn(_, v) | Node::Logic(_, v) => out.append(v),
        Node::Pow(..) | Node::Rel(..) => {
            if let Node::Pow(a, b) | Node::Rel(_, a, b) = std::mem::replace(node, Node::Bool(false))
            {
                out.push(a);
                out.push(b);
            }
        }
        _ => {}
    }
}

/// Immutable shared expression.
#[derive(Clone, Debug)]
pub struct Expr(Arc<Inner>);

impl Expr {
    /// Builds a node as given (no simplification). Callers keep the canonical invariants.
    pub fn from_node(node: Node) -> Expr {
        let mut h = DefaultHasher::new();
        let tag = node.tag();
        tag.hash(&mut h);
        let (mut size, mut depth) = (1usize, 1usize);
        let mut kids = |h: &mut DefaultHasher, k: &Expr| {
            k.0.hash.hash(h);
            size = size.saturating_add(k.0.size);
            depth = depth.max(k.0.depth + 1);
        };
        match &node {
            Node::Num(n) => n.hash(&mut h),
            Node::Sym(s) => s.hash(&mut h),
            Node::Const(c) => c.hash(&mut h),
            Node::Bool(b) => b.hash(&mut h),
            Node::Add(v) | Node::Mul(v) => {
                v.len().hash(&mut h);
                v.iter().for_each(|k| kids(&mut h, k));
            }
            Node::Fn(f, v) => {
                f.hash(&mut h);
                v.len().hash(&mut h);
                v.iter().for_each(|k| kids(&mut h, k));
            }
            Node::Logic(op, v) => {
                op.hash(&mut h);
                v.len().hash(&mut h);
                v.iter().for_each(|k| kids(&mut h, k));
            }
            Node::Pow(a, b) => {
                kids(&mut h, a);
                kids(&mut h, b);
            }
            Node::Rel(op, a, b) => {
                op.hash(&mut h);
                kids(&mut h, a);
                kids(&mut h, b);
            }
        }
        Expr(Arc::new(Inner {
            node,
            hash: h.finish(),
            size,
            depth,
        }))
    }

    pub fn node(&self) -> &Node {
        &self.0.node
    }
    /// Cached structural hash.
    pub fn hash_value(&self) -> u64 {
        self.0.hash
    }
    /// Number of nodes (shared subtrees counted each time).
    pub fn size(&self) -> usize {
        self.0.size
    }
    /// Depth (a leaf has depth 1).
    pub fn depth(&self) -> usize {
        self.0.depth
    }
    pub fn ptr_eq(&self, other: &Expr) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn num(n: Number) -> Expr {
        Expr::from_node(Node::Num(n))
    }
    pub fn int(v: i64) -> Expr {
        Expr::num(Number::int(v))
    }
    /// `p/q`; `q == 0` gives `Inf`, `-Inf` or `NaN` like MATLAB doubles.
    pub fn rational(p: i64, q: i64) -> Expr {
        match Number::rational(p, q) {
            Some(n) => Expr::num(n),
            None => div(&Expr::int(p), &Expr::int(0)),
        }
    }
    /// `re + im*i` with integer parts.
    pub fn complex(re: i64, im: i64) -> Expr {
        Expr::num(Number::new(RBig::from(re), RBig::from(im)))
    }
    pub fn sym(name: &str) -> Expr {
        Expr::from_node(Node::Sym(Arc::from(name)))
    }
    pub fn constant(c: Const) -> Expr {
        Expr::from_node(Node::Const(c))
    }
    pub fn pi() -> Expr {
        Expr::constant(Const::Pi)
    }
    pub fn e() -> Expr {
        Expr::constant(Const::E)
    }
    pub fn inf() -> Expr {
        Expr::constant(Const::Inf)
    }
    pub fn neg_inf() -> Expr {
        Expr::from_node(Node::Mul(vec![Expr::int(-1), Expr::inf()]))
    }
    pub fn nan() -> Expr {
        Expr::constant(Const::NaN)
    }
    /// Imaginary unit.
    pub fn i() -> Expr {
        Expr::num(Number::i())
    }
    pub fn boolean(b: bool) -> Expr {
        Expr::from_node(Node::Bool(b))
    }
    /// Function application (no evaluation; that is elem.rs).
    pub fn func(f: Func, args: Vec<Expr>) -> Expr {
        Expr::from_node(Node::Fn(f, args))
    }
    /// Function by MATLAB name (`f(x)` for unknown names).
    pub fn call(name: &str, args: Vec<Expr>) -> Expr {
        Expr::func(Func::from_name(name), args)
    }
    pub fn rel(op: RelOp, a: &Expr, b: &Expr) -> Expr {
        Expr::from_node(Node::Rel(op, a.clone(), b.clone()))
    }
    pub fn logic(op: LogicOp, args: Vec<Expr>) -> Expr {
        Expr::from_node(Node::Logic(op, args))
    }

    pub fn as_number(&self) -> Option<&Number> {
        match self.node() {
            Node::Num(n) => Some(n),
            _ => None,
        }
    }
    pub fn is_zero(&self) -> bool {
        self.as_number().is_some_and(Number::is_zero)
    }
    pub fn is_one(&self) -> bool {
        self.as_number().is_some_and(Number::is_one)
    }
    pub fn is_const(&self, c: Const) -> bool {
        matches!(self.node(), Node::Const(k) if *k == c)
    }
    pub fn is_nan(&self) -> bool {
        self.is_const(Const::NaN)
    }
    /// `+1` for `Inf`, `-1` for `-Inf`, else `None`.
    pub fn inf_sign(&self) -> Option<i8> {
        match self.node() {
            Node::Const(Const::Inf) => Some(1),
            Node::Mul(v) if v.len() == 2 && v[1].is_const(Const::Inf) => {
                v[0].as_number().and_then(Number::sign)
            }
            _ => None,
        }
    }
}

impl PartialEq for Expr {
    /// Structural equality, iterative.
    fn eq(&self, other: &Expr) -> bool {
        let mut stack: Vec<(&Expr, &Expr)> = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            if a.ptr_eq(b) {
                continue;
            }
            if a.0.hash != b.0.hash || a.0.size != b.0.size {
                return false;
            }
            let same = match (a.node(), b.node()) {
                (Node::Num(x), Node::Num(y)) => x == y,
                (Node::Sym(x), Node::Sym(y)) => x == y,
                (Node::Const(x), Node::Const(y)) => x == y,
                (Node::Bool(x), Node::Bool(y)) => x == y,
                (Node::Add(x), Node::Add(y)) | (Node::Mul(x), Node::Mul(y)) => {
                    push_pairs(&mut stack, x, y)
                }
                (Node::Fn(f, x), Node::Fn(g, y)) => f == g && push_pairs(&mut stack, x, y),
                (Node::Logic(p, x), Node::Logic(q, y)) => p == q && push_pairs(&mut stack, x, y),
                (Node::Pow(a1, b1), Node::Pow(a2, b2)) => {
                    stack.push((a1, a2));
                    stack.push((b1, b2));
                    true
                }
                (Node::Rel(p, a1, b1), Node::Rel(q, a2, b2)) => {
                    stack.push((a1, a2));
                    stack.push((b1, b2));
                    p == q
                }
                _ => false,
            };
            if !same {
                return false;
            }
        }
        true
    }
}

fn push_pairs<'a>(stack: &mut Vec<(&'a Expr, &'a Expr)>, x: &'a [Expr], y: &'a [Expr]) -> bool {
    if x.len() != y.len() {
        return false;
    }
    stack.extend(x.iter().zip(y.iter()));
    true
}

impl Eq for Expr {}

impl Hash for Expr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash.hash(state);
    }
}

impl PartialOrd for Expr {
    fn partial_cmp(&self, other: &Expr) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Expr {
    /// Deterministic total order (iterative): node kind (Num < Const < Sym < Fn < Pow < Mul < Add < Rel <
    /// Logic < Bool), then the payload (number re then im, name, function name, operator), then the
    /// child count, then the children left to right.
    fn cmp(&self, other: &Expr) -> Ordering {
        // Allocation-free recursion for shallow trees; the iterative walk below for deep ones.
        if let Some(o) = cmp_shallow(self, other, 24) {
            return o;
        }
        let mut stack: Vec<(&Expr, &Expr)> = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            if a.ptr_eq(b) {
                continue;
            }
            let (na, nb) = (a.node(), b.node());
            let t = na.tag().cmp(&nb.tag());
            if t != Ordering::Equal {
                return t;
            }
            let o = match (na, nb) {
                (Node::Num(x), Node::Num(y)) => {
                    x.re.cmp(&y.re)
                        .then_with(|| x.im.cmp(&y.im))
                        .then_with(|| x.float.cmp(&y.float))
                }
                (Node::Sym(x), Node::Sym(y)) => x.cmp(y),
                (Node::Const(x), Node::Const(y)) => x.cmp(y),
                (Node::Bool(x), Node::Bool(y)) => x.cmp(y),
                (Node::Add(x), Node::Add(y)) | (Node::Mul(x), Node::Mul(y)) => {
                    push_rev(&mut stack, x, y)
                }
                (Node::Fn(f, x), Node::Fn(g, y)) => {
                    f.cmp(g).then_with(|| push_rev(&mut stack, x, y))
                }
                (Node::Logic(p, x), Node::Logic(q, y)) => {
                    p.cmp(q).then_with(|| push_rev(&mut stack, x, y))
                }
                (Node::Pow(a1, b1), Node::Pow(a2, b2)) => {
                    stack.push((b1, b2));
                    stack.push((a1, a2));
                    Ordering::Equal
                }
                (Node::Rel(p, a1, b1), Node::Rel(q, a2, b2)) => {
                    stack.push((b1, b2));
                    stack.push((a1, a2));
                    p.cmp(q)
                }
                _ => Ordering::Equal,
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }
}

/// Same order as `Ord::cmp`, recursing at most `budget` levels; `None` when the budget runs out.
fn cmp_shallow(a: &Expr, b: &Expr, budget: u32) -> Option<Ordering> {
    if a.ptr_eq(b) {
        return Some(Ordering::Equal);
    }
    let (na, nb) = (a.node(), b.node());
    let t = na.tag().cmp(&nb.tag());
    if t != Ordering::Equal {
        return Some(t);
    }
    let seq = |x: &[Expr], y: &[Expr]| -> Option<Ordering> {
        let c = x.len().cmp(&y.len());
        if c != Ordering::Equal {
            return Some(c);
        }
        if budget == 0 {
            return None;
        }
        for (p, q) in x.iter().zip(y) {
            let o = cmp_shallow(p, q, budget - 1)?;
            if o != Ordering::Equal {
                return Some(o);
            }
        }
        Some(Ordering::Equal)
    };
    let pair = |a1: &Expr, a2: &Expr, b1: &Expr, b2: &Expr| -> Option<Ordering> {
        if budget == 0 {
            return None;
        }
        let o = cmp_shallow(a1, a2, budget - 1)?;
        if o != Ordering::Equal {
            return Some(o);
        }
        cmp_shallow(b1, b2, budget - 1)
    };
    match (na, nb) {
        (Node::Num(x), Node::Num(y)) => Some(
            x.re.cmp(&y.re)
                .then_with(|| x.im.cmp(&y.im))
                .then_with(|| x.float.cmp(&y.float)),
        ),
        (Node::Sym(x), Node::Sym(y)) => Some(x.cmp(y)),
        (Node::Const(x), Node::Const(y)) => Some(x.cmp(y)),
        (Node::Bool(x), Node::Bool(y)) => Some(x.cmp(y)),
        (Node::Add(x), Node::Add(y)) | (Node::Mul(x), Node::Mul(y)) => seq(x, y),
        (Node::Fn(f, x), Node::Fn(g, y)) => match f.cmp(g) {
            Ordering::Equal => seq(x, y),
            o => Some(o),
        },
        (Node::Logic(p, x), Node::Logic(q, y)) => match p.cmp(q) {
            Ordering::Equal => seq(x, y),
            o => Some(o),
        },
        (Node::Pow(a1, b1), Node::Pow(a2, b2)) => pair(a1, a2, b1, b2),
        (Node::Rel(p, a1, b1), Node::Rel(q, a2, b2)) => match p.cmp(q) {
            Ordering::Equal => pair(a1, a2, b1, b2),
            o => Some(o),
        },
        _ => Some(Ordering::Equal),
    }
}

fn push_rev<'a>(stack: &mut Vec<(&'a Expr, &'a Expr)>, x: &'a [Expr], y: &'a [Expr]) -> Ordering {
    let c = x.len().cmp(&y.len());
    if c == Ordering::Equal {
        stack.extend(x.iter().zip(y.iter()).rev());
    }
    c
}

// ---------------------------------------------------------------------------------------------------
// Canonical constructors

fn check_nodes<'a>(
    items: impl IntoIterator<Item = &'a Expr>,
    lim: &Limits,
) -> Result<(), SymError> {
    let total = items
        .into_iter()
        .fold(1usize, |s, e| s.saturating_add(e.size()));
    if total > lim.max_nodes {
        return Err(SymError::TooManyNodes {
            limit: lim.max_nodes,
        });
    }
    Ok(())
}

/// `(coefficient, rest)` of a term: `3*x*y` -> `(3, x*y)`, `x` -> `(1, x)`.
pub fn split_coeff(t: &Expr) -> (Number, Expr) {
    if let Node::Mul(v) = t.node()
        && let Some(c) = v.first().and_then(Expr::as_number)
    {
        let rest = if v.len() == 2 {
            v[1].clone()
        } else {
            Expr::from_node(Node::Mul(v[1..].to_vec()))
        };
        return (c.clone(), rest);
    }
    (Number::one(), t.clone())
}

/// `c * key` for a canonical non-number `key` without a coefficient.
fn scale(c: Number, key: Expr) -> Expr {
    if c.is_one() {
        return key;
    }
    if c.is_zero() {
        return Expr::int(0);
    }
    let mut v = vec![Expr::num(c)];
    match key.node() {
        Node::Mul(f) => v.extend(f.iter().cloned()),
        _ => v.push(key),
    }
    Expr::from_node(Node::Mul(v))
}

fn has_inf_factor(key: &Expr) -> bool {
    match key.node() {
        Node::Mul(v) => v.iter().any(|f| f.is_const(Const::Inf)),
        _ => false,
    }
}

/// Sum of terms with numeric folding, like-term merge and MATLAB-double Inf/NaN rules.
pub fn try_add_all(terms: &[Expr], lim: &Limits) -> Result<Expr, SymError> {
    check_nodes(terms, lim)?;
    let mut flat: Vec<&Expr> = Vec::with_capacity(terms.len());
    for t in terms {
        match t.node() {
            Node::Add(v) => flat.extend(v.iter()),
            _ => flat.push(t),
        }
    }
    let mut num = Number::zero();
    let (mut inf_pos, mut inf_neg) = (false, false);
    let mut keyed: Vec<(Expr, Number)> = Vec::new();
    for t in flat {
        match t.node() {
            Node::Num(n) => num = num.add(n),
            Node::Const(Const::NaN) => return Ok(Expr::nan()),
            Node::Const(Const::Inf) => inf_pos = true,
            _ => {
                let (c, key) = split_coeff(t);
                if key.is_const(Const::Inf) && c.is_real() {
                    if c.is_negative() {
                        inf_neg = true;
                    } else {
                        inf_pos = true;
                    }
                } else {
                    keyed.push((key, c));
                }
            }
        }
    }
    if inf_pos && inf_neg {
        return Ok(Expr::nan());
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out: Vec<Expr> = Vec::with_capacity(keyed.len() + 1);
    let mut it = keyed.into_iter().peekable();
    while let Some((key, mut c)) = it.next() {
        while let Some((k2, _)) = it.peek() {
            if *k2 != key {
                break;
            }
            if let Some((_, c2)) = it.next() {
                c = c.add(&c2);
            }
        }
        if has_inf_factor(&key) && c.is_real() {
            // c*x*Inf: like MATLAB doubles, Inf*x - Inf*x = NaN and 2*Inf*x = Inf*x.
            match c.sign() {
                Some(0) => return Ok(Expr::nan()),
                Some(s) => c = Number::int(i64::from(s)),
                None => {}
            }
        }
        if !c.is_zero() {
            out.push(scale(c, key));
        }
    }
    if inf_pos || inf_neg {
        out.push(if inf_pos {
            Expr::inf()
        } else {
            Expr::neg_inf()
        });
        // Inf + 1i keeps the imaginary part, like MATLAB doubles.
        if !num.im.is_zero() {
            out.push(Expr::num(Number::i().mul(&Number::real(num.im.clone()))));
        }
    } else if !num.is_zero() || out.is_empty() {
        out.push(Expr::num(num));
    }
    // A merged coefficient of 1 on a sum key (2*(x + y) - (x + y)) leaves a nested Add: flatten again.
    if out.iter().any(|t| matches!(t.node(), Node::Add(_))) {
        return try_add_all(&out, lim);
    }
    if out.len() == 1 {
        return Ok(out.pop().unwrap_or_else(|| Expr::int(0)));
    }
    out.sort();
    Ok(Expr::from_node(Node::Add(out)))
}

/// `(base, exponent)` of a factor: `x^2` -> `(x, 2)`, `x` -> `(x, 1)`.
fn base_exp(f: &Expr) -> (Expr, Expr) {
    match f.node() {
        Node::Pow(b, e) => (b.clone(), e.clone()),
        _ => (f.clone(), Expr::int(1)),
    }
}

/// Builds a canonical product from a coefficient and non-number factors with distinct bases.
fn make_mul(coeff: Number, mut factors: Vec<Expr>, inf: bool) -> Expr {
    if inf {
        factors.push(Expr::inf());
    }
    if factors.is_empty() {
        return Expr::num(coeff);
    }
    if coeff.is_zero() {
        return Expr::int(0);
    }
    factors.sort();
    if coeff.is_one() {
        if factors.len() == 1 {
            return factors.pop().unwrap_or_else(|| Expr::int(1));
        }
        return Expr::from_node(Node::Mul(factors));
    }
    let mut v = Vec::with_capacity(factors.len() + 1);
    v.push(Expr::num(coeff));
    v.extend(factors);
    Expr::from_node(Node::Mul(v))
}

/// Product of factors with numeric folding, equal-base merge and MATLAB-double Inf/NaN rules.
pub fn try_mul_all(factors: &[Expr], lim: &Limits) -> Result<Expr, SymError> {
    check_nodes(factors, lim)?;
    let mut work: Vec<Expr> = factors.to_vec();
    for _pass in 0..8 {
        let mut flat: Vec<Expr> = Vec::with_capacity(work.len());
        for f in &work {
            match f.node() {
                Node::Mul(v) => flat.extend(v.iter().cloned()),
                _ => flat.push(f.clone()),
            }
        }
        let mut coeff = Number::one();
        let mut has_inf = false;
        let mut others: Vec<(Expr, Expr, Expr)> = Vec::new(); // (base, exp, original)
        for f in flat {
            match f.node() {
                Node::Num(n) => coeff = coeff.mul(n),
                Node::Const(Const::NaN) => return Ok(Expr::nan()),
                Node::Const(Const::Inf) => has_inf = true,
                _ => {
                    let (b, e) = base_exp(&f);
                    others.push((b, e, f));
                }
            }
        }
        if has_inf {
            if coeff.is_zero() {
                return Ok(Expr::nan());
            }
            if let Some(s) = coeff.sign() {
                coeff = Number::int(i64::from(s));
            }
        }
        if coeff.is_zero() {
            return Ok(Expr::int(0));
        }
        others.sort_by(|a, b| a.0.cmp(&b.0));
        let mut result: Vec<Expr> = Vec::with_capacity(others.len());
        let mut again = false;
        let mut it = others.into_iter().peekable();
        while let Some((base, exp, orig)) = it.next() {
            let mut exps = vec![exp];
            while let Some((b2, _, _)) = it.peek() {
                if *b2 != base {
                    break;
                }
                if let Some((_, e2, _)) = it.next() {
                    exps.push(e2);
                }
            }
            if exps.len() == 1 {
                result.push(orig);
                continue;
            }
            let e = try_add_all(&exps, lim)?;
            let p = try_pow(&base, &e, lim)?;
            match p.node() {
                Node::Num(n) => coeff = coeff.mul(n),
                Node::Mul(_) | Node::Const(Const::Inf) | Node::Const(Const::NaN) => {
                    again = true;
                    result.push(p);
                }
                _ => {
                    // (x^2)^(1/2) * (x^2)^(1/2) = x^2 has the new base x: group it again.
                    if base_exp(&p).0 != base {
                        again = true;
                    }
                    result.push(p);
                }
            }
        }
        if coeff.is_zero() && !has_inf {
            return Ok(Expr::int(0));
        }
        if !again {
            return Ok(make_mul(coeff, result, has_inf));
        }
        work = result;
        work.push(Expr::num(coeff));
        if has_inf {
            work.push(Expr::inf());
        }
    }
    // Did not settle after 8 passes (not expected): keep a flat product.
    let mut v = work;
    v.sort();
    Ok(Expr::from_node(Node::Mul(v)))
}

fn raw_pow(b: &Expr, e: &Expr) -> Expr {
    Expr::from_node(Node::Pow(b.clone(), e.clone()))
}

/// `b^e` with the automatic rules: x^0 = 1, x^1 = x, 1^x = 1, numeric folding, rational powers of
/// rationals reduced, (x^a)^n = x^(a*n) and (2*x*y)^n distributed for integer n, E^x = exp(x),
/// Inf/NaN like MATLAB doubles.
pub fn try_pow(b: &Expr, e: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    check_nodes([b, e], lim)?;
    // c7: a vpa float base or exponent gives a float power at the larger precision; this runs
    // before the exact shortcuts so `2^vpa(3)` and `vpa(2,5)^vpa(3,50)` stay floats.
    if let (Some(bn), Some(en)) = (b.as_number(), e.as_number())
        && let Some(d) = bn.float.max(en.float)
    {
        return crate::float::pow_numbers(bn, en, d, lim);
    }
    if e.is_zero() {
        return Ok(Expr::int(1));
    }
    if e.is_one() {
        return Ok(b.clone());
    }
    if b.is_one() {
        return Ok(Expr::int(1));
    }
    if b.is_nan() || e.is_nan() {
        return Ok(Expr::nan());
    }
    if b.is_const(Const::E) {
        return Ok(Expr::func(Func::Exp, vec![e.clone()]));
    }
    let en = e.as_number();
    let n_int = en.and_then(Number::to_ibig);
    if let (Some(bn), Some(en)) = (b.as_number(), en) {
        if let Some(n) = &n_int {
            return Ok(match bn.pow_int(n, lim)? {
                Some(v) => Expr::num(v),
                None => Expr::inf(),
            });
        }
        if bn.is_real() && en.is_real() {
            return rational_power(bn, &en.re, lim);
        }
        return Ok(raw_pow(b, e));
    }
    if let (Some(s), Some(en)) = (b.inf_sign(), en)
        && let Some(es) = en.sign()
    {
        if es < 0 {
            return Ok(Expr::int(0));
        }
        if s > 0 {
            return Ok(Expr::inf());
        }
        if let Some(n) = &n_int {
            let odd = (n % IBig::from(2)) != IBig::ZERO;
            return Ok(if odd { Expr::neg_inf() } else { Expr::inf() });
        }
        return Ok(raw_pow(b, e));
    }
    if let (Some(bn), Some(s)) = (b.as_number(), e.inf_sign())
        && let Some(bs) = bn.sign()
        && bs >= 0
    {
        let big = bn.re > RBig::ONE;
        return Ok(if big == (s > 0) {
            Expr::inf()
        } else {
            Expr::int(0)
        });
    }
    if n_int.is_some() {
        match b.node() {
            Node::Pow(c, a) => {
                let ae = try_mul_all(&[a.clone(), e.clone()], lim)?;
                return try_pow(c, &ae, lim);
            }
            Node::Mul(v) => {
                let mut parts = Vec::with_capacity(v.len());
                for f in v {
                    parts.push(try_pow(f, e, lim)?);
                }
                return try_mul_all(&parts, lim);
            }
            _ => {}
        }
    }
    Ok(raw_pow(b, e))
}

/// `r^(p/q)` for real rationals `r`, non-integer exponent: `8^(1/3) = 2`, `12^(1/2) = 2*3^(1/2)`,
/// `(4/9)^(1/2) = 2/3`, `(-4)^(1/2) = 2i`, `2^(-1/2) = 2^(1/2)/2`, `(-8)^(1/3) = 2*(-1)^(1/3)`.
fn rational_power(r: &Number, e: &RBig, lim: &Limits) -> Result<Expr, SymError> {
    let p = e.numerator().clone();
    let q = e.denominator().clone();
    if r.is_zero() {
        return Ok(if p > IBig::ZERO {
            Expr::int(0)
        } else {
            Expr::inf()
        });
    }
    let qs: usize = match usize::try_from(&q) {
        Ok(v) if v as u64 <= lim.max_pow_exp => v,
        _ => {
            return Ok(raw_pow(
                &Expr::num(r.clone()),
                &Expr::num(Number::real(e.clone())),
            ));
        }
    };
    let qi = IBig::from(q.clone());
    let mut coeff = Number::one();
    let mut factors: Vec<Expr> = Vec::new();
    let (num, den) = (r.re.numerator().clone(), r.re.denominator().clone());
    let negative = num < IBig::ZERO;
    // (n/d)^(p/q) = (n*d^(q-1))^(p/q) * d^(-p): one radical with an integer base, like SymPy
    // (sqrt(2/3) = sqrt(6)/3).
    let mut base_int = num.unsigned_abs_ubig();
    if den != UBig::ONE {
        let d = Number::from_ibig(IBig::from(den.clone()));
        let dq = d
            .pow_int(&IBig::from(qs - 1), lim)?
            .and_then(|v| v.to_ibig());
        let dp = d.pow_int(&-p.clone(), lim)?;
        if let (Some(dq), Some(dp)) = (dq, dp) {
            base_int *= dq.unsigned_abs_ubig();
            coeff = coeff.mul(&dp);
        }
    }
    let parts: [(UBig, IBig); 1] = [(base_int, p.clone())];
    for (base, pe) in parts {
        if base == UBig::ONE {
            continue;
        }
        let (a, b) = root_split(&base, qs, lim.trial_division_bound);
        if a != UBig::ONE
            && let Some(v) = Number::from_ibig(IBig::from(a)).pow_int(&pe, lim)?
        {
            coeff = coeff.mul(&v);
        }
        if b != UBig::ONE {
            // pe/q = k + rem/q with 0 < rem < q.
            let k = floor_div(&pe, &qi);
            let rem = &pe - &k * &qi;
            let bn = Number::from_ibig(IBig::from(b));
            if let Some(v) = bn.pow_int(&k, lim)? {
                coeff = coeff.mul(&v);
            }
            if rem != IBig::ZERO {
                let ex = Number::real(RBig::from_parts(rem, q.clone()));
                factors.push(raw_pow(&Expr::num(bn), &Expr::num(ex)));
            }
        }
    }
    if negative {
        // (-1)^(p/q) with the exponent reduced into [0, 2).
        let two_q = &qi * IBig::from(2);
        let m = &p - floor_div(&p, &two_q) * &two_q; // 0 <= m < 2q
        if qs == 2 {
            // i^m
            let unit = Number::i().pow_int(&m, lim)?.unwrap_or_else(Number::one);
            coeff = coeff.mul(&unit);
        } else {
            let mut m = m;
            if m >= qi {
                coeff = coeff.neg();
                m -= &qi;
            }
            if m != IBig::ZERO {
                let ex = Number::real(RBig::from_parts(m, q.clone()));
                factors.push(raw_pow(&Expr::int(-1), &Expr::num(ex)));
            }
        }
    }
    Ok(make_mul(coeff, factors, false))
}

fn floor_div(a: &IBig, b: &IBig) -> IBig {
    let q = a / b;
    if (a % b != IBig::ZERO) && ((*a < IBig::ZERO) != (*b < IBig::ZERO)) {
        q - IBig::ONE
    } else {
        q
    }
}

trait UnsignedAbsUbig {
    fn unsigned_abs_ubig(&self) -> UBig;
}

impl UnsignedAbsUbig for IBig {
    fn unsigned_abs_ubig(&self) -> UBig {
        use dashu_int::ops::UnsignedAbs;
        self.clone().unsigned_abs()
    }
}

pub fn try_add(a: &Expr, b: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    try_add_all(&[a.clone(), b.clone()], lim)
}
pub fn try_sub(a: &Expr, b: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    let nb = try_mul_all(&[Expr::int(-1), b.clone()], lim)?;
    try_add_all(&[a.clone(), nb], lim)
}
pub fn try_mul(a: &Expr, b: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    try_mul_all(&[a.clone(), b.clone()], lim)
}
pub fn try_div(a: &Expr, b: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    let rb = try_pow(b, &Expr::int(-1), lim)?;
    try_mul_all(&[a.clone(), rb], lim)
}

fn or_raw(r: Result<Expr, SymError>, raw: impl FnOnce() -> Expr) -> Expr {
    r.unwrap_or_else(|_| raw())
}

pub fn add_all(terms: &[Expr]) -> Expr {
    or_raw(try_add_all(terms, &Limits::default()), || {
        Expr::from_node(Node::Add(terms.to_vec()))
    })
}
pub fn mul_all(factors: &[Expr]) -> Expr {
    or_raw(try_mul_all(factors, &Limits::default()), || {
        Expr::from_node(Node::Mul(factors.to_vec()))
    })
}
pub fn add(a: &Expr, b: &Expr) -> Expr {
    add_all(&[a.clone(), b.clone()])
}
pub fn neg(a: &Expr) -> Expr {
    mul_all(&[Expr::int(-1), a.clone()])
}
pub fn sub(a: &Expr, b: &Expr) -> Expr {
    add(a, &neg(b))
}
pub fn mul(a: &Expr, b: &Expr) -> Expr {
    mul_all(&[a.clone(), b.clone()])
}
pub fn pow(b: &Expr, e: &Expr) -> Expr {
    or_raw(try_pow(b, e, &Limits::default()), || raw_pow(b, e))
}
pub fn div(a: &Expr, b: &Expr) -> Expr {
    mul(a, &pow(b, &Expr::int(-1)))
}

macro_rules! bin_op {
    ($tr:ident, $m:ident, $f:ident) => {
        impl std::ops::$tr<&Expr> for &Expr {
            type Output = Expr;
            fn $m(self, rhs: &Expr) -> Expr {
                $f(self, rhs)
            }
        }
        impl std::ops::$tr<Expr> for Expr {
            type Output = Expr;
            fn $m(self, rhs: Expr) -> Expr {
                $f(&self, &rhs)
            }
        }
    };
}

bin_op!(Add, add, add);
bin_op!(Sub, sub, sub);
bin_op!(Mul, mul, mul);
bin_op!(Div, div, div);

impl std::ops::Neg for &Expr {
    type Output = Expr;
    fn neg(self) -> Expr {
        neg(self)
    }
}
impl std::ops::Neg for Expr {
    type Output = Expr;
    fn neg(self) -> Expr {
        neg(&self)
    }
}
