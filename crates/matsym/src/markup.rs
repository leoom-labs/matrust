//! Stage 5 p1: `latex`, `mathml`, and `texlabel`.
//!
//! Behaviour and printed shapes follow public MathWorks doc pages for `sym/latex`,
//! `sym/mathml`, and `texlabel` (clean-room). Structural equivalence and XML well-formedness
//! are verified against SymPy 1.14 and Python's `xml.etree.ElementTree` via
//! `tool/refs/symbolic/sym4_p1_refs.py`.
//!
//! All tree walkers are iterative (explicit task stacks) and check `ctx.check_cancel()` and
//! an output size bound so deep expressions never overflow the stack.

use std::cmp::Ordering;

use dashu_int::ops::UnsignedAbs;
use dashu_ratio::RBig;

use crate::SymError;
use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Const, Expr, Func, LogicOp, Node, RelOp, split_coeff};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;

/// Hard upper bound on generated markup length (16 MiB) to bound memory/output.
const MAX_MARKUP_BYTES: usize = 16 * 1024 * 1024;

const P_OR: u8 = 1;
const P_AND: u8 = 2;
const P_REL: u8 = 3;
const P_ADD: u8 = 4;
const P_NEG: u8 = 5;
const P_MUL: u8 = 6;
const P_POW: u8 = 8;
const P_ATOM: u8 = 10;

fn invalid(m: impl Into<String>) -> SymError {
    SymError::Invalid(m.into())
}

fn nargs(args: &[Arg], min: usize, max: usize) -> Result<(), SymError> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

fn push_bounded(out: &mut String, s: &str) -> Result<(), SymError> {
    if out.len().saturating_add(s.len()) > MAX_MARKUP_BYTES {
        return Err(invalid("Generated markup exceeds maximum allowed size."));
    }
    out.push_str(s);
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared Greek / symbol / term-ordering helpers (matching print.rs order)

/// Greek symbol name -> `(latex_cmd, xml_hex_entity)`.
fn greek_info(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "alpha" => (r"\alpha", "&#x03B1;"),
        "beta" => (r"\beta", "&#x03B2;"),
        "gamma" => (r"\gamma", "&#x03B3;"),
        "delta" => (r"\delta", "&#x03B4;"),
        "epsilon" => (r"\epsilon", "&#x03B5;"),
        "varepsilon" => (r"\varepsilon", "&#x03F5;"),
        "zeta" => (r"\zeta", "&#x03B6;"),
        "eta" => (r"\eta", "&#x03B7;"),
        "theta" => (r"\theta", "&#x03B8;"),
        "vartheta" => (r"\vartheta", "&#x03D1;"),
        "iota" => (r"\iota", "&#x03B9;"),
        "kappa" => (r"\kappa", "&#x03BA;"),
        "lambda" => (r"\lambda", "&#x03BB;"),
        "mu" => (r"\mu", "&#x03BC;"),
        "nu" => (r"\nu", "&#x03BD;"),
        "xi" => (r"\xi", "&#x03BE;"),
        "pi" => (r"\pi", "&#x03C0;"),
        "varpi" => (r"\varpi", "&#x03D6;"),
        "rho" => (r"\rho", "&#x03C1;"),
        "varrho" => (r"\varrho", "&#x03F1;"),
        "sigma" => (r"\sigma", "&#x03C3;"),
        "varsigma" => (r"\varsigma", "&#x03C2;"),
        "tau" => (r"\tau", "&#x03C4;"),
        "upsilon" => (r"\upsilon", "&#x03C5;"),
        "phi" => (r"\phi", "&#x03C6;"),
        "varphi" => (r"\varphi", "&#x03D5;"),
        "chi" => (r"\chi", "&#x03C7;"),
        "psi" => (r"\psi", "&#x03C8;"),
        "omega" => (r"\omega", "&#x03C9;"),
        "Gamma" => (r"\Gamma", "&#x0393;"),
        "Delta" => (r"\Delta", "&#x0394;"),
        "Theta" => (r"\Theta", "&#x0398;"),
        "Lambda" => (r"\Lambda", "&#x039B;"),
        "Xi" => (r"\Xi", "&#x039E;"),
        "Pi" => (r"\Pi", "&#x03A0;"),
        "Sigma" => (r"\Sigma", "&#x03A3;"),
        "Upsilon" => (r"\Upsilon", "&#x03A5;"),
        "Phi" => (r"\Phi", "&#x03A6;"),
        "Psi" => (r"\Psi", "&#x03A8;"),
        "Omega" => (r"\Omega", "&#x03A9;"),
        _ => return None,
    })
}

/// Split `alpha12` into `("alpha", "12")` when `s` is non-empty ASCII letters followed by
/// non-empty ASCII digits.
fn split_alpha_digits(s: &str) -> Option<(&str, &str)> {
    let idx = s.find(|c: char| c.is_ascii_digit())?;
    if idx == 0 {
        return None;
    }
    let (head, tail) = s.split_at(idx);
    if !tail.is_empty()
        && head.chars().all(|c| c.is_ascii_alphabetic())
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        Some((head, tail))
    } else {
        None
    }
}

/// Split a MATLAB symbol name into `(base, Option<subscript>)`:
/// - `x_1` -> `("x", Some("1"))`
/// - `a1_2` -> `("a", Some("1,2"))`
/// - `x_1_2` -> `("x", Some("1,2"))`
/// - `x1`, `lambda12` -> `("x", Some("1"))`, `("lambda", Some("12"))`
/// - `alpha` -> `("alpha", None)`
fn split_symbol(name: &str) -> (String, Option<String>) {
    if name.contains('_') {
        let parts: Vec<&str> = name.split('_').collect();
        if parts.len() >= 2 && parts.iter().all(|p| !p.is_empty()) {
            let tail_all_digits = parts[1..]
                .iter()
                .all(|p| p.chars().all(|c| c.is_ascii_digit()));
            if tail_all_digits {
                if let Some((head, d0)) = split_alpha_digits(parts[0]) {
                    let mut subs = Vec::with_capacity(parts.len());
                    subs.push(d0);
                    subs.extend_from_slice(&parts[1..]);
                    return (head.to_string(), Some(subs.join(",")));
                }
                return (parts[0].to_string(), Some(parts[1..].join(",")));
            }
            return (parts[0].to_string(), Some(parts[1..].join("_")));
        }
        return (name.to_string(), None);
    }
    if let Some((head, digits)) = split_alpha_digits(name) {
        return (head.to_string(), Some(digits.to_string()));
    }
    (name.to_string(), None)
}

fn neg_exponent(e: &Expr) -> Option<Number> {
    match e.node() {
        Node::Pow(_, x) => x.as_number().filter(|n| n.is_negative()).map(Number::neg),
        _ => None,
    }
}

/// If `e` is `1/n` for exact integer `n >= 2`, returns `Some(n)`.
fn unit_root_index(e: &Expr) -> Option<u64> {
    let n = e.as_number()?;
    if !n.is_real() || n.float.is_some() {
        return None;
    }
    if *n.re.numerator() == dashu_int::IBig::ONE {
        let d = u64::try_from(n.re.denominator()).ok()?;
        if d >= 2 {
            return Some(d);
        }
    }
    None
}

fn coeff_negative(c: &Number) -> bool {
    c.is_negative() || (c.re.is_zero() && c.im < RBig::ZERO)
}

fn is_negative_term(e: &Expr) -> bool {
    match e.node() {
        Node::Num(n) => n.is_negative(),
        _ => coeff_negative(&split_coeff(e).0),
    }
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

fn sort_add_terms(terms: &[Expr]) -> Vec<&Expr> {
    let mut keyed: Vec<(TermKey, &Expr)> = terms.iter().map(|e| (term_key(e), e)).collect();
    keyed.sort_by(|a, b| term_order(&a.0, a.1, &b.0, b.1));
    let mut sorted: Vec<&Expr> = keyed.into_iter().map(|(_, e)| e).collect();
    if !sorted.is_empty()
        && is_negative_term(sorted[0])
        && let Some(k) = sorted.iter().position(|x| !is_negative_term(x))
    {
        let first = sorted.remove(k);
        sorted.insert(0, first);
    }
    sorted
}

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

/// Decomposed product/quotient structure shared by `latex` and `mathml`.
struct MulParts {
    negative: bool,
    p: Number,
    q: Number,
    num_f: Vec<Expr>,
    den_f: Vec<Expr>,
    complex_tail: Option<Number>,
}

fn decompose_mul(e: &Expr) -> MulParts {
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
    let mut negative = c.is_negative();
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
    if !c.is_real() {
        if c.re.is_zero() && c.float.is_none() {
            let im = c.im.clone();
            if im < RBig::ZERO {
                negative = !negative;
            }
            let pa = RBig::from(dashu_int::IBig::from(im.numerator().clone().unsigned_abs()));
            complex_tail = Some(Number::new(RBig::ZERO, pa));
            c = Number::real(RBig::from_parts(
                dashu_int::IBig::ONE,
                im.denominator().clone(),
            ));
        } else {
            complex_tail = Some(c);
            c = Number::one();
        }
    }

    let mut p = Number::real(RBig::from(c.re.numerator().clone()));
    let mut q = Number::real(RBig::from(dashu_int::IBig::from(
        c.re.denominator().clone(),
    )));
    if c.float.is_some() {
        p = c;
        q = Number::one();
    }
    MulParts {
        negative,
        p,
        q,
        num_f,
        den_f,
        complex_tail,
    }
}

/// True when `f` begins with a numeric literal (not a radical) so a preceding numeric factor
/// needs an explicit multiplication dot (`2 \cdot 3^{x}`).
fn starts_with_number(f: &Expr) -> bool {
    match f.node() {
        Node::Num(n) => n.is_real() || !n.re.is_zero(),
        Node::Pow(b, x) => unit_root_index(x).is_none() && starts_with_number(b),
        _ => false,
    }
}

fn num_prec(n: &Number) -> u8 {
    if !n.is_real() {
        if !n.re.is_zero() {
            return P_ADD;
        }
        return if n.im < RBig::ZERO { P_NEG } else { P_MUL };
    }
    if n.is_negative() {
        P_NEG
    } else if n.re.is_int() || n.float.is_some() {
        P_ATOM
    } else {
        P_MUL
    }
}

fn expr_prec(e: &Expr) -> u8 {
    match e.node() {
        Node::Num(n) => num_prec(n),
        Node::Sym(_) | Node::Const(_) | Node::Bool(_) => P_ATOM,
        Node::Fn(Func::Exp, args) if args.len() == 1 => P_POW,
        Node::Fn(Func::Named(n), args) if &**n == "in" && args.len() == 2 => P_REL,
        Node::Fn(..) => P_ATOM,
        Node::Add(_) => P_ADD,
        Node::Mul(_) => {
            if coeff_negative(&split_coeff(e).0) {
                P_NEG
            } else {
                P_MUL
            }
        }
        Node::Pow(_, x) => {
            if neg_exponent(e).is_some() {
                P_MUL
            } else if unit_root_index(x).is_some() {
                P_ATOM
            } else {
                P_POW
            }
        }
        Node::Rel(..) => P_REL,
        Node::Logic(LogicOp::And, _) => P_AND,
        Node::Logic(LogicOp::Or, _) => P_OR,
        Node::Logic(LogicOp::Not, _) => P_NEG,
        Node::Logic(LogicOp::Xor, _) => P_OR,
    }
}

/// Group repeated derivative variables `diff(f, x, x, y)` -> `[(x, 2), (y, 1)]`.
fn group_diff_vars(vars: &[Expr]) -> Vec<(Expr, usize)> {
    let mut out: Vec<(Expr, usize)> = Vec::new();
    for v in vars {
        if let Some(last) = out.last_mut()
            && last.0 == *v
        {
            last.1 += 1;
        } else {
            out.push((v.clone(), 1));
        }
    }
    out
}

fn positive_int_u64(e: &Expr) -> Option<u64> {
    let n = e.as_number()?;
    let i = n.to_ibig()?;
    let v = u64::try_from(&i).ok()?;
    (v >= 1).then_some(v)
}

// ===========================================================================
// 1. LaTeX printer (`latex(S)`)
// ===========================================================================

enum LTask {
    Text(String),
    Visit(Expr, u8),
}

fn lt(s: &str) -> LTask {
    LTask::Text(s.to_string())
}

fn latex_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '_' => out.push_str(r"\_"),
            '^' => out.push_str(r"\^{}"),
            '\\' => out.push_str(r"\textbackslash{}"),
            '{' => out.push_str(r"\{"),
            '}' => out.push_str(r"\}"),
            '%' => out.push_str(r"\%"),
            '&' => out.push_str(r"\&"),
            '#' => out.push_str(r"\#"),
            '$' => out.push_str(r"\$"),
            _ => out.push(c),
        }
    }
    out
}

fn latex_float_real(s: &str) -> String {
    let (neg, mag) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let sign = if neg { "-" } else { "" };
    if let Some((mant, exp_raw)) = mag.split_once('e') {
        let exp = exp_raw.strip_prefix('+').unwrap_or(exp_raw);
        format!(r"{sign}{mant} \times 10^{{{exp}}}")
    } else {
        format!("{sign}{mag}")
    }
}

fn latex_rbig(r: &RBig) -> String {
    if r.is_int() {
        r.numerator().to_string()
    } else if *r < RBig::ZERO {
        format!(
            r"-\frac{{{}}}{{{}}}",
            r.numerator().clone().unsigned_abs(),
            r.denominator()
        )
    } else {
        format!(r"\frac{{{}}}{{{}}}", r.numerator(), r.denominator())
    }
}

fn latex_imag_part(r: &RBig) -> String {
    let neg = *r < RBig::ZERO;
    let abs_num = r.numerator().clone().unsigned_abs();
    let den = r.denominator();
    let sign = if neg { "-" } else { "" };
    if r.is_int() {
        if abs_num == dashu_int::UBig::ONE {
            format!(r"{sign}\mathrm{{i}}")
        } else {
            format!(r"{sign}{abs_num}\,\mathrm{{i}}")
        }
    } else {
        format!(r"{sign}\frac{{{abs_num}}}{{{den}}}\,\mathrm{{i}}")
    }
}

fn latex_number(n: &Number) -> String {
    if let Some(d) = n.float {
        let raw = crate::float::float_to_matlab(n, d);
        if n.im.is_zero() {
            return latex_float_real(&raw);
        }
        let im_raw = crate::float::float_to_matlab(&Number::real(n.im.clone()), d);
        let im_mag = im_raw.strip_prefix('-').unwrap_or(&im_raw);
        let im_tex = format!(r"{}\,\mathrm{{i}}", latex_float_real(im_mag));
        if n.re.is_zero() {
            return if im_raw.starts_with('-') {
                format!("-{im_tex}")
            } else {
                im_tex
            };
        }
        let re_raw = crate::float::float_to_matlab(&Number::real(n.re.clone()), d);
        let re_tex = latex_float_real(&re_raw);
        return if im_raw.starts_with('-') {
            format!("{re_tex} - {im_tex}")
        } else {
            format!("{re_tex} + {im_tex}")
        };
    }
    if n.is_real() {
        return latex_rbig(&n.re);
    }
    let im = latex_imag_part(&n.im);
    if n.re.is_zero() {
        return im;
    }
    let re = latex_rbig(&n.re);
    match im.strip_prefix('-') {
        Some(rest) => format!("{re} - {rest}"),
        None => format!("{re} + {im}"),
    }
}

fn latex_symbol(name: &str) -> String {
    if let Some(tag) = name.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return match tag {
            "integer" => r"\mathbb{Z}".to_string(),
            "real" => r"\mathbb{R}".to_string(),
            "rational" => r"\mathbb{Q}".to_string(),
            "complex" => r"\mathbb{C}".to_string(),
            other => format!(r"\mathrm{{{}}}", latex_escape_text(other)),
        };
    }
    let (base, sub) = split_symbol(name);
    let base_tex = if let Some((cmd, _)) = greek_info(&base) {
        cmd.to_string()
    } else if base.chars().count() == 1 {
        latex_escape_text(&base)
    } else {
        format!(r"\mathrm{{{}}}", latex_escape_text(&base))
    };
    match sub {
        None => base_tex,
        Some(s) => {
            let sub_tex = if s.chars().all(|c| c.is_ascii_digit() || c == ',') {
                s
            } else if let Some((cmd, _)) = greek_info(&s) {
                cmd.to_string()
            } else if s.chars().count() == 1 {
                latex_escape_text(&s)
            } else {
                format!(r"\mathrm{{{}}}", latex_escape_text(&s))
            };
            format!("{base_tex}_{{{sub_tex}}}")
        }
    }
}

fn latex_call_tasks(head: &str, args: &[Expr]) -> Vec<LTask> {
    let mut v = vec![LTask::Text(format!(r"{head}\left("))];
    for (k, a) in args.iter().enumerate() {
        if k > 0 {
            v.push(lt(", "));
        }
        v.push(LTask::Visit(a.clone(), 0));
    }
    v.push(lt(r"\right)"));
    v
}

fn latex_add_tasks(terms: &[Expr]) -> Vec<LTask> {
    if terms.is_empty() {
        return vec![lt("0")];
    }
    let sorted = sort_add_terms(terms);
    let mut v = Vec::new();
    for (k, term) in sorted.into_iter().enumerate() {
        if let Node::Num(n) = term.node()
            && !n.is_real()
        {
            let s = latex_number(n);
            match (k, s.strip_prefix('-')) {
                (0, _) => v.push(LTask::Text(s)),
                (_, Some(rest)) => v.push(LTask::Text(format!(" - {rest}"))),
                (_, None) => v.push(LTask::Text(format!(" + {s}"))),
            }
            continue;
        }
        if is_negative_term(term) {
            v.push(lt(if k == 0 { "-" } else { " - " }));
            v.push(LTask::Visit(crate::expr::neg(term), P_ADD + 1));
        } else {
            if k > 0 {
                v.push(lt(" + "));
            }
            v.push(LTask::Visit(term.clone(), P_ADD + 1));
        }
    }
    v
}

fn latex_mul_tasks(e: &Expr) -> Vec<LTask> {
    let parts = decompose_mul(e);
    let has_p = !parts.p.is_one() || (parts.num_f.is_empty() && parts.complex_tail.is_none());
    let has_q = !parts.q.is_one();
    let den_total = usize::from(has_q) + parts.den_f.len();
    let num_total =
        usize::from(has_p) + parts.num_f.len() + usize::from(parts.complex_tail.is_some());
    let num_min = if den_total > 0 && num_total == 1 {
        0
    } else {
        P_MUL
    };
    let den_min = if den_total == 1 { 0 } else { P_MUL };

    let mut num_items: Vec<LTask> = Vec::new();
    let mut num_count = 0usize;
    let mut prev_is_num = false;

    if has_p {
        num_items.push(LTask::Text(latex_number(&parts.p)));
        num_count += 1;
        prev_is_num = true;
    }
    for f in parts.num_f {
        if num_count > 0 {
            if prev_is_num && starts_with_number(&f) {
                num_items.push(lt(r" \cdot "));
            } else {
                num_items.push(lt(r"\,"));
            }
        }
        prev_is_num = matches!(f.node(), Node::Num(_));
        num_items.push(LTask::Visit(f, num_min));
        num_count += 1;
    }
    if let Some(z) = parts.complex_tail {
        if num_count > 0 {
            num_items.push(lt(r"\,"));
        }
        let s = latex_number(&z);
        if z.re.is_zero() && z.im > RBig::ZERO {
            num_items.push(LTask::Text(s));
        } else {
            num_items.push(LTask::Text(format!(r"\left({s}\right)")));
        }
    }

    let mut den_items: Vec<LTask> = Vec::new();
    let mut den_count = 0usize;
    let mut den_prev_num = false;
    if has_q {
        den_items.push(LTask::Text(latex_number(&parts.q)));
        den_count += 1;
        den_prev_num = true;
    }
    for f in parts.den_f {
        if den_count > 0 {
            if den_prev_num && starts_with_number(&f) {
                den_items.push(lt(r" \cdot "));
            } else {
                den_items.push(lt(r"\,"));
            }
        }
        den_prev_num = matches!(f.node(), Node::Num(_));
        den_items.push(LTask::Visit(f, den_min));
        den_count += 1;
    }

    let mut v = Vec::new();
    if parts.negative {
        v.push(lt("-"));
    }
    if den_count == 0 {
        v.extend(num_items);
        return v;
    }
    v.push(lt(r"\frac{"));
    v.extend(num_items);
    v.push(lt("}{"));
    v.extend(den_items);
    v.push(lt("}"));
    v
}

fn latex_fn_tasks(f: &Func, args: &[Expr]) -> Vec<LTask> {
    match (f, args) {
        (Func::Exp, [x]) => vec![lt(r"{\mathrm{e}}^{"), LTask::Visit(x.clone(), 0), lt("}")],
        (Func::Abs, [x]) => vec![lt(r"\left|"), LTask::Visit(x.clone(), 0), lt(r"\right|")],
        (Func::Floor, [x]) => vec![lt(r"\lfloor "), LTask::Visit(x.clone(), 0), lt(r" \rfloor")],
        (Func::Ceil, [x]) => vec![lt(r"\lceil "), LTask::Visit(x.clone(), 0), lt(r" \rceil")],
        (Func::Conj, [x]) => vec![lt(r"\overline{"), LTask::Visit(x.clone(), 0), lt("}")],
        (Func::Factorial, [x]) => {
            let atomic = matches!(x.node(), Node::Sym(_) | Node::Const(_))
                || x.as_number()
                    .is_some_and(|n| n.is_integer() && !n.is_negative());
            if atomic {
                vec![LTask::Visit(x.clone(), 0), lt("!")]
            } else {
                vec![lt(r"\left("), LTask::Visit(x.clone(), 0), lt(r"\right)!")]
            }
        }
        (Func::Nchoosek, [n, k]) => vec![
            lt(r"\binom{"),
            LTask::Visit(n.clone(), 0),
            lt("}{"),
            LTask::Visit(k.clone(), 0),
            lt("}"),
        ],
        (Func::Sin, _) => latex_call_tasks(r"\sin", args),
        (Func::Cos, _) => latex_call_tasks(r"\cos", args),
        (Func::Tan, _) => latex_call_tasks(r"\tan", args),
        (Func::Cot, _) => latex_call_tasks(r"\cot", args),
        (Func::Sec, _) => latex_call_tasks(r"\sec", args),
        (Func::Csc, _) => latex_call_tasks(r"\csc", args),
        (Func::Asin, _) => latex_call_tasks(r"\arcsin", args),
        (Func::Acos, _) => latex_call_tasks(r"\arccos", args),
        (Func::Atan, _) => latex_call_tasks(r"\arctan", args),
        (Func::Sinh, _) => latex_call_tasks(r"\sinh", args),
        (Func::Cosh, _) => latex_call_tasks(r"\cosh", args),
        (Func::Tanh, _) => latex_call_tasks(r"\tanh", args),
        (Func::Coth, _) => latex_call_tasks(r"\coth", args),
        (Func::Log, _) => latex_call_tasks(r"\ln", args),
        (Func::Gamma, _) => latex_call_tasks(r"\Gamma", args),
        (Func::Igamma, _) => latex_call_tasks(r"\Gamma", args),
        (Func::Beta, _) => latex_call_tasks(r"\mathrm{B}", args),
        (Func::Psi, _) => latex_call_tasks(r"\psi", args),
        (Func::Heaviside, _) => latex_call_tasks(r"\theta", args),
        (Func::Dirac, [x]) => latex_call_tasks(r"\delta", std::slice::from_ref(x)),
        (Func::Dirac, [n, x]) => vec![
            lt(r"\delta^{\left("),
            LTask::Visit(n.clone(), 0),
            lt(r"\right)}\left("),
            LTask::Visit(x.clone(), 0),
            lt(r"\right)"),
        ],
        (Func::KroneckerDelta, [m]) => vec![lt(r"\delta_{"), LTask::Visit(m.clone(), 0), lt(",0}")],
        (Func::KroneckerDelta, [m, n]) => vec![
            lt(r"\delta_{"),
            LTask::Visit(m.clone(), 0),
            lt(","),
            LTask::Visit(n.clone(), 0),
            lt("}"),
        ],
        (Func::Piecewise, _) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            let mut v = vec![lt(r"\begin{cases} ")];
            let mut row = 0usize;
            for (cond, val) in branches {
                if row > 0 {
                    v.push(lt(r" \\ "));
                }
                v.push(LTask::Visit(val, 0));
                if matches!(cond.node(), Node::Bool(true)) {
                    v.push(lt(r" & \text{otherwise}"));
                } else {
                    v.push(lt(r" & \text{if } "));
                    v.push(LTask::Visit(cond, 0));
                }
                row += 1;
            }
            if let Some(vo) = otherwise {
                if row > 0 {
                    v.push(lt(r" \\ "));
                }
                v.push(LTask::Visit(vo, 0));
                v.push(lt(r" & \text{otherwise}"));
            }
            v.push(lt(r" \end{cases}"));
            v
        }
        (Func::Named(name), _) => latex_named_fn_tasks(name, args),
        _ => {
            let head = format!(r"\operatorname{{{}}}", latex_escape_text(f.name()));
            latex_call_tasks(&head, args)
        }
    }
}

fn latex_named_fn_tasks(name: &str, args: &[Expr]) -> Vec<LTask> {
    match (name, args) {
        ("int", [f, x]) => vec![
            lt(r"\int "),
            LTask::Visit(f.clone(), P_ADD + 1),
            lt(r" \,\mathrm{d}"),
            LTask::Visit(x.clone(), P_ATOM),
        ],
        ("int", [f, x, a, b]) => vec![
            lt(r"\int_{"),
            LTask::Visit(a.clone(), 0),
            lt("}^{"),
            LTask::Visit(b.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_ADD + 1),
            lt(r" \,\mathrm{d}"),
            LTask::Visit(x.clone(), P_ATOM),
        ],
        ("diff", [f, x]) => vec![
            lt(r"\frac{\partial}{\partial "),
            LTask::Visit(x.clone(), P_ATOM),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("diff", [f, x, n]) if positive_int_u64(n).is_some_and(|k| k >= 2) => {
            let k = positive_int_u64(n).unwrap_or(2);
            vec![
                LTask::Text(format!(r"\frac{{\partial^{{{k}}}}}{{\partial ")),
                LTask::Visit(x.clone(), P_ATOM),
                LTask::Text(format!(r"^{{{k}}}}} ")),
                LTask::Visit(f.clone(), P_MUL),
            ]
        }
        ("diff", [f, rest @ ..])
            if rest.len() >= 2 && rest.iter().all(|v| matches!(v.node(), Node::Sym(_))) =>
        {
            let order = rest.len();
            let grouped = group_diff_vars(rest);
            let mut v = vec![LTask::Text(format!(r"\frac{{\partial^{{{order}}}}}{{"))];
            for (idx, (var, count)) in grouped.into_iter().enumerate() {
                if idx > 0 {
                    v.push(lt(" "));
                }
                v.push(lt(r"\partial "));
                v.push(LTask::Visit(var, P_ATOM));
                if count > 1 {
                    v.push(LTask::Text(format!("^{{{count}}}")));
                }
            }
            v.push(lt("} "));
            v.push(LTask::Visit(f.clone(), P_MUL));
            v
        }
        ("symsum", [f, k]) => vec![
            lt(r"\sum_{"),
            LTask::Visit(k.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("symsum", [f, k, a, b]) => vec![
            lt(r"\sum_{"),
            LTask::Visit(k.clone(), 0),
            lt(" = "),
            LTask::Visit(a.clone(), 0),
            lt("}^{"),
            LTask::Visit(b.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("symprod", [f, k]) => vec![
            lt(r"\prod_{"),
            LTask::Visit(k.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("symprod", [f, k, a, b]) => vec![
            lt(r"\prod_{"),
            LTask::Visit(k.clone(), 0),
            lt(" = "),
            LTask::Visit(a.clone(), 0),
            lt("}^{"),
            LTask::Visit(b.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("limit", [f, x, a]) => vec![
            lt(r"\lim_{"),
            LTask::Visit(x.clone(), 0),
            lt(r" \to "),
            LTask::Visit(a.clone(), 0),
            lt("} "),
            LTask::Visit(f.clone(), P_MUL),
        ],
        ("limit", [f, x, a, dir]) => {
            let suffix = match dir.node() {
                Node::Sym(s) if s.eq_ignore_ascii_case("right") => "^{+}",
                Node::Sym(s) if s.eq_ignore_ascii_case("left") => "^{-}",
                _ => "",
            };
            vec![
                lt(r"\lim_{"),
                LTask::Visit(x.clone(), 0),
                lt(r" \to "),
                LTask::Visit(a.clone(), 0),
                lt(suffix),
                lt("} "),
                LTask::Visit(f.clone(), P_MUL),
            ]
        }
        ("in", [x, set]) => vec![
            LTask::Visit(x.clone(), P_REL + 1),
            lt(r" \in "),
            LTask::Visit(set.clone(), P_REL + 1),
        ],
        ("zeta", _) => latex_call_tasks(r"\zeta", args),
        ("max", _) => latex_call_tasks(r"\max", args),
        ("min", _) => latex_call_tasks(r"\min", args),
        _ => {
            let head = if let Some((cmd, _)) = greek_info(name) {
                cmd.to_string()
            } else if name.chars().count() == 1 {
                latex_escape_text(name)
            } else {
                format!(r"\operatorname{{{}}}", latex_escape_text(name))
            };
            latex_call_tasks(&head, args)
        }
    }
}

fn expand_latex(e: &Expr) -> Vec<LTask> {
    match e.node() {
        Node::Num(n) => vec![LTask::Text(latex_number(n))],
        Node::Sym(s) => vec![LTask::Text(latex_symbol(s))],
        Node::Const(c) => vec![lt(match c {
            Const::Pi => r"\pi",
            Const::E => r"\mathrm{e}",
            Const::Inf => r"\infty",
            Const::NaN => r"\mathrm{NaN}",
        })],
        Node::Bool(b) => vec![lt(if *b {
            r"\mathrm{true}"
        } else {
            r"\mathrm{false}"
        })],
        Node::Fn(f, args) => latex_fn_tasks(f, args),
        Node::Rel(op, a, b) => {
            let sym = match op {
                RelOp::Eq => " = ",
                RelOp::Ne => r" \neq ",
                RelOp::Lt => " < ",
                RelOp::Le => r" \le ",
                RelOp::Gt => " > ",
                RelOp::Ge => r" \ge ",
            };
            vec![
                LTask::Visit(a.clone(), P_REL + 1),
                lt(sym),
                LTask::Visit(b.clone(), P_REL + 1),
            ]
        }
        Node::Logic(op, args) => match op {
            LogicOp::Not => {
                let mut v = vec![lt(r"\neg ")];
                for a in args {
                    v.push(LTask::Visit(a.clone(), P_ATOM));
                }
                v
            }
            LogicOp::And | LogicOp::Or | LogicOp::Xor => {
                let (sep, p) = match op {
                    LogicOp::And => (r" \wedge ", P_AND),
                    LogicOp::Or => (r" \vee ", P_OR),
                    LogicOp::Xor => (r" \oplus ", P_OR),
                    LogicOp::Not => unreachable!(),
                };
                let mut v = Vec::new();
                for (k, a) in args.iter().enumerate() {
                    if k > 0 {
                        v.push(lt(sep));
                    }
                    v.push(LTask::Visit(a.clone(), p + 1));
                }
                v
            }
        },
        Node::Add(terms) => latex_add_tasks(terms),
        Node::Mul(_) | Node::Pow(..) => {
            if let Node::Pow(b, x) = e.node()
                && neg_exponent(e).is_none()
            {
                if let Some(n) = unit_root_index(x) {
                    if n == 2 {
                        return vec![lt(r"\sqrt{"), LTask::Visit(b.clone(), 0), lt("}")];
                    }
                    return vec![
                        LTask::Text(format!(r"\sqrt[{n}]{{")),
                        LTask::Visit(b.clone(), 0),
                        lt("}"),
                    ];
                }
                let brace_base = match b.node() {
                    Node::Fn(..) => true,
                    Node::Sym(s) => split_symbol(s).1.is_some(),
                    _ => false,
                };
                return if brace_base {
                    vec![
                        lt("{"),
                        LTask::Visit(b.clone(), P_POW + 1),
                        lt("}^{"),
                        LTask::Visit(x.clone(), 0),
                        lt("}"),
                    ]
                } else {
                    vec![
                        LTask::Visit(b.clone(), P_POW + 1),
                        lt("^{"),
                        LTask::Visit(x.clone(), 0),
                        lt("}"),
                    ]
                };
            }
            latex_mul_tasks(e)
        }
    }
}

/// Convert one `Expr` to a LaTeX string (iterative, cancellation-checked, output-bounded).
pub fn to_latex_expr(e: &Expr, ctx: &Context) -> Result<String, SymError> {
    let mut out = String::new();
    let mut stack = vec![LTask::Visit(e.clone(), 0)];
    let mut steps = 0usize;
    while let Some(task) = stack.pop() {
        steps = steps.wrapping_add(1);
        if steps & 255 == 0 {
            ctx.check_cancel()?;
        }
        match task {
            LTask::Text(s) => push_bounded(&mut out, &s)?,
            LTask::Visit(cur, min) => {
                let mut items = expand_latex(&cur);
                if expr_prec(&cur) < min {
                    items.insert(0, lt(r"\left("));
                    items.push(lt(r"\right)"));
                }
                stack.extend(items.into_iter().rev());
            }
        }
    }
    Ok(out)
}

/// Convert a `SymArray` to LaTeX (scalars inline; vectors/matrices in `\left(\begin{array}{...}`).
pub fn to_latex(a: &SymArray, ctx: &Context) -> Result<String, SymError> {
    ctx.check_cancel()?;
    if a.is_empty() {
        return Ok(r"\left(\right)".to_string());
    }
    if a.is_scalar() {
        return to_latex_expr(&a.data[0], ctx);
    }
    let (r, c) = (a.dims[0], a.dims[1]);
    let page = r * c;
    let pages = a.numel() / page.max(1);
    let colspec = "c".repeat(c);
    let mut out = String::new();
    for p in 0..pages {
        if p > 0 {
            push_bounded(&mut out, r",\; ")?;
        }
        push_bounded(&mut out, &format!(r"\left(\begin{{array}}{{{colspec}}} "))?;
        for i in 0..r {
            if i > 0 {
                push_bounded(&mut out, r"\\ ")?;
            }
            for j in 0..c {
                if j > 0 {
                    push_bounded(&mut out, " & ")?;
                }
                let cell = to_latex_expr(&a.data[p * page + i + j * r], ctx)?;
                push_bounded(&mut out, &cell)?;
            }
        }
        push_bounded(&mut out, r" \end{array}\right)")?;
    }
    Ok(out)
}

/// `latex(S)` builtin entry point.
pub fn latex_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let s = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Text(to_latex(&s, ctx)?)])
}

// ===========================================================================
// 2. Presentation MathML printer (`mathml(S)`)
// ===========================================================================

enum MTask {
    Raw(String),
    Visit(Expr, u8),
}

fn mr(s: &str) -> MTask {
    MTask::Raw(s.to_string())
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Single Presentation MathML element for a real float string (from `float_to_matlab`).
fn mathml_float_real(s: &str) -> String {
    let (neg, mag) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let body = if let Some((mant, exp_raw)) = mag.split_once('e') {
        let exp = exp_raw.strip_prefix('+').unwrap_or(exp_raw);
        let exp_elem = if let Some(abs_e) = exp.strip_prefix('-') {
            format!("<mrow><mo>-</mo><mn>{abs_e}</mn></mrow>")
        } else {
            format!("<mn>{exp}</mn>")
        };
        format!("<mrow><mn>{mant}</mn><mo>&#x00D7;</mo><msup><mn>10</mn>{exp_elem}</msup></mrow>")
    } else {
        format!("<mn>{mag}</mn>")
    };
    if neg {
        format!("<mrow><mo>-</mo>{body}</mrow>")
    } else {
        body
    }
}

fn mathml_rbig_abs(r: &RBig) -> String {
    let num = r.numerator().clone().unsigned_abs();
    if r.is_int() {
        format!("<mn>{num}</mn>")
    } else {
        format!("<mfrac><mn>{num}</mn><mn>{}</mn></mfrac>", r.denominator())
    }
}

fn mathml_rbig(r: &RBig) -> String {
    let body = mathml_rbig_abs(r);
    if *r < RBig::ZERO {
        format!("<mrow><mo>-</mo>{body}</mrow>")
    } else {
        body
    }
}

fn mathml_imag_abs(r: &RBig) -> String {
    let abs_num = r.numerator().clone().unsigned_abs();
    let den = r.denominator();
    let i_elem = "<mi mathvariant='normal'>i</mi>";
    if r.is_int() {
        if abs_num == dashu_int::UBig::ONE {
            i_elem.to_string()
        } else {
            format!("<mrow><mn>{abs_num}</mn><mo>&#x2062;</mo>{i_elem}</mrow>")
        }
    } else {
        format!(
            "<mrow><mfrac><mn>{abs_num}</mn><mn>{den}</mn></mfrac><mo>&#x2062;</mo>{i_elem}</mrow>"
        )
    }
}

/// Returns exactly ONE balanced Presentation MathML element for `n`.
fn mathml_number(n: &Number) -> String {
    if let Some(d) = n.float {
        if n.im.is_zero() {
            let raw = crate::float::float_to_matlab(n, d);
            return mathml_float_real(&raw);
        }
        let im_raw = crate::float::float_to_matlab(&Number::real(n.im.clone()), d);
        let im_neg = im_raw.starts_with('-');
        let im_mag = im_raw.strip_prefix('-').unwrap_or(&im_raw);
        let im_elem = format!(
            "<mrow>{}<mo>&#x2062;</mo><mi mathvariant='normal'>i</mi></mrow>",
            mathml_float_real(im_mag)
        );
        if n.re.is_zero() {
            return if im_neg {
                format!("<mrow><mo>-</mo>{im_elem}</mrow>")
            } else {
                im_elem
            };
        }
        let re_raw = crate::float::float_to_matlab(&Number::real(n.re.clone()), d);
        let re_elem = mathml_float_real(&re_raw);
        let op = if im_neg { "-" } else { "+" };
        return format!("<mrow>{re_elem}<mo>{op}</mo>{im_elem}</mrow>");
    }
    if n.is_real() {
        return mathml_rbig(&n.re);
    }
    let im_neg = n.im < RBig::ZERO;
    let im_abs = mathml_imag_abs(&n.im);
    if n.re.is_zero() {
        return if im_neg {
            format!("<mrow><mo>-</mo>{im_abs}</mrow>")
        } else {
            im_abs
        };
    }
    let re_elem = mathml_rbig(&n.re);
    let op = if im_neg { "-" } else { "+" };
    format!("<mrow>{re_elem}<mo>{op}</mo>{im_abs}</mrow>")
}

fn mathml_symbol(name: &str) -> String {
    if let Some(tag) = name.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return match tag {
            "integer" => "<mi mathvariant='double-struck'>Z</mi>".to_string(),
            "real" => "<mi mathvariant='double-struck'>R</mi>".to_string(),
            "rational" => "<mi mathvariant='double-struck'>Q</mi>".to_string(),
            "complex" => "<mi mathvariant='double-struck'>C</mi>".to_string(),
            other => format!("<mi>{}</mi>", xml_escape(other)),
        };
    }
    let (base, sub) = split_symbol(name);
    let base_elem = if let Some((_, ent)) = greek_info(&base) {
        format!("<mi>{ent}</mi>")
    } else {
        format!("<mi>{}</mi>", xml_escape(&base))
    };
    match sub {
        None => base_elem,
        Some(s) => {
            let sub_elem = if s.chars().all(|c| c.is_ascii_digit()) {
                format!("<mn>{s}</mn>")
            } else if s.contains(',')
                && s.split(',')
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            {
                let mut inner = String::from("<mrow>");
                for (k, p) in s.split(',').enumerate() {
                    if k > 0 {
                        inner.push_str("<mo>,</mo>");
                    }
                    inner.push_str("<mn>");
                    inner.push_str(p);
                    inner.push_str("</mn>");
                }
                inner.push_str("</mrow>");
                inner
            } else if let Some((_, ent)) = greek_info(&s) {
                format!("<mi>{ent}</mi>")
            } else {
                format!("<mi>{}</mi>", xml_escape(&s))
            };
            format!("<msub>{base_elem}{sub_elem}</msub>")
        }
    }
}

fn mathml_call_tasks(head_elem: &str, args: &[Expr]) -> Vec<MTask> {
    let mut v = vec![MTask::Raw(format!("<mrow>{head_elem}<mo>(</mo>"))];
    for (k, a) in args.iter().enumerate() {
        if k > 0 {
            v.push(mr("<mo>,</mo>"));
        }
        v.push(MTask::Visit(a.clone(), 0));
    }
    v.push(mr("<mo>)</mo></mrow>"));
    v
}

fn mathml_add_tasks(terms: &[Expr]) -> Vec<MTask> {
    if terms.is_empty() {
        return vec![mr("<mn>0</mn>")];
    }
    let sorted = sort_add_terms(terms);
    let mut v = vec![mr("<mrow>")];
    for (k, term) in sorted.into_iter().enumerate() {
        if let Node::Num(n) = term.node()
            && !n.is_real()
        {
            // Emit real and imaginary pieces cleanly into the sum mrow.
            if k == 0 {
                v.push(MTask::Raw(mathml_number(n)));
            } else if !n.re.is_zero() {
                if n.re < RBig::ZERO {
                    v.push(mr("<mo>-</mo>"));
                    v.push(MTask::Raw(mathml_number(&Number::new(
                        -n.re.clone(),
                        RBig::ZERO,
                    ))));
                } else {
                    v.push(mr("<mo>+</mo>"));
                    v.push(MTask::Raw(mathml_number(&Number::new(
                        n.re.clone(),
                        RBig::ZERO,
                    ))));
                }
                let im_neg = n.im < RBig::ZERO;
                v.push(mr(if im_neg { "<mo>-</mo>" } else { "<mo>+</mo>" }));
                let abs_im = if im_neg { -n.im.clone() } else { n.im.clone() };
                v.push(MTask::Raw(mathml_number(&Number {
                    re: RBig::ZERO,
                    im: abs_im,
                    float: n.float,
                })));
            } else {
                let im_neg = n.im < RBig::ZERO;
                v.push(mr(if im_neg { "<mo>-</mo>" } else { "<mo>+</mo>" }));
                let abs_im = if im_neg { -n.im.clone() } else { n.im.clone() };
                v.push(MTask::Raw(mathml_number(&Number {
                    re: RBig::ZERO,
                    im: abs_im,
                    float: n.float,
                })));
            }
            continue;
        }
        if is_negative_term(term) {
            v.push(mr("<mo>-</mo>"));
            v.push(MTask::Visit(crate::expr::neg(term), P_ADD + 1));
        } else {
            if k > 0 {
                v.push(mr("<mo>+</mo>"));
            }
            v.push(MTask::Visit(term.clone(), P_ADD + 1));
        }
    }
    v.push(mr("</mrow>"));
    v
}

fn mathml_mul_tasks(e: &Expr) -> Vec<MTask> {
    let parts = decompose_mul(e);
    let has_p = !parts.p.is_one() || (parts.num_f.is_empty() && parts.complex_tail.is_none());
    let has_q = !parts.q.is_one();
    let den_total = usize::from(has_q) + parts.den_f.len();
    let num_total =
        usize::from(has_p) + parts.num_f.len() + usize::from(parts.complex_tail.is_some());
    let num_min = if den_total > 0 && num_total == 1 {
        0
    } else {
        P_MUL
    };
    let den_min = if den_total == 1 { 0 } else { P_MUL };

    let mut num_items: Vec<MTask> = Vec::new();
    let mut num_count = 0usize;
    let mut prev_is_num = false;

    if has_p {
        num_items.push(MTask::Raw(mathml_number(&parts.p)));
        num_count += 1;
        prev_is_num = true;
    }
    for f in parts.num_f {
        if num_count > 0 {
            if prev_is_num && starts_with_number(&f) {
                num_items.push(mr("<mo>&#x22C5;</mo>"));
            } else {
                num_items.push(mr("<mo>&#x2062;</mo>"));
            }
        }
        prev_is_num = matches!(f.node(), Node::Num(_));
        num_items.push(MTask::Visit(f, num_min));
        num_count += 1;
    }
    if let Some(z) = parts.complex_tail {
        if num_count > 0 {
            num_items.push(mr("<mo>&#x2062;</mo>"));
        }
        let s = mathml_number(&z);
        if z.re.is_zero() && z.im > RBig::ZERO {
            num_items.push(MTask::Raw(s));
        } else {
            num_items.push(MTask::Raw(format!("<mrow><mo>(</mo>{s}<mo>)</mo></mrow>")));
        }
        num_count += 1;
    }

    let mut den_items: Vec<MTask> = Vec::new();
    let mut den_count = 0usize;
    let mut den_prev_num = false;
    if has_q {
        den_items.push(MTask::Raw(mathml_number(&parts.q)));
        den_count += 1;
        den_prev_num = true;
    }
    for f in parts.den_f {
        if den_count > 0 {
            if den_prev_num && starts_with_number(&f) {
                den_items.push(mr("<mo>&#x22C5;</mo>"));
            } else {
                den_items.push(mr("<mo>&#x2062;</mo>"));
            }
        }
        den_prev_num = matches!(f.node(), Node::Num(_));
        den_items.push(MTask::Visit(f, den_min));
        den_count += 1;
    }

    let wrap_row = |items: Vec<MTask>, count: usize| -> Vec<MTask> {
        if count <= 1 {
            items
        } else {
            let mut r = Vec::with_capacity(items.len() + 2);
            r.push(mr("<mrow>"));
            r.extend(items);
            r.push(mr("</mrow>"));
            r
        }
    };

    if den_count == 0 {
        let mut v = Vec::new();
        if parts.negative {
            v.push(mr("<mrow><mo>-</mo>"));
            v.extend(wrap_row(num_items, num_count));
            v.push(mr("</mrow>"));
        } else {
            v.extend(wrap_row(num_items, num_count));
        }
        return v;
    }

    let mut v = Vec::new();
    if parts.negative {
        v.push(mr("<mrow><mo>-</mo>"));
    }
    v.push(mr("<mfrac>"));
    v.extend(wrap_row(num_items, num_count));
    v.extend(wrap_row(den_items, den_count));
    v.push(mr("</mfrac>"));
    if parts.negative {
        v.push(mr("</mrow>"));
    }
    v
}

fn mathml_fn_tasks(f: &Func, args: &[Expr]) -> Vec<MTask> {
    match (f, args) {
        (Func::Exp, [x]) => vec![
            mr("<msup><mi mathvariant='normal'>e</mi>"),
            MTask::Visit(x.clone(), 0),
            mr("</msup>"),
        ],
        (Func::Abs, [x]) => vec![
            mr("<mrow><mo>|</mo>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>|</mo></mrow>"),
        ],
        (Func::Floor, [x]) => vec![
            mr("<mrow><mo>&#x230A;</mo>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>&#x230B;</mo></mrow>"),
        ],
        (Func::Ceil, [x]) => vec![
            mr("<mrow><mo>&#x2308;</mo>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>&#x2309;</mo></mrow>"),
        ],
        (Func::Conj, [x]) => vec![
            mr("<mover>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>&#x00AF;</mo></mover>"),
        ],
        (Func::Factorial, [x]) => {
            let atomic = matches!(x.node(), Node::Sym(_) | Node::Const(_))
                || x.as_number()
                    .is_some_and(|n| n.is_integer() && !n.is_negative());
            if atomic {
                vec![
                    mr("<mrow>"),
                    MTask::Visit(x.clone(), 0),
                    mr("<mo>!</mo></mrow>"),
                ]
            } else {
                vec![
                    mr("<mrow><mo>(</mo>"),
                    MTask::Visit(x.clone(), 0),
                    mr("<mo>)</mo><mo>!</mo></mrow>"),
                ]
            }
        }
        (Func::Nchoosek, [n, k]) => vec![
            mr("<mrow><mo>(</mo><mfrac linethickness='0'>"),
            MTask::Visit(n.clone(), 0),
            MTask::Visit(k.clone(), 0),
            mr("</mfrac><mo>)</mo></mrow>"),
        ],
        (Func::Gamma, _) | (Func::Igamma, _) => mathml_call_tasks("<mi>&#x0393;</mi>", args),
        (Func::Beta, _) => mathml_call_tasks("<mi mathvariant='normal'>B</mi>", args),
        (Func::Psi, _) => mathml_call_tasks("<mi>&#x03C8;</mi>", args),
        (Func::Heaviside, _) => mathml_call_tasks("<mi>&#x03B8;</mi>", args),
        (Func::Dirac, [x]) => mathml_call_tasks("<mi>&#x03B4;</mi>", std::slice::from_ref(x)),
        (Func::Dirac, [n, x]) => vec![
            mr("<mrow><msup><mi>&#x03B4;</mi><mrow><mo>(</mo>"),
            MTask::Visit(n.clone(), 0),
            mr("<mo>)</mo></mrow></msup><mo>(</mo>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>)</mo></mrow>"),
        ],
        (Func::KroneckerDelta, [m]) => vec![
            mr("<msub><mi>&#x03B4;</mi><mrow>"),
            MTask::Visit(m.clone(), 0),
            mr("<mo>,</mo><mn>0</mn></mrow></msub>"),
        ],
        (Func::KroneckerDelta, [m, n]) => vec![
            mr("<msub><mi>&#x03B4;</mi><mrow>"),
            MTask::Visit(m.clone(), 0),
            mr("<mo>,</mo>"),
            MTask::Visit(n.clone(), 0),
            mr("</mrow></msub>"),
        ],
        (Func::Piecewise, _) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            let mut v = vec![mr("<mrow><mo>{</mo><mtable>")];
            for (cond, val) in branches {
                v.push(mr("<mtr><mtd>"));
                v.push(MTask::Visit(val, 0));
                v.push(mr("</mtd><mtd>"));
                if matches!(cond.node(), Node::Bool(true)) {
                    v.push(mr("<mtext>otherwise</mtext>"));
                } else {
                    v.push(mr("<mrow><mtext>if&#x00A0;</mtext>"));
                    v.push(MTask::Visit(cond, 0));
                    v.push(mr("</mrow>"));
                }
                v.push(mr("</mtd></mtr>"));
            }
            if let Some(vo) = otherwise {
                v.push(mr("<mtr><mtd>"));
                v.push(MTask::Visit(vo, 0));
                v.push(mr("</mtd><mtd><mtext>otherwise</mtext></mtd></mtr>"));
            }
            v.push(mr("</mtable></mrow>"));
            v
        }
        (Func::Named(name), _) => mathml_named_fn_tasks(name, args),
        _ => {
            let head = format!("<mi>{}</mi>", xml_escape(f.name()));
            mathml_call_tasks(&head, args)
        }
    }
}

fn mathml_named_fn_tasks(name: &str, args: &[Expr]) -> Vec<MTask> {
    match (name, args) {
        ("int", [f, x]) => vec![
            mr("<mrow><mo>&#x222B;</mo>"),
            MTask::Visit(f.clone(), P_ADD + 1),
            mr("<mspace width='0.167em'/><mi mathvariant='normal'>d</mi>"),
            MTask::Visit(x.clone(), P_ATOM),
            mr("</mrow>"),
        ],
        ("int", [f, x, a, b]) => vec![
            mr("<mrow><msubsup><mo>&#x222B;</mo>"),
            MTask::Visit(a.clone(), 0),
            MTask::Visit(b.clone(), 0),
            mr("</msubsup>"),
            MTask::Visit(f.clone(), P_ADD + 1),
            mr("<mspace width='0.167em'/><mi mathvariant='normal'>d</mi>"),
            MTask::Visit(x.clone(), P_ATOM),
            mr("</mrow>"),
        ],
        ("diff", [f, x]) => vec![
            mr("<mrow><mfrac><mo>&#x2202;</mo><mrow><mo>&#x2202;</mo>"),
            MTask::Visit(x.clone(), P_ATOM),
            mr("</mrow></mfrac>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("diff", [f, x, n]) if positive_int_u64(n).is_some_and(|k| k >= 2) => {
            let k = positive_int_u64(n).unwrap_or(2);
            vec![
                MTask::Raw(format!(
                    "<mrow><mfrac><msup><mo>&#x2202;</mo><mn>{k}</mn></msup><mrow><mo>&#x2202;</mo><msup>"
                )),
                MTask::Visit(x.clone(), P_ATOM),
                MTask::Raw(format!("<mn>{k}</mn></msup></mrow></mfrac>")),
                MTask::Visit(f.clone(), P_MUL),
                mr("</mrow>"),
            ]
        }
        ("diff", [f, rest @ ..])
            if rest.len() >= 2 && rest.iter().all(|v| matches!(v.node(), Node::Sym(_))) =>
        {
            let order = rest.len();
            let grouped = group_diff_vars(rest);
            let mut v = vec![MTask::Raw(format!(
                "<mrow><mfrac><msup><mo>&#x2202;</mo><mn>{order}</mn></msup><mrow>"
            ))];
            for (var, count) in grouped {
                v.push(mr("<mo>&#x2202;</mo>"));
                if count > 1 {
                    v.push(mr("<msup>"));
                    v.push(MTask::Visit(var, P_ATOM));
                    v.push(MTask::Raw(format!("<mn>{count}</mn></msup>")));
                } else {
                    v.push(MTask::Visit(var, P_ATOM));
                }
            }
            v.push(mr("</mrow></mfrac>"));
            v.push(MTask::Visit(f.clone(), P_MUL));
            v.push(mr("</mrow>"));
            v
        }
        ("symsum", [f, k]) => vec![
            mr("<mrow><munder><mo>&#x2211;</mo>"),
            MTask::Visit(k.clone(), 0),
            mr("</munder>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("symsum", [f, k, a, b]) => vec![
            mr("<mrow><munderover><mo>&#x2211;</mo><mrow>"),
            MTask::Visit(k.clone(), 0),
            mr("<mo>=</mo>"),
            MTask::Visit(a.clone(), 0),
            mr("</mrow>"),
            MTask::Visit(b.clone(), 0),
            mr("</munderover>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("symprod", [f, k]) => vec![
            mr("<mrow><munder><mo>&#x220F;</mo>"),
            MTask::Visit(k.clone(), 0),
            mr("</munder>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("symprod", [f, k, a, b]) => vec![
            mr("<mrow><munderover><mo>&#x220F;</mo><mrow>"),
            MTask::Visit(k.clone(), 0),
            mr("<mo>=</mo>"),
            MTask::Visit(a.clone(), 0),
            mr("</mrow>"),
            MTask::Visit(b.clone(), 0),
            mr("</munderover>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("limit", [f, x, a]) => vec![
            mr("<mrow><munder><mo>lim</mo><mrow>"),
            MTask::Visit(x.clone(), 0),
            mr("<mo>&#x2192;</mo>"),
            MTask::Visit(a.clone(), 0),
            mr("</mrow></munder>"),
            MTask::Visit(f.clone(), P_MUL),
            mr("</mrow>"),
        ],
        ("limit", [f, x, a, dir]) => {
            let dir_sign = match dir.node() {
                Node::Sym(s) if s.eq_ignore_ascii_case("right") => Some("+"),
                Node::Sym(s) if s.eq_ignore_ascii_case("left") => Some("-"),
                _ => None,
            };
            let mut v = vec![
                mr("<mrow><munder><mo>lim</mo><mrow>"),
                MTask::Visit(x.clone(), 0),
                mr("<mo>&#x2192;</mo>"),
            ];
            if let Some(sign) = dir_sign {
                v.push(mr("<msup>"));
                v.push(MTask::Visit(a.clone(), 0));
                v.push(MTask::Raw(format!("<mo>{sign}</mo></msup>")));
            } else {
                v.push(MTask::Visit(a.clone(), 0));
            }
            v.push(mr("</mrow></munder>"));
            v.push(MTask::Visit(f.clone(), P_MUL));
            v.push(mr("</mrow>"));
            v
        }
        ("in", [x, set]) => vec![
            mr("<mrow>"),
            MTask::Visit(x.clone(), P_REL + 1),
            mr("<mo>&#x2208;</mo>"),
            MTask::Visit(set.clone(), P_REL + 1),
            mr("</mrow>"),
        ],
        ("zeta", _) => mathml_call_tasks("<mi>&#x03B6;</mi>", args),
        _ => {
            let head = if let Some((_, ent)) = greek_info(name) {
                format!("<mi>{ent}</mi>")
            } else {
                format!("<mi>{}</mi>", xml_escape(name))
            };
            mathml_call_tasks(&head, args)
        }
    }
}

/// Every expansion produces EXACTLY ONE balanced Presentation MathML element.
fn expand_mathml(e: &Expr) -> Vec<MTask> {
    match e.node() {
        Node::Num(n) => vec![MTask::Raw(mathml_number(n))],
        Node::Sym(s) => vec![MTask::Raw(mathml_symbol(s))],
        Node::Const(c) => vec![mr(match c {
            Const::Pi => "<mi>&#x03C0;</mi>",
            Const::E => "<mi mathvariant='normal'>e</mi>",
            Const::Inf => "<mi>&#x221E;</mi>",
            Const::NaN => "<mi>NaN</mi>",
        })],
        Node::Bool(b) => vec![mr(if *b {
            "<mi>true</mi>"
        } else {
            "<mi>false</mi>"
        })],
        Node::Fn(f, args) => mathml_fn_tasks(f, args),
        Node::Rel(op, a, b) => {
            let sym = match op {
                RelOp::Eq => "=",
                RelOp::Ne => "&#x2260;",
                RelOp::Lt => "&lt;",
                RelOp::Le => "&#x2264;",
                RelOp::Gt => "&gt;",
                RelOp::Ge => "&#x2265;",
            };
            vec![
                mr("<mrow>"),
                MTask::Visit(a.clone(), P_REL + 1),
                MTask::Raw(format!("<mo>{sym}</mo>")),
                MTask::Visit(b.clone(), P_REL + 1),
                mr("</mrow>"),
            ]
        }
        Node::Logic(op, args) => match op {
            LogicOp::Not => {
                let mut v = vec![mr("<mrow><mo>&#x00AC;</mo>")];
                for a in args {
                    v.push(MTask::Visit(a.clone(), P_ATOM));
                }
                v.push(mr("</mrow>"));
                v
            }
            LogicOp::And | LogicOp::Or | LogicOp::Xor => {
                let (sym, p) = match op {
                    LogicOp::And => ("&#x2227;", P_AND),
                    LogicOp::Or => ("&#x2228;", P_OR),
                    LogicOp::Xor => ("&#x2295;", P_OR),
                    LogicOp::Not => unreachable!(),
                };
                let mut v = vec![mr("<mrow>")];
                for (k, a) in args.iter().enumerate() {
                    if k > 0 {
                        v.push(MTask::Raw(format!("<mo>{sym}</mo>")));
                    }
                    v.push(MTask::Visit(a.clone(), p + 1));
                }
                v.push(mr("</mrow>"));
                v
            }
        },
        Node::Add(terms) => mathml_add_tasks(terms),
        Node::Mul(_) | Node::Pow(..) => {
            if let Node::Pow(b, x) = e.node()
                && neg_exponent(e).is_none()
            {
                if let Some(n) = unit_root_index(x) {
                    if n == 2 {
                        return vec![mr("<msqrt>"), MTask::Visit(b.clone(), 0), mr("</msqrt>")];
                    }
                    return vec![
                        mr("<mroot>"),
                        MTask::Visit(b.clone(), 0),
                        MTask::Raw(format!("<mn>{n}</mn></mroot>")),
                    ];
                }
                return vec![
                    mr("<msup>"),
                    MTask::Visit(b.clone(), P_POW + 1),
                    MTask::Visit(x.clone(), 0),
                    mr("</msup>"),
                ];
            }
            mathml_mul_tasks(e)
        }
    }
}

/// Convert one `Expr` to inner Presentation MathML (without the outer `<math>` wrapper).
pub fn to_mathml_inner(e: &Expr, ctx: &Context) -> Result<String, SymError> {
    let mut out = String::new();
    let mut stack = vec![MTask::Visit(e.clone(), 0)];
    let mut steps = 0usize;
    while let Some(task) = stack.pop() {
        steps = steps.wrapping_add(1);
        if steps & 255 == 0 {
            ctx.check_cancel()?;
        }
        match task {
            MTask::Raw(s) => push_bounded(&mut out, &s)?,
            MTask::Visit(cur, min) => {
                let mut items = expand_mathml(&cur);
                if expr_prec(&cur) < min {
                    items.insert(0, mr("<mrow><mo>(</mo>"));
                    items.push(mr("<mo>)</mo></mrow>"));
                }
                stack.extend(items.into_iter().rev());
            }
        }
    }
    Ok(out)
}

/// Convert a `SymArray` to Presentation MathML wrapped in `<math xmlns='http://www.w3.org/1998/Math/MathML'>...</math>`.
pub fn to_mathml(a: &SymArray, ctx: &Context) -> Result<String, SymError> {
    ctx.check_cancel()?;
    let mut out = String::from("<math xmlns='http://www.w3.org/1998/Math/MathML'>");
    if a.is_empty() {
        push_bounded(&mut out, "<mrow><mo>(</mo><mo>)</mo></mrow>")?;
    } else if a.is_scalar() {
        let body = to_mathml_inner(&a.data[0], ctx)?;
        push_bounded(&mut out, &body)?;
    } else {
        let (r, c) = (a.dims[0], a.dims[1]);
        let page = r * c;
        let pages = a.numel() / page.max(1);
        if pages > 1 {
            push_bounded(&mut out, "<mrow>")?;
        }
        for p in 0..pages {
            if p > 0 {
                push_bounded(&mut out, "<mo>,</mo>")?;
            }
            push_bounded(&mut out, "<mrow><mo>(</mo><mtable>")?;
            for i in 0..r {
                push_bounded(&mut out, "<mtr>")?;
                for j in 0..c {
                    push_bounded(&mut out, "<mtd>")?;
                    let cell = to_mathml_inner(&a.data[p * page + i + j * r], ctx)?;
                    push_bounded(&mut out, &cell)?;
                    push_bounded(&mut out, "</mtd>")?;
                }
                push_bounded(&mut out, "</mtr>")?;
            }
            push_bounded(&mut out, "</mtable><mo>)</mo></mrow>")?;
        }
        if pages > 1 {
            push_bounded(&mut out, "</mrow>")?;
        }
    }
    push_bounded(&mut out, "</math>")?;
    Ok(out)
}

/// `mathml(S)` builtin entry point.
pub fn mathml_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let s = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Text(to_mathml(&s, ctx)?)])
}

// ===========================================================================
// 3. `texlabel(f)` and `texlabel(f, 'literal')`
// ===========================================================================

fn texlabel_literal(s: &str, ctx: &Context) -> Result<String, SymError> {
    let mut out = String::with_capacity(s.len());
    for (idx, c) in s.chars().enumerate() {
        if idx & 255 == 0 {
            ctx.check_cancel()?;
        }
        match c {
            '_' => push_bounded(&mut out, r"\_")?,
            '^' => push_bounded(&mut out, r"\^")?,
            '\\' => push_bounded(&mut out, r"\\")?,
            _ => {
                let mut buf = [0u8; 4];
                push_bounded(&mut out, c.encode_utf8(&mut buf))?;
            }
        }
    }
    Ok(out)
}

fn texlabel_ident(ident: &str, is_call: bool) -> String {
    if is_call {
        return ident.to_string();
    }
    if ident == "Inf" {
        return r"\infty".to_string();
    }
    let (base, sub) = split_symbol(ident);
    let base_tex = match greek_info(&base) {
        Some((cmd, _)) => cmd.to_string(),
        None => base,
    };
    match sub {
        None => base_tex,
        Some(s) => {
            let sub_tex = match greek_info(&s) {
                Some((cmd, _)) => cmd.to_string(),
                None => s,
            };
            format!("{base_tex}_{{{sub_tex}}}")
        }
    }
}

/// Scan an identifier starting at `chars[i]`, returning `(ident, end_idx)`.
fn scan_ident(chars: &[char], i: usize) -> (String, usize) {
    let mut j = i;
    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
        j += 1;
    }
    (chars[i..j].iter().collect(), j)
}

/// Scan a numeric literal starting at `chars[i]`, returning `(text, end_idx)`.
fn scan_number(chars: &[char], i: usize) -> (String, usize) {
    let mut j = i;
    while j < chars.len() && chars[j].is_ascii_digit() {
        j += 1;
    }
    if j < chars.len()
        && chars[j] == '.'
        && !matches!(chars.get(j + 1), Some('*' | '/' | '\\' | '^' | '\''))
    {
        j += 1;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
    }
    if j < chars.len() && matches!(chars[j], 'e' | 'E') {
        let mut k = j + 1;
        if k < chars.len() && matches!(chars[k], '+' | '-') {
            k += 1;
        }
        if k < chars.len() && chars[k].is_ascii_digit() {
            while k < chars.len() && chars[k].is_ascii_digit() {
                k += 1;
            }
            j = k;
        }
    }
    if j < chars.len()
        && matches!(chars[j], 'i' | 'j')
        && !chars
            .get(j + 1)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
    {
        j += 1;
    }
    (chars[i..j].iter().collect(), j)
}

/// Find the index of the matching closing delimiter for `open` at `open_idx`, or `None` if unbalanced.
fn find_matching_delim(chars: &[char], open_idx: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &c) in chars.iter().enumerate().skip(open_idx) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

/// Find the index of the matching `)` for `(` at `open_idx`, or `None` if unbalanced.
fn find_matching_paren(chars: &[char], open_idx: usize) -> Option<usize> {
    find_matching_delim(chars, open_idx, '(', ')')
}

enum TexTask {
    Literal(String),
    Scan(usize, usize), // slice chars[start..end]
}

enum TexBase {
    Ident(String),
    Call(String, String, usize, usize), // (name, gap_before_paren, inner_start, inner_end)
    Number(String),
    Paren(usize, usize),   // (inner_start, inner_end)
    Bracket(usize, usize), // (inner_start, inner_end)
}

enum TexExp {
    Literal(String),
    Call(String, usize, usize),       // (name, inner_start, inner_end)
    Paren(usize, usize),              // (inner_start, inner_end)
    SignedTail(String, usize, usize), // (sign prefix, tail_start, tail_end)
}

fn scan_power_op(chars: &[char], pos: usize, end: usize) -> Option<usize> {
    let mut j = pos;
    while j < end && chars[j] == ' ' {
        j += 1;
    }
    if j < end && chars[j] == '^' {
        Some(j + 1)
    } else if j + 1 < end && chars[j] == '.' && chars[j + 1] == '^' {
        Some(j + 2)
    } else {
        None
    }
}

fn scan_power_atom(chars: &[char], i: usize, end: usize) -> Option<(TexBase, usize)> {
    if i >= end {
        return None;
    }
    let c = chars[i];
    if c == '(' {
        let close = find_matching_paren(&chars[..end], i)?;
        return Some((TexBase::Paren(i + 1, close), close + 1));
    }
    if c == '[' {
        let close = find_matching_delim(&chars[..end], i, '[', ']')?;
        return Some((TexBase::Bracket(i + 1, close), close + 1));
    }
    if c.is_ascii_alphabetic() {
        let (ident, next_i) = scan_ident(&chars[..end], i);
        let mut k = next_i;
        while k < end && chars[k] == ' ' {
            k += 1;
        }
        if k < end
            && chars[k] == '('
            && let Some(close) = find_matching_paren(&chars[..end], k)
        {
            let gap: String = chars[next_i..k].iter().collect();
            return Some((TexBase::Call(ident, gap, k + 1, close), close + 1));
        }
        return Some((TexBase::Ident(ident), next_i));
    }
    if c.is_ascii_digit() {
        let (num, next_i) = scan_number(&chars[..end], i);
        return Some((TexBase::Number(num), next_i));
    }
    None
}

/// Scan a signed exponent tail after `^`: in MATLAB, `2^-3^2` parses as `2^-(3^2)`,
/// so unary `+`/`-` captures the remainder of the power level.
fn scan_signed_tail(chars: &[char], start: usize, end: usize) -> Option<(String, usize, usize)> {
    let mut j = start;
    let mut signs = String::new();
    while j < end && matches!(chars[j], '+' | '-') {
        signs.push(chars[j]);
        j += 1;
        while j < end && chars[j] == ' ' {
            j += 1;
        }
    }
    if signs.is_empty() {
        return None;
    }
    let expr_start = j;
    let (_, mut pos) = scan_power_atom(chars, expr_start, end)?;
    while let Some(after_op) = scan_power_op(chars, pos, end) {
        let mut k = after_op;
        while k < end && chars[k] == ' ' {
            k += 1;
        }
        while k < end && matches!(chars[k], '+' | '-') {
            k += 1;
            while k < end && chars[k] == ' ' {
                k += 1;
            }
        }
        let Some((_, next_pos)) = scan_power_atom(chars, k, end) else {
            break;
        };
        pos = next_pos;
    }
    Some((signs, expr_start, pos))
}

/// Scan one or more chained `^` / `.^` exponents starting at `pos` in MATLAB left-to-right order.
fn scan_power_chain(chars: &[char], mut pos: usize, end: usize) -> (Vec<TexExp>, usize) {
    let mut exps = Vec::new();
    while let Some(after_op) = scan_power_op(chars, pos, end) {
        let mut j = after_op;
        while j < end && chars[j] == ' ' {
            j += 1;
        }
        if j < end && matches!(chars[j], '+' | '-') {
            if let Some((signs, expr_start, tail_end)) = scan_signed_tail(chars, j, end) {
                exps.push(TexExp::SignedTail(signs, expr_start, tail_end));
                pos = tail_end;
            }
            break;
        }
        let Some((atom, next_pos)) = scan_power_atom(chars, j, end) else {
            break;
        };
        let exp = match atom {
            TexBase::Paren(s, e) => TexExp::Paren(s, e),
            TexBase::Bracket(s, e) => TexExp::Paren(s.saturating_sub(1), e + 1),
            TexBase::Number(n) => TexExp::Literal(n),
            TexBase::Ident(id) => TexExp::Literal(texlabel_ident(&id, false)),
            TexBase::Call(id, _, s, e) => TexExp::Call(id, s, e),
        };
        exps.push(exp);
        pos = next_pos;
    }
    (exps, pos)
}

fn push_power_chain_tasks(
    stack: &mut Vec<TexTask>,
    base: TexBase,
    exps: Vec<TexExp>,
    chain_end: usize,
    end: usize,
) {
    let k = exps.len();
    stack.push(TexTask::Scan(chain_end, end));
    for (idx, exp) in exps.into_iter().enumerate().rev() {
        let close = if idx + 1 < k { "}}" } else { "}" };
        stack.push(TexTask::Literal(close.to_string()));
        match exp {
            TexExp::Literal(s) => stack.push(TexTask::Literal(s)),
            TexExp::Paren(s, e) => stack.push(TexTask::Scan(s, e)),
            TexExp::Call(id, s, e) => {
                stack.push(TexTask::Literal(")".to_string()));
                stack.push(TexTask::Scan(s, e));
                stack.push(TexTask::Literal(format!("{id}(")));
            }
            TexExp::SignedTail(signs, s, e) => {
                stack.push(TexTask::Scan(s, e));
                stack.push(TexTask::Literal(signs));
            }
        }
        stack.push(TexTask::Literal("^{".to_string()));
    }
    match base {
        TexBase::Ident(id) => stack.push(TexTask::Literal(texlabel_ident(&id, false))),
        TexBase::Number(n) => stack.push(TexTask::Literal(n)),
        TexBase::Paren(s, e) => {
            stack.push(TexTask::Literal(")".to_string()));
            stack.push(TexTask::Scan(s, e));
            stack.push(TexTask::Literal("(".to_string()));
        }
        TexBase::Bracket(s, e) => {
            stack.push(TexTask::Literal("]".to_string()));
            stack.push(TexTask::Scan(s, e));
            stack.push(TexTask::Literal("[".to_string()));
        }
        TexBase::Call(id, gap, s, e) => {
            stack.push(TexTask::Literal(")".to_string()));
            stack.push(TexTask::Scan(s, e));
            stack.push(TexTask::Literal(format!("{id}{gap}(")));
        }
    }
    if k > 1 {
        stack.push(TexTask::Literal("{".repeat(k - 1)));
    }
}

/// Convert MATLAB expression text into MATLAB TeX-interpreter markup (iterative).
fn texlabel_convert(input: &str, ctx: &Context) -> Result<String, SymError> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    let mut stack: Vec<TexTask> = vec![TexTask::Scan(0, chars.len())];
    let mut steps = 0usize;

    while let Some(task) = stack.pop() {
        steps = steps.wrapping_add(1);
        if steps & 255 == 0 {
            ctx.check_cancel()?;
        }
        match task {
            TexTask::Literal(s) => push_bounded(&mut out, &s)?,
            TexTask::Scan(start, end) => {
                let mut i = start;
                while i < end {
                    steps = steps.wrapping_add(1);
                    if steps & 255 == 0 {
                        ctx.check_cancel()?;
                    }
                    let c = chars[i];
                    // Relational multi-char operators
                    if c == '<' && i + 1 < end && chars[i + 1] == '=' {
                        push_bounded(&mut out, r"\leq")?;
                        i += 2;
                        continue;
                    }
                    if c == '>' && i + 1 < end && chars[i + 1] == '=' {
                        push_bounded(&mut out, r"\geq")?;
                        i += 2;
                        continue;
                    }
                    if c == '~' && i + 1 < end && chars[i + 1] == '=' {
                        push_bounded(&mut out, r"\neq")?;
                        i += 2;
                        continue;
                    }
                    if c == '=' && i + 1 < end && chars[i + 1] == '=' {
                        push_bounded(&mut out, "=")?;
                        i += 2;
                        continue;
                    }
                    // Primary atom followed by a power chain (`^` / `.^`), grouped left-to-right
                    if (c == '(' || c == '[' || c.is_ascii_alphabetic() || c.is_ascii_digit())
                        && let Some((base, base_end)) = scan_power_atom(&chars, i, end)
                    {
                        let (exps, chain_end) = scan_power_chain(&chars, base_end, end);
                        if !exps.is_empty() {
                            push_power_chain_tasks(&mut stack, base, exps, chain_end, end);
                            break;
                        }
                    }
                    // Fallback for standalone `^` or `.^` without a recognized preceding atom
                    let is_pow = c == '^' || (c == '.' && i + 1 < end && chars[i + 1] == '^');
                    if is_pow {
                        let (exps, chain_end) = scan_power_chain(&chars, i, end);
                        if !exps.is_empty() {
                            push_power_chain_tasks(
                                &mut stack,
                                TexBase::Number(String::new()),
                                exps,
                                chain_end,
                                end,
                            );
                            break;
                        }
                        let after_op = if c == '.' { i + 2 } else { i + 1 };
                        push_bounded(&mut out, "^")?;
                        i = after_op;
                        continue;
                    }
                    // Multiplication `*` or `.*`
                    let is_mul = c == '*' || (c == '.' && i + 1 < end && chars[i + 1] == '*');
                    if is_mul {
                        let after_op = if c == '.' { i + 2 } else { i + 1 };
                        let mut j = after_op;
                        while j < end && chars[j] == ' ' {
                            j += 1;
                        }
                        // Trim trailing single space before `*` so `a * b` -> `a b`.
                        while out.ends_with(' ') {
                            out.pop();
                        }
                        let prev_digit = out.chars().last().is_some_and(|ch| ch.is_ascii_digit());
                        let next_digit = j < end && chars[j].is_ascii_digit();
                        if prev_digit && next_digit {
                            push_bounded(&mut out, r" \cdot ")?;
                        } else {
                            push_bounded(&mut out, " ")?;
                        }
                        i = j;
                        continue;
                    }
                    // Identifiers (Greek letters, Inf, subscripts, function names)
                    if c.is_ascii_alphabetic() {
                        let (ident, next_i) = scan_ident(&chars[..end], i);
                        let mut k = next_i;
                        while k < end && chars[k] == ' ' {
                            k += 1;
                        }
                        let is_call = k < end && chars[k] == '(';
                        let rendered = texlabel_ident(&ident, is_call);
                        push_bounded(&mut out, &rendered)?;
                        i = next_i;
                        continue;
                    }
                    // Numbers
                    if c.is_ascii_digit() {
                        let (num, next_i) = scan_number(&chars[..end], i);
                        push_bounded(&mut out, &num)?;
                        i = next_i;
                        continue;
                    }
                    // Other characters pass through unchanged
                    let mut buf = [0u8; 4];
                    push_bounded(&mut out, c.encode_utf8(&mut buf))?;
                    i += 1;
                }
            }
        }
    }
    Ok(out)
}

/// Convert a MATLAB expression string or `SymArray` to MATLAB TeX-interpreter markup.
pub fn texlabel_str(input: &str, literal: bool, ctx: &Context) -> Result<String, SymError> {
    if literal {
        texlabel_literal(input, ctx)
    } else {
        texlabel_convert(input, ctx)
    }
}

/// Format a `SymArray` for `texlabel`.
pub fn texlabel_sym(a: &SymArray, literal: bool, ctx: &Context) -> Result<String, SymError> {
    ctx.check_cancel()?;
    if a.is_empty() {
        return Ok("[]".to_string());
    }
    if a.is_scalar() {
        let raw = crate::to_matlab(&a.data[0]);
        return texlabel_str(&raw, literal, ctx);
    }
    let (r, c) = (a.dims[0], a.dims[1]);
    let mut out = String::from("[");
    for i in 0..r {
        if i > 0 {
            push_bounded(&mut out, "; ")?;
        }
        for j in 0..c {
            if j > 0 {
                push_bounded(&mut out, ", ")?;
            }
            let raw = crate::to_matlab(&a.data[i + j * r]);
            let cell = texlabel_str(&raw, literal, ctx)?;
            push_bounded(&mut out, &cell)?;
        }
    }
    push_bounded(&mut out, "]")?;
    Ok(out)
}

/// `texlabel(f)` and `texlabel(f, 'literal')` builtin entry point.
pub fn texlabel_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let literal = match args.get(1) {
        None => false,
        Some(Arg::Text(flag)) if flag == "literal" => true,
        Some(_) => {
            return Err(invalid("Second argument to texlabel must be 'literal'."));
        }
    };
    let text = match &args[0] {
        Arg::Text(s) => texlabel_str(s, literal, ctx)?,
        Arg::Sym(a) => texlabel_sym(a, literal, ctx)?,
        Arg::Double { .. } | Arg::Logical { .. } => {
            let a = to_sym(&args[0], ctx)?;
            texlabel_sym(&a, literal, ctx)?
        }
        Arg::List(_) | Arg::Struct(_) => {
            return Err(invalid(
                "First argument to texlabel must be a symbolic expression or text.",
            ));
        }
    };
    Ok(vec![Arg::Text(text)])
}
