//! MATLAB display form of one `Expr` (docs/ref/symbolic-engine.md "Display").
//!
//! Pinned by public doc pages (see the task spec): `x^2 + 2*x + 1`, `x/2`, `-x`, `(2*x)/3`, `x^2/2`,
//! `1/(x + 1)`, `-1/(x + 1)`, `2^(1/2)`, `(x + 1)^2`, `1/x^2`, `exp(1)`, `pi/2`, `(3*pi)/4`,
//! `sin(x)^2`, `3 + 2i`, `2i`, `-1i`, `1/3`, `Inf`, `-Inf`, `NaN`, `a*b*c`, `f(x)`, `x == 1`.
//!
//! Rules chosen here for shapes not pinned above:
//! - Sum terms: descending total degree (sum of numeric exponents of symbols; `1/x` has degree -1,
//!   `x^(1/2)` 1/2), then terms whose factors are all powers of symbols before terms with other factors
//!   (functions, constants, compound bases), then lex order of the exponent vector over variable names
//!   (`x^2 + x*y + y^2`), then the structural order; numbers last.
//! - If the first term is negative and some term is not, the first non-negative term moves to the front
//!   (`1 - x`, `2*x - x^2 - 1`); if all terms are negative the sum starts with `- ` (`- x - 1`).
//! - Negative terms after the first print as ` - ` + the negated term; a complex number term prints as
//!   its own text (`x + 3 + 2i`, `x - 3 + 2i`).
//! - Product: coefficient numerator first, then constants (`pi`), symbol powers by name, the rest by
//!   structural order; a non-real coefficient prints last (`x*1i`, `x*(3 + 2i)`). Factors with negative
//!   numeric exponents go to the denominator. A numerator with more than one factor is parenthesised
//!   when there is a denominator (`(2*x)/3`), as is a denominator with more than one factor
//!   (`x/(2*y)`). Negative real coefficient: leading `-` (`-x/2`, `-(2*x)/3`).
//! - Imaginary rationals: `1i/2`, `1/2 + 3i/2`. Pure-imaginary numbers inside products and powers keep
//!   their text (`x*2i`); as a power base or exponent they are parenthesised.
//! - Powers: base parenthesised unless a symbol, constant, function or non-negative integer; exponent
//!   parenthesised unless a symbol, constant, function or non-negative integer (`x^(1/2)`, `x^(y + 1)`).
//!   A power with a negative numeric exponent prints as a quotient (`1/x^2`, `1/x^(1/2)`).
//! - Functions `name(a, b)`; `E` prints `exp(1)`. Relations `a == b`, `a ~= b`, `a < b`, ...; logic
//!   `a & b`, `a | b`, `~a`, `xor(a, b)`; booleans `symtrue` / `symfalse`.
//!
//! The walk is iterative (explicit task stack), so very deep trees print without stack overflow.

use std::cmp::Ordering;

use dashu_int::ops::{BitTest, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::expr::{Const, Expr, LogicOp, Node, split_coeff, try_add_all, try_mul_all, try_pow};
use crate::num::{Number, number_to_matlab};
use crate::symfun::Prefs;

const P_OR: u8 = 1;
const P_AND: u8 = 2;
const P_REL: u8 = 3;
const P_ADD: u8 = 4;
const P_NEG: u8 = 5;
const P_MUL: u8 = 6;
const P_POW: u8 = 8;
const P_ATOM: u8 = 10;

enum Task {
    Text(String),
    Visit(Expr, u8),
}

fn t(s: &str) -> Task {
    Task::Text(s.to_string())
}

/// MATLAB display text of `e`.
pub fn to_matlab(e: &Expr) -> String {
    render_matlab(e, false)
}

pub(crate) fn render_matlab(e: &Expr, fp_short: bool) -> String {
    let mut out = String::new();
    let mut stack = vec![Task::Visit(e.clone(), 0)];
    while let Some(task) = stack.pop() {
        match task {
            Task::Text(s) => out.push_str(&s),
            Task::Visit(e, min) => {
                let mut items = expand(&e, fp_short);
                if prec(&e, fp_short) < min {
                    items.insert(0, t("("));
                    items.push(t(")"));
                }
                stack.extend(items.into_iter().rev());
            }
        }
    }
    out
}

fn fmt_num(n: &Number, fp_short: bool) -> String {
    if fp_short && n.float.is_some() {
        short_number_to_matlab(n)
    } else {
        number_to_matlab(n)
    }
}

fn num_prec(n: &Number, fp_short: bool) -> u8 {
    if !n.is_real() {
        if !n.re.is_zero() {
            return P_ADD;
        }
        return if n.im < RBig::ZERO { P_NEG } else { P_MUL };
    }
    if n.is_negative() {
        P_NEG
    } else if (fp_short && n.float.is_some()) || n.re.is_int() || n.float.is_some() {
        P_ATOM
    } else {
        P_MUL
    }
}

fn neg_exponent(e: &Expr) -> Option<Number> {
    match e.node() {
        Node::Pow(_, x) => x.as_number().filter(|n| n.is_negative()).map(Number::neg),
        _ => None,
    }
}

fn prec(e: &Expr, fp_short: bool) -> u8 {
    match e.node() {
        Node::Num(n) => num_prec(n, fp_short),
        Node::Sym(_) | Node::Const(_) | Node::Fn(..) | Node::Bool(_) => P_ATOM,
        Node::Add(_) => P_ADD,
        Node::Mul(_) => {
            if coeff_negative(&split_coeff(e).0) {
                P_NEG
            } else {
                P_MUL
            }
        }
        Node::Pow(..) => {
            if neg_exponent(e).is_some() {
                P_MUL
            } else {
                P_POW
            }
        }
        Node::Rel(..) => P_REL,
        Node::Logic(LogicOp::And, _) => P_AND,
        Node::Logic(LogicOp::Or, _) => P_OR,
        Node::Logic(LogicOp::Not, _) => P_NEG,
        Node::Logic(LogicOp::Xor, _) => P_ATOM,
    }
}

fn expand(e: &Expr, fp_short: bool) -> Vec<Task> {
    match e.node() {
        Node::Num(n) => vec![Task::Text(fmt_num(n, fp_short))],
        Node::Sym(s) => vec![t(s)],
        Node::Const(c) => vec![t(match c {
            Const::Pi => "pi",
            Const::E => "exp(1)",
            Const::Inf => "Inf",
            Const::NaN => "NaN",
        })],
        Node::Bool(b) => vec![t(if *b { "symtrue" } else { "symfalse" })],
        Node::Fn(f, args) => call_tasks(f.name(), args),
        Node::Rel(op, a, b) => vec![
            Task::Visit(a.clone(), P_REL + 1),
            Task::Text(format!(" {} ", op.symbol())),
            Task::Visit(b.clone(), P_REL + 1),
        ],
        Node::Logic(op, args) => match op {
            LogicOp::Xor => call_tasks("xor", args),
            LogicOp::Not => {
                let mut v = vec![t("~")];
                v.extend(args.iter().map(|a| Task::Visit(a.clone(), P_ATOM)));
                v
            }
            LogicOp::And | LogicOp::Or => {
                let (sep, p) = if *op == LogicOp::And {
                    (" & ", P_AND)
                } else {
                    (" | ", P_OR)
                };
                let mut v = Vec::new();
                for (k, a) in args.iter().enumerate() {
                    if k > 0 {
                        v.push(t(sep));
                    }
                    v.push(Task::Visit(a.clone(), p + 1));
                }
                v
            }
        },
        Node::Add(terms) => add_tasks(terms, fp_short),
        Node::Mul(_) | Node::Pow(..) => {
            if let Node::Pow(b, x) = e.node()
                && neg_exponent(e).is_none()
            {
                return vec![
                    Task::Visit(b.clone(), P_POW + 1),
                    t("^"),
                    Task::Visit(x.clone(), P_ATOM),
                ];
            }
            mul_tasks(e, fp_short)
        }
    }
}

fn call_tasks(name: &str, args: &[Expr]) -> Vec<Task> {
    let mut v = vec![Task::Text(format!("{name}("))];
    for (k, a) in args.iter().enumerate() {
        if k > 0 {
            v.push(t(", "));
        }
        v.push(Task::Visit(a.clone(), 0));
    }
    v.push(t(")"));
    v
}

fn is_negative_term(e: &Expr) -> bool {
    match e.node() {
        Node::Num(n) => n.is_negative(),
        _ => coeff_negative(&split_coeff(e).0),
    }
}

/// Real negative, or pure imaginary with a negative imaginary part (printed with a leading `-`).
fn coeff_negative(c: &Number) -> bool {
    c.is_negative() || (c.re.is_zero() && c.im < RBig::ZERO)
}

fn add_tasks(terms: &[Expr], fp_short: bool) -> Vec<Task> {
    if terms.is_empty() {
        return vec![t("0")];
    }
    let mut keyed: Vec<(TermKey, &Expr)> = terms.iter().map(|e| (term_key(e), e)).collect();
    keyed.sort_by(|a, b| term_order(&a.0, a.1, &b.0, b.1));
    let mut sorted: Vec<&Expr> = keyed.into_iter().map(|(_, e)| e).collect();
    if is_negative_term(sorted[0])
        && let Some(k) = sorted.iter().position(|x| !is_negative_term(x))
    {
        let first = sorted.remove(k);
        sorted.insert(0, first);
    }
    let mut v = Vec::new();
    for (k, term) in sorted.into_iter().enumerate() {
        if let Node::Num(n) = term.node()
            && !n.is_real()
        {
            let s = fmt_num(n, fp_short);
            match (k, s.strip_prefix('-')) {
                (0, _) => v.push(Task::Text(s)),
                (_, Some(rest)) => v.push(Task::Text(format!(" - {rest}"))),
                (_, None) => v.push(Task::Text(format!(" + {s}"))),
            }
            continue;
        }
        if is_negative_term(term) {
            v.push(t(if k == 0 { "- " } else { " - " }));
            v.push(Task::Visit(crate::expr::neg(term), P_ADD + 1));
        } else {
            if k > 0 {
                v.push(t(" + "));
            }
            v.push(Task::Visit(term.clone(), P_ADD + 1));
        }
    }
    v
}

struct TermKey {
    is_num: bool,
    degree: RBig,
    nonpoly: bool,
    monomial: Vec<(String, RBig)>,
}

fn term_key(e: &Expr) -> TermKey {
    if e.as_number().is_some() {
        return TermKey {
            is_num: true,
            degree: RBig::ZERO,
            nonpoly: false,
            monomial: Vec::new(),
        };
    }
    let (_, rest) = split_coeff(e);
    let factors: Vec<Expr> = match rest.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![rest.clone()],
    };
    let mut degree = RBig::ZERO;
    let mut nonpoly = false;
    let mut monomial = Vec::new();
    for f in &factors {
        match f.node() {
            Node::Sym(s) => {
                degree += RBig::ONE;
                monomial.push((s.to_string(), RBig::ONE));
            }
            Node::Pow(b, x) => match (b.node(), x.as_number()) {
                (Node::Sym(s), Some(n)) if n.is_real() => {
                    degree += &n.re;
                    monomial.push((s.to_string(), n.re.clone()));
                }
                _ => nonpoly = true,
            },
            _ => nonpoly = true,
        }
    }
    monomial.sort_by(|a, b| a.0.cmp(&b.0));
    TermKey {
        is_num: false,
        degree,
        nonpoly,
        monomial,
    }
}

fn exponent_of<'a>(m: &'a [(String, RBig)], name: &str) -> Option<&'a RBig> {
    m.iter().find(|(n, _)| n == name).map(|(_, e)| e)
}

fn term_order(ka: &TermKey, a: &Expr, kb: &TermKey, b: &Expr) -> Ordering {
    ka.is_num
        .cmp(&kb.is_num)
        .then_with(|| kb.degree.cmp(&ka.degree))
        .then_with(|| ka.nonpoly.cmp(&kb.nonpoly))
        .then_with(|| {
            let mut names: Vec<&str> = ka
                .monomial
                .iter()
                .chain(kb.monomial.iter())
                .map(|(n, _)| n.as_str())
                .collect();
            names.sort_unstable();
            names.dedup();
            for n in names {
                let ea = exponent_of(&ka.monomial, n).cloned().unwrap_or(RBig::ZERO);
                let eb = exponent_of(&kb.monomial, n).cloned().unwrap_or(RBig::ZERO);
                let c = eb.cmp(&ea);
                if c != Ordering::Equal {
                    return c;
                }
            }
            Ordering::Equal
        })
        .then_with(|| split_coeff(a).1.cmp(&split_coeff(b).1))
        .then_with(|| a.cmp(b))
}

/// Display order of numerator factors: constants, symbol powers by name, the rest structurally.
fn factor_order(a: &Expr, b: &Expr) -> Ordering {
    fn class(e: &Expr) -> (u8, Option<String>) {
        match e.node() {
            Node::Const(_) => (0, None),
            Node::Sym(s) => (1, Some(s.to_string())),
            Node::Pow(b, _) => match b.node() {
                Node::Sym(s) => (1, Some(s.to_string())),
                _ => (2, None),
            },
            _ => (2, None),
        }
    }
    class(a).cmp(&class(b)).then_with(|| a.cmp(b))
}

fn mul_tasks(e: &Expr, fp_short: bool) -> Vec<Task> {
    let (mut c, rest) = match e.node() {
        Node::Pow(..) => (Number::one(), vec![e.clone()]),
        _ => {
            let (c, r) = split_coeff(e);
            let v = match r.node() {
                Node::Mul(v) => v.clone(),
                _ => vec![r],
            };
            (c, v)
        }
    };
    let negative = c.is_negative();
    if negative {
        c = c.neg();
    }
    let mut num_f: Vec<Expr> = Vec::new();
    let mut den_f: Vec<Expr> = Vec::new();
    for f in rest {
        match (neg_exponent(&f), f.node()) {
            (Some(pe), Node::Pow(b, _)) => {
                if pe.is_one() {
                    den_f.push(b.clone());
                } else {
                    den_f.push(Expr::from_node(Node::Pow(b.clone(), Expr::num(pe))));
                }
            }
            _ => num_f.push(f),
        }
    }
    num_f.sort_by(factor_order);
    den_f.sort_by(factor_order);
    let mut complex_tail: Option<Number> = None;
    let mut negative = negative;
    if !c.is_real() {
        if c.re.is_zero() && fp_short {
            if c.im < RBig::ZERO {
                negative = !negative;
                c = c.neg();
            }
            complex_tail = Some(c);
            c = Number::one();
        } else if c.re.is_zero() && c.float.is_none() {
            // (p/q)i: sign and denominator like a real coefficient, `|p|i` printed last.
            let im = c.im.clone();
            if im < RBig::ZERO {
                negative = !negative;
            }
            let pa = RBig::from(IBig::from(im.numerator().clone().unsigned_abs()));
            complex_tail = Some(Number::new(RBig::ZERO, pa));
            c = Number::real(RBig::from_parts(IBig::ONE, im.denominator().clone()));
        } else {
            complex_tail = Some(c);
            c = Number::one();
        }
    }
    let mut num_items: Vec<Task> = Vec::new();
    let mut num_count = 0usize;
    let mut p = Number::real(RBig::from(c.re.numerator().clone()));
    let mut q = Number::real(RBig::from(IBig::from(c.re.denominator().clone())));
    // c7 / p2: a vpa float coefficient (or any non-integer rational in FloatingPointOutput mode)
    // prints whole (`2.5*x`, `0.3333*x`, not `(5*x)/2`, `x/3`).
    if c.float.is_some() || (fp_short && !c.re.is_int()) {
        p = c.clone();
        q = Number::one();
    }
    if !p.is_one() || (num_f.is_empty() && complex_tail.is_none()) {
        num_items.push(Task::Text(fmt_num(&p, fp_short)));
        num_count += 1;
    }
    for f in num_f {
        if num_count > 0 {
            num_items.push(t("*"));
        }
        num_items.push(Task::Visit(f, P_MUL));
        num_count += 1;
    }
    if let Some(z) = complex_tail {
        if num_count > 0 {
            num_items.push(t("*"));
        }
        let s = fmt_num(&z, fp_short);
        if z.re.is_zero() && z.im > RBig::ZERO {
            num_items.push(Task::Text(s));
        } else {
            num_items.push(Task::Text(format!("({s})")));
        }
        num_count += 1;
    }
    let mut den_items: Vec<Task> = Vec::new();
    let mut den_count = 0usize;
    if !q.is_one() {
        den_items.push(Task::Text(fmt_num(&q, fp_short)));
        den_count += 1;
    }
    for f in den_f {
        if den_count > 0 {
            den_items.push(t("*"));
        }
        den_items.push(Task::Visit(f, P_MUL + 1));
        den_count += 1;
    }
    let mut v = Vec::new();
    if negative {
        v.push(t("-"));
    }
    if den_count == 0 {
        v.extend(num_items);
        return v;
    }
    if num_count > 1 {
        v.push(t("("));
        v.extend(num_items);
        v.push(t(")"));
    } else {
        v.extend(num_items);
    }
    v.push(t("/"));
    if den_count > 1 {
        v.push(t("("));
        v.extend(den_items);
        v.push(t(")"));
    } else {
        v.extend(den_items);
    }
    v
}

/// MATLAB display rows of a sym array: a scalar is its text; a row vector `[x, y, 1]`; a matrix one
/// `[a, b]` line per row with columns right-aligned to the widest entry; empty arrays
/// `Empty sym: 0-by-1`; N-D arrays page by page (`(:,:,1) =`, blank line, rows, blank line).
pub fn array_rows(a: &crate::array::SymArray) -> Vec<String> {
    if a.is_empty() {
        let d: Vec<String> = a.dims.iter().map(|v| v.to_string()).collect();
        return vec![format!("Empty sym: {}", d.join("-by-"))];
    }
    if a.is_scalar() {
        return vec![to_matlab(&a.data[0])];
    }
    let (r, c) = (a.dims[0], a.dims[1]);
    let page = r * c;
    let pages = a.numel() / page.max(1);
    let mut out = Vec::new();
    for p in 0..pages {
        if pages > 1 {
            if p > 0 {
                out.push(String::new());
            }
            let mut sub = Vec::new();
            let mut k = p;
            for &d in &a.dims[2..] {
                sub.push((k % d + 1).to_string());
                k /= d;
            }
            out.push(format!("(:,:,{}) =", sub.join(",")));
            out.push(String::new());
        }
        let texts: Vec<String> = a.data[p * page..(p + 1) * page]
            .iter()
            .map(to_matlab)
            .collect();
        let widths: Vec<usize> = (0..c)
            .map(|j| {
                if r == 1 {
                    0
                } else {
                    (0..r)
                        .map(|i| texts[i + j * r].chars().count())
                        .max()
                        .unwrap_or(0)
                }
            })
            .collect();
        for i in 0..r {
            let cells: Vec<String> = (0..c)
                .map(|j| format!("{:>w$}", texts[i + j * r], w = widths[j]))
                .collect();
            out.push(format!("[{}]", cells.join(", ")));
        }
    }
    out
}

// ---- p2 stage 5: sympref FloatingPointOutput and AbbreviateOutput display formatting

/// Character threshold above which `AbbreviateOutput = true` shortens a single 1-D expression.
const ABBREV_EXPR_CHARS: usize = 500;
/// Prefix/suffix character budgets for abbreviated 1-D expressions.
const ABBREV_HEAD_CHARS: usize = 240;
const ABBREV_TAIL_CHARS: usize = 120;
/// Row / column / page limits above which `AbbreviateOutput = true` abbreviates arrays.
const ABBREV_MAX_ROWS: usize = 25;
const ABBREV_MAX_COLS: usize = 25;
const ABBREV_MAX_PAGES: usize = 5;
const ABBREV_KEEP_HEAD: usize = 10;
const ABBREV_KEEP_TAIL: usize = 5;

fn pow10_u(k: usize) -> UBig {
    UBig::from(10u8).pow(k)
}

fn ge_scaled(n: &UBig, m: &UBig, e: i64) -> bool {
    if e >= 0 {
        *n >= m * pow10_u(e as usize)
    } else {
        n * pow10_u(e.unsigned_abs() as usize) >= *m
    }
}

/// Decimal exponent `e` of nonzero `|r| = n/m` such that `10^e <= |r| < 10^(e+1)`.
fn dec_exp(n: &UBig, m: &UBig) -> i64 {
    let mut e = ((n.bit_len() as f64 - m.bit_len() as f64) * std::f64::consts::LOG10_2) as i64;
    while !ge_scaled(n, m, e) {
        e -= 1;
    }
    while ge_scaled(n, m, e + 1) {
        e += 1;
    }
    e
}

/// Round positive rational `num/den` to nearest integer (half to even).
fn round_div_even(num: &UBig, den: &UBig) -> UBig {
    let (mut q, rem) = (num / den, num % den);
    let twice = rem * UBig::from(2u8);
    if twice > *den || (twice == *den && q.bit(0)) {
        q += UBig::ONE;
    }
    q
}

/// Short floating-point text of one real `RBig` (MATLAB `sympref('FloatingPointOutput', true)`):
/// exact integers stay exact up to 10^15; non-integers in `[1e-4, 1e5)` round to 4 decimal places
/// with trailing zeros stripped (`0.3333`, `3.1416`, `1.5708`, `1.4142`, `0.5`); values outside
/// that range print in 5-significant-digit scientific notation (`1.0e-5`, `3.3333e+9`).
fn short_real_text(r: &RBig) -> String {
    if r.is_zero() {
        return "0".into();
    }
    let neg = *r < RBig::ZERO;
    let n: UBig = r.numerator().clone().unsigned_abs();
    let m: UBig = r.denominator().clone();
    let e = dec_exp(&n, &m);
    if r.is_int() && e < 15 {
        return r.numerator().to_string();
    }
    let sign = if neg { "-" } else { "" };
    if (-4..=4).contains(&e) {
        let scale = UBig::from(10_000u32);
        let scaled = round_div_even(&(&n * &scale), &m);
        let (int_part, frac_part) = (&scaled / &scale, &scaled % &scale);
        if frac_part == UBig::ZERO {
            return format!("{sign}{int_part}.0");
        }
        let frac_str = format!("{frac_part:04}");
        let trimmed = frac_str.trim_end_matches('0');
        return format!("{sign}{int_part}.{trimmed}");
    }
    // Scientific notation with 5 significant digits (1 integer + up to 4 fractional).
    let sig = 5usize;
    let k = sig as i64 - 1 - e;
    let (num, den) = if k >= 0 {
        (n * pow10_u(k as usize), m)
    } else {
        (n, m * pow10_u(k.unsigned_abs() as usize))
    };
    let mut q = round_div_even(&num, &den);
    let mut exp = e;
    if q == pow10_u(sig) {
        q = pow10_u(sig - 1);
        exp += 1;
    }
    let digits = q.to_string();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let (lead, rest) = digits.split_at(1);
    let rest = if rest.is_empty() { "0" } else { rest };
    let es = if exp < 0 { "-" } else { "+" };
    format!("{sign}{lead}.{rest}e{es}{}", exp.unsigned_abs())
}

fn short_number_to_matlab(n: &Number) -> String {
    if n.is_real() {
        return short_real_text(&n.re);
    }
    let im = format!("{}i", short_real_text(&n.im));
    if n.re.is_zero() {
        return im;
    }
    let re = short_real_text(&n.re);
    match im.strip_prefix('-') {
        Some(rest) => format!("{re} - {rest}"),
        None => format!("{re} + {im}"),
    }
}

/// Evaluate numeric constants and constant subexpressions into floating-point `Number`s for
/// display under `sympref('FloatingPointOutput', true)`, leaving free symbols untouched and never
/// mutating the original `Expr`.
pub(crate) fn fp_eval_for_display(e: &Expr, digits: u32) -> Expr {
    let work_d = digits.clamp(12, 32);
    let ctx = crate::eval::Context {
        digits: work_d,
        ..crate::eval::Context::default()
    };
    fp_eval_rec(e, work_d, &ctx, 0)
}

fn fp_eval_rec(e: &Expr, work_d: u32, ctx: &crate::eval::Context, depth: usize) -> Expr {
    if depth > ctx.limits.max_depth {
        return e.clone();
    }
    let lim = &ctx.limits;
    match e.node() {
        Node::Num(n) => {
            if n.float.is_none() && n.re.is_int() && n.im.is_int() {
                e.clone()
            } else {
                Expr::num(Number {
                    re: n.re.clone(),
                    im: n.im.clone(),
                    float: Some(work_d),
                })
            }
        }
        Node::Const(Const::Pi | Const::E) => {
            crate::float::vpa_expr(e, work_d, ctx).unwrap_or_else(|_| e.clone())
        }
        Node::Const(_) | Node::Sym(_) | Node::Bool(_) => e.clone(),
        Node::Add(v) => {
            let items: Vec<Expr> = v
                .iter()
                .map(|x| fp_eval_rec(x, work_d, ctx, depth + 1))
                .collect();
            try_add_all(&items, lim).unwrap_or_else(|_| e.clone())
        }
        Node::Mul(v) => {
            let items: Vec<Expr> = v
                .iter()
                .map(|x| fp_eval_rec(x, work_d, ctx, depth + 1))
                .collect();
            try_mul_all(&items, lim).unwrap_or_else(|_| e.clone())
        }
        Node::Pow(b, x) => {
            if crate::array::is_constant_expr(b) && crate::array::is_constant_expr(x) {
                if b.as_number()
                    .is_some_and(|n| n.float.is_none() && n.is_integer())
                    && x.as_number()
                        .is_some_and(|n| n.float.is_none() && n.is_integer())
                {
                    return e.clone();
                }
                return crate::float::vpa_expr(e, work_d, ctx).unwrap_or_else(|_| e.clone());
            }
            let bv = fp_eval_rec(b, work_d, ctx, depth + 1);
            // Keep exact rational/integer exponents of symbolic bases exact (`x^2`, `x^(1/2)`).
            let xv = if x.as_number().is_some_and(|n| n.float.is_none()) {
                x.clone()
            } else {
                fp_eval_rec(x, work_d, ctx, depth + 1)
            };
            try_pow(&bv, &xv, lim).unwrap_or_else(|_| Expr::from_node(Node::Pow(bv, xv)))
        }
        Node::Fn(f, args) => {
            if !matches!(f, crate::expr::Func::Piecewise | crate::expr::Func::Dirac)
                && crate::array::is_constant_expr(e)
                && let Ok(v) = crate::float::vpa_expr(e, work_d, ctx)
                && !matches!(v.node(), Node::Fn(g, _) if g == f)
            {
                return v;
            }
            let mapped: Vec<Expr> = args
                .iter()
                .map(|x| fp_eval_rec(x, work_d, ctx, depth + 1))
                .collect();
            Expr::from_node(Node::Fn(f.clone(), mapped))
        }
        Node::Rel(op, a, b) => Expr::from_node(Node::Rel(
            *op,
            fp_eval_rec(a, work_d, ctx, depth + 1),
            fp_eval_rec(b, work_d, ctx, depth + 1),
        )),
        Node::Logic(op, args) => Expr::from_node(Node::Logic(
            *op,
            args.iter()
                .map(|x| fp_eval_rec(x, work_d, ctx, depth + 1))
                .collect(),
        )),
    }
}

/// Format `e` applying `FloatingPointOutput` without 1-D ellipsis truncation (used by `pretty.rs`).
pub(crate) fn to_matlab_formatted(e: &Expr, floating_point: bool, digits: u32) -> String {
    if !floating_point {
        return to_matlab(e);
    }
    let evaluated = fp_eval_for_display(e, digits);
    render_matlab(&evaluated, true)
}

fn abbreviate_expr_text(s: String) -> String {
    let total = s.chars().count();
    if total <= ABBREV_EXPR_CHARS {
        return s;
    }
    let head: String = s.chars().take(ABBREV_HEAD_CHARS).collect();
    let tail: String = s.chars().skip(total - ABBREV_TAIL_CHARS).collect();
    format!("{} ... {}", head.trim_end(), tail.trim_start())
}

/// MATLAB display text of `e` honoring `sympref('FloatingPointOutput', ...)` and
/// `sympref('AbbreviateOutput', ...)`. Leaves `e` unmodified.
pub fn to_matlab_with_prefs(e: &Expr, prefs: &Prefs, digits: u32) -> String {
    let s = to_matlab_formatted(e, prefs.floating_point_output, digits);
    if prefs.abbreviate_output {
        abbreviate_expr_text(s)
    } else {
        s
    }
}

/// MATLAB display rows of `a` honoring `sympref('FloatingPointOutput', ...)` and
/// `sympref('AbbreviateOutput', ...)`.
pub fn array_rows_with_prefs(
    a: &crate::array::SymArray,
    prefs: &Prefs,
    digits: u32,
) -> Vec<String> {
    if a.is_empty() {
        let d: Vec<String> = a.dims.iter().map(|v| v.to_string()).collect();
        return vec![format!("Empty sym: {}", d.join("-by-"))];
    }
    if a.is_scalar() {
        return vec![to_matlab_with_prefs(&a.data[0], prefs, digits)];
    }
    let (r, c) = (a.dims[0], a.dims[1]);
    let page = r * c;
    let pages = a.numel() / page.max(1);
    let abbrev_pages = prefs.abbreviate_output && pages > ABBREV_MAX_PAGES;
    let abbrev_rows = prefs.abbreviate_output && r > ABBREV_MAX_ROWS;
    let abbrev_cols = prefs.abbreviate_output && c > ABBREV_MAX_COLS;

    let page_indices: Vec<Option<usize>> = if abbrev_pages {
        let mut v: Vec<Option<usize>> = (0..3).map(Some).collect();
        v.push(None);
        v.push(Some(pages - 1));
        v
    } else {
        (0..pages).map(Some).collect()
    };
    let row_indices: Vec<Option<usize>> = if abbrev_rows {
        let mut v: Vec<Option<usize>> = (0..ABBREV_KEEP_HEAD).map(Some).collect();
        v.push(None);
        v.extend(((r - ABBREV_KEEP_TAIL)..r).map(Some));
        v
    } else {
        (0..r).map(Some).collect()
    };
    let col_indices: Vec<Option<usize>> = if abbrev_cols {
        let mut v: Vec<Option<usize>> = (0..ABBREV_KEEP_HEAD).map(Some).collect();
        v.push(None);
        v.extend(((c - ABBREV_KEEP_TAIL)..c).map(Some));
        v
    } else {
        (0..c).map(Some).collect()
    };

    let mut out = Vec::new();
    for (pi, page_opt) in page_indices.into_iter().enumerate() {
        let Some(p) = page_opt else {
            out.push(String::new());
            out.push("...".into());
            continue;
        };
        if pages > 1 {
            if pi > 0 {
                out.push(String::new());
            }
            let mut sub = Vec::new();
            let mut k = p;
            for &d in &a.dims[2..] {
                sub.push((k % d + 1).to_string());
                k /= d;
            }
            out.push(format!("(:,:,{}) =", sub.join(",")));
            out.push(String::new());
        }
        let base = p * page;
        let mut grid: Vec<Vec<String>> = Vec::with_capacity(row_indices.len());
        for &ri in &row_indices {
            let mut row_cells = Vec::with_capacity(col_indices.len());
            for &cj in &col_indices {
                let cell = match (ri, cj) {
                    (Some(i), Some(j)) => {
                        to_matlab_with_prefs(&a.data[base + i + j * r], prefs, digits)
                    }
                    _ => "...".into(),
                };
                row_cells.push(cell);
            }
            grid.push(row_cells);
        }
        let ncols = col_indices.len();
        let widths: Vec<usize> = (0..ncols)
            .map(|j| {
                if grid.len() == 1 {
                    0
                } else {
                    grid.iter()
                        .map(|row| row[j].chars().count())
                        .max()
                        .unwrap_or(0)
                }
            })
            .collect();
        for row in &grid {
            let cells: Vec<String> = (0..ncols)
                .map(|j| format!("{:>w$}", row[j], w = widths[j]))
                .collect();
            out.push(format!("[{}]", cells.join(", ")));
        }
    }
    out
}
