//! Substitution and structure queries (c8): `subs`, `compose`, `has`, `children`, `symType`,
//! `symFunType`, `symvar(s, n)`, `lhs`, `rhs`. Rebuilt trees go through the canonical
//! constructors and known functions are re-evaluated through the registry (sin(pi) -> 0).

use std::cmp::Ordering;
use std::sync::Arc;

use crate::SymError;
use crate::array::SymArray;
use crate::assume;
use crate::eval::Context;
use crate::expr::{Const, Expr, Node, split_coeff, try_add_all, try_mul_all, try_pow};
use crate::funcs::{self, Arg};
use crate::print::to_matlab;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Simultaneous substitution of every `(old, new)` pair, with a default context.
pub fn subs_map(e: &Expr, pairs: &[(Expr, Expr)]) -> Result<Expr, SymError> {
    subs_map_ctx(e, pairs, &mut Context::default())
}

/// Simultaneous substitution under `ctx` (limits, cancel flag, assumptions).
pub fn subs_map_ctx(e: &Expr, pairs: &[(Expr, Expr)], ctx: &mut Context) -> Result<Expr, SymError> {
    rebuild(e, pairs, ctx, 0)
}

fn rebuild(
    e: &Expr,
    pairs: &[(Expr, Expr)],
    ctx: &mut Context,
    depth: usize,
) -> Result<Expr, SymError> {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    ctx.check_cancel()?;
    if let Some((_, new)) = pairs.iter().find(|(o, _)| o == e) {
        return Ok(new.clone());
    }
    let lim = ctx.limits.clone();
    // A sub-sum (x + z in x + y + z) or sub-product (x*z in x*y*z) is replaced, the rest kept; the
    // rest is still matched against the other pairs (x + y + z + w with [x + y, z + w] -> new1 + new2).
    if let Some(ops) = match e.node() {
        Node::Add(v) | Node::Mul(v) => Some(v),
        _ => None,
    } {
        let mut rest = ops.clone();
        let mut v = Vec::new();
        for (old, new) in pairs {
            let w = match (e.node(), old.node()) {
                (Node::Add(_), Node::Add(w)) | (Node::Mul(_), Node::Mul(w)) => w,
                _ => continue,
            };
            if w.len() >= ops.len() || w.len() > rest.len() {
                continue;
            }
            if let Some(r) = remove_operands(&rest, w) {
                rest = r;
                v.push(new.clone());
            }
        }
        if !v.is_empty() {
            for t in &rest {
                v.push(rebuild(t, pairs, ctx, depth + 1)?);
            }
            return if matches!(e.node(), Node::Add(_)) {
                try_add_all(&v, &lim)
            } else {
                try_mul_all(&v, &lim)
            };
        }
    }
    let kids = |ctx: &mut Context, v: &[Expr]| -> Result<Vec<Expr>, SymError> {
        v.iter()
            .map(|x| rebuild(x, pairs, ctx, depth + 1))
            .collect()
    };
    Ok(match e.node() {
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => e.clone(),
        Node::Add(v) => try_add_all(&kids(ctx, v)?, &lim)?,
        Node::Mul(v) => try_mul_all(&kids(ctx, v)?, &lim)?,
        Node::Pow(b, x) => {
            let b = rebuild(b, pairs, ctx, depth + 1)?;
            let x = rebuild(x, pairs, ctx, depth + 1)?;
            if x == Expr::rational(1, 2) {
                call_scalar(&crate::expr::Func::from_name("sqrt"), &[b], ctx)?
            } else {
                try_pow(&b, &x, &lim)?
            }
        }
        Node::Fn(crate::expr::Func::Piecewise, v) => {
            // Evaluate conditions lazily so dead branches are not rebuilt (avoids spurious errors
            // in untaken branches) and simplify via `piecewise::eval_piecewise`.
            let (branches, otherwise) = crate::piecewise::split_piecewise(v);
            let mut out_args: Vec<Expr> = Vec::with_capacity(v.len());
            let mut hit_true = false;
            for (c, val) in branches {
                let cs = rebuild(&c, pairs, ctx, depth + 1)?;
                match crate::logic::decide(&cs, ctx)? {
                    Some(false) => continue,
                    Some(true) => {
                        let vs = rebuild(&val, pairs, ctx, depth + 1)?;
                        if out_args.is_empty() {
                            return Ok(vs);
                        }
                        out_args.push(vs);
                        hit_true = true;
                        break;
                    }
                    None => {
                        let vs = rebuild(&val, pairs, ctx, depth + 1)?;
                        out_args.push(cs);
                        out_args.push(vs);
                    }
                }
            }
            if !hit_true && let Some(ow) = otherwise {
                let ows = rebuild(&ow, pairs, ctx, depth + 1)?;
                if out_args.is_empty() {
                    return Ok(ows);
                }
                out_args.push(ows);
            }
            if out_args.is_empty() {
                Expr::nan()
            } else if out_args.len() == 1 {
                out_args.pop().unwrap_or_else(Expr::nan)
            } else {
                crate::piecewise::eval_piecewise(&out_args, ctx)?
            }
        }
        Node::Fn(f, v) => {
            let args = kids(ctx, v)?;
            // Every function re-evaluates through the registry (named builtins such as sinc and
            // nthroot too); undefined functions like f(x) fall back to the rebuilt call.
            call_scalar(f, &args, ctx)?
        }
        Node::Rel(op, a, b) => {
            let a = rebuild(a, pairs, ctx, depth + 1)?;
            let b = rebuild(b, pairs, ctx, depth + 1)?;
            Expr::rel(*op, &a, &b)
        }
        Node::Logic(op, v) => Expr::logic(*op, kids(ctx, v)?),
    })
}

fn call_scalar(f: &crate::expr::Func, args: &[Expr], ctx: &mut Context) -> Result<Expr, SymError> {
    let a: Vec<Arg> = args
        .iter()
        .map(|x| Arg::Sym(SymArray::scalar(x.clone())))
        .collect();
    let fallback = || Expr::func(f.clone(), args.to_vec());
    // `in(x, 'integer')` and other condition nodes are not calls to re-run.
    if f.is_named() && matches!(f.name(), "in") {
        return Ok(fallback());
    }
    match funcs::call(f.name(), &a, 1, ctx) {
        Some(r) => match r?.into_iter().next() {
            Some(Arg::Sym(s)) if s.is_scalar() => Ok(s.data[0].clone()),
            _ => Ok(fallback()),
        },
        None => Ok(fallback()),
    }
}

/// `rest` minus the multiset `w`; `None` when `w` is not contained in `rest`.
fn remove_operands(rest: &[Expr], w: &[Expr]) -> Option<Vec<Expr>> {
    let mut rest = rest.to_vec();
    for t in w {
        let k = rest.iter().position(|x| x == t)?;
        rest.remove(k);
    }
    Some(rest)
}

/// Operands of the sum/product `e` left after removing those of `old` (same kind, a proper
/// sub-multiset); `None` when `old` is not a sub-sum/sub-product of `e`.
fn sub_operands(e: &Expr, old: &Expr) -> Option<Vec<Expr>> {
    let (v, w) = match (e.node(), old.node()) {
        (Node::Add(v), Node::Add(w)) | (Node::Mul(v), Node::Mul(w)) => (v, w),
        _ => return None,
    };
    if w.len() >= v.len() {
        return None;
    }
    let mut rest = v.clone();
    for t in w {
        let k = rest.iter().position(|x| x == t)?;
        rest.remove(k);
    }
    Some(rest)
}

/// Flatten an old/new argument into elements: sym arrays elementwise, cells item by item.
fn items(a: &Arg, ctx: &Context) -> Result<Vec<SymArray>, SymError> {
    match a {
        Arg::List(v) => v.iter().map(|x| funcs::to_sym(x, ctx)).collect(),
        _ => {
            let s = funcs::to_sym(a, ctx)?;
            Ok(s.data.iter().map(|e| SymArray::scalar(e.clone())).collect())
        }
    }
}

/// `subs(s, old, new)` / `subs(s, new)`.
pub fn subs(args: &[Arg], ctx: &mut Context) -> Result<SymArray, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let s = funcs::to_sym(&args[0], ctx)?;
    if args.len() == 1 {
        return Err(invalid(
            "subs(s) with workspace values is evaluated by the interpreter.",
        ));
    }
    let (olds, news) = if args.len() == 2 {
        let v = symvar_n(&s, 1);
        let Some(x) = v.first() else {
            return Ok(s);
        };
        (vec![SymArray::scalar(x.clone())], items(&args[1], ctx)?)
    } else {
        (items(&args[1], ctx)?, items(&args[2], ctx)?)
    };
    let news = if olds.len() == 1 && news.len() > 1 && !matches!(args.last(), Some(Arg::List(_))) {
        // subs(s, x, [1 2 3]): one old, an array of values.
        vec![funcs::to_sym(args.last().unwrap_or(&args[0]), ctx)?]
    } else {
        news
    };
    if olds.len() != news.len() {
        return Err(invalid(
            "Inputs 2 and 3 must have the same number of elements.",
        ));
    }
    let mut old_exprs = Vec::with_capacity(olds.len());
    for o in &olds {
        if !o.is_scalar() {
            return Err(invalid(
                "Each old value must be a scalar symbolic expression.",
            ));
        }
        old_exprs.push(o.data[0].clone());
    }
    // Shape of array-valued news (all must agree).
    let mut shape: Option<Vec<usize>> = None;
    for n in &news {
        if !n.is_scalar() {
            match &shape {
                None => shape = Some(n.dims.clone()),
                Some(d) if *d != n.dims => {
                    return Err(invalid(
                        "Array substitution values must have the same size.",
                    ));
                }
                _ => {}
            }
        }
    }
    match shape {
        None => {
            let pairs: Vec<(Expr, Expr)> = old_exprs
                .iter()
                .cloned()
                .zip(news.iter().map(|n| n.data[0].clone()))
                .collect();
            s.map(|e| subs_map_ctx(e, &pairs, &mut ctx.clone()))
        }
        Some(dims) => {
            if !s.is_scalar() {
                return Err(invalid(
                    "Array substitution values need a scalar expression to substitute into.",
                ));
            }
            let n: usize = dims.iter().product();
            let mut out = Vec::with_capacity(n);
            for k in 0..n {
                ctx.check_cancel()?;
                let pairs: Vec<(Expr, Expr)> = old_exprs
                    .iter()
                    .cloned()
                    .zip(
                        news.iter()
                            .map(|v| v.data[if v.is_scalar() { 0 } else { k }].clone()),
                    )
                    .collect();
                out.push(subs_map_ctx(&s.data[0], &pairs, ctx)?);
            }
            SymArray::from_vec(out, &dims)
        }
    }
}

/// `compose(f, g)`, `compose(f, g, x)`, `compose(f, g, x, y)`, `compose(f, g, x, y, z)`.
pub fn compose(args: &[Arg], ctx: &mut Context) -> Result<SymArray, SymError> {
    if args.len() < 2 {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 5 {
        return Err(invalid("Too many input arguments."));
    }
    let f = funcs::to_sym(&args[0], ctx)?;
    let g = funcs::to_sym(&args[1], ctx)?;
    let scalar = |a: &Arg, ctx: &Context| -> Result<Expr, SymError> {
        let s = funcs::to_sym(a, ctx)?;
        if !s.is_scalar() {
            return Err(invalid("Variables must be scalar symbolic variables."));
        }
        Ok(s.data[0].clone())
    };
    // Doc: compose(f, g, z) = f(g(z)) with x = symvar(f, 1), y = symvar(g, 1);
    // compose(f, g, x, z) names x; compose(f, g, x, y, z) names x and y.
    let first_var = |a: &SymArray| {
        a.data
            .first()
            .and_then(|e| symvar_n(&SymArray::scalar(e.clone()), 1).into_iter().next())
    };
    let (x, y, z) = match args.len() {
        2 => (first_var(&f), None, None),
        3 => (first_var(&f), first_var(&g), Some(scalar(&args[2], ctx)?)),
        4 => (
            Some(scalar(&args[2], ctx)?),
            first_var(&g),
            Some(scalar(&args[3], ctx)?),
        ),
        _ => (
            Some(scalar(&args[2], ctx)?),
            Some(scalar(&args[3], ctx)?),
            Some(scalar(&args[4], ctx)?),
        ),
    };
    let Some(x) = x else {
        return Ok(f);
    };
    let g = match (y, z) {
        (Some(y), Some(z)) => {
            g.map(|e| subs_map_ctx(e, &[(y.clone(), z.clone())], &mut ctx.clone()))?
        }
        _ => g,
    };
    if g.is_scalar() {
        let ge = g.data[0].clone();
        return f.map(|e| subs_map_ctx(e, &[(x.clone(), ge.clone())], &mut ctx.clone()));
    }
    if f.is_scalar() {
        let fe = f.data[0].clone();
        return g.map(|ge| subs_map_ctx(&fe, &[(x.clone(), ge.clone())], &mut ctx.clone()));
    }
    crate::array::zip_with(&f, &g, Some(&ctx.cancel), |fe, ge| {
        subs_map_ctx(fe, &[(x.clone(), ge.clone())], &mut ctx.clone())
    })
}

fn contains(e: &Expr, sub: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        if &x == sub || sub_operands(&x, sub).is_some() {
            return true;
        }
        stack.extend(x.node().children().cloned());
    }
    false
}

/// `has(s, sub)`: elementwise over `s`; an array or cell of `sub` means any of them.
pub fn has(args: &[Arg], ctx: &Context) -> Result<Arg, SymError> {
    if args.len() != 2 {
        return Err(invalid(if args.len() < 2 {
            "Not enough input arguments."
        } else {
            "Too many input arguments."
        }));
    }
    let s = funcs::to_sym(&args[0], ctx)?;
    let subs: Vec<Expr> = items(&args[1], ctx)?
        .into_iter()
        .flat_map(|a| a.data.iter().cloned().collect::<Vec<_>>())
        .collect();
    let data: Vec<bool> = s
        .data
        .iter()
        .map(|e| subs.iter().any(|t| contains(e, t)))
        .collect();
    Ok(Arg::Logical {
        dims: s.dims.clone(),
        data,
    })
}

fn negative_term(e: &Expr) -> bool {
    let c = match e.node() {
        Node::Num(n) => n.clone(),
        _ => split_coeff(e).0,
    };
    c.is_negative() || (c.re == dashu_ratio::RBig::ZERO && c.im < dashu_ratio::RBig::ZERO)
}

fn unsigned(e: &Expr) -> Expr {
    if negative_term(e) {
        crate::expr::neg(e)
    } else {
        e.clone()
    }
}

/// Sum terms in printed order (the printer is the reference: pairwise two-term prints).
fn printed_terms(v: &[Expr]) -> Vec<Expr> {
    let mut out = v.to_vec();
    out.sort_by(|a, b| {
        let (ua, ub) = (unsigned(a), unsigned(b));
        if ua == ub {
            return a.cmp(b);
        }
        let s = to_matlab(&crate::expr::add(&ua, &ub));
        let pa = to_matlab(&ua);
        if s.starts_with(&format!("{pa} ")) {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    });
    if out.first().is_some_and(negative_term)
        && let Some(k) = out.iter().position(|x| !negative_term(x))
    {
        let first = out.remove(k);
        out.insert(0, first);
    }
    out
}

/// Product factors in printed order: `a` goes before `b` when the two-factor print of the
/// product starts with `a` (x^2*y, x/y, 2*x). Insertion sort: no total order is assumed.
fn printed_factors(v: &[Expr]) -> Vec<Expr> {
    let before = |a: &Expr, b: &Expr| -> bool {
        let s = to_matlab(&crate::expr::mul(a, b));
        let pa = to_matlab(a);
        s.starts_with(&format!("{pa}*")) || s.starts_with(&format!("{pa}/"))
    };
    let mut out: Vec<Expr> = Vec::with_capacity(v.len());
    for t in v {
        let k = out
            .iter()
            .position(|o| before(t, o) && !before(o, t))
            .unwrap_or(out.len());
        out.insert(k, t.clone());
    }
    out
}

/// Direct operands of one expression in printed order (an atom is its own child).
pub fn children_of(e: &Expr) -> Vec<Expr> {
    match e.node() {
        Node::Add(v) => printed_terms(v),
        Node::Mul(v) => printed_factors(v),
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => vec![e.clone()],
        n => n.children().cloned().collect(),
    }
}

/// `children(s)`: a row for a scalar, a cell of rows (same size as `s`) for arrays.
pub fn children(args: &[Arg], ctx: &Context) -> Result<Arg, SymError> {
    if args.len() != 1 {
        return Err(invalid("children takes exactly one input argument."));
    }
    let s = funcs::to_sym(&args[0], ctx)?;
    if s.is_scalar() {
        return Ok(Arg::Sym(SymArray::row(children_of(&s.data[0]))));
    }
    Ok(Arg::List(
        s.data
            .iter()
            .map(|e| Arg::Sym(SymArray::row(children_of(e))))
            .collect(),
    ))
}

/// `symType` of one element.
pub fn sym_type(e: &Expr) -> &'static str {
    match e.node() {
        Node::Num(n) if !n.is_real() => "complex",
        Node::Num(n) if n.is_integer() => "integer",
        Node::Num(_) => "rational",
        Node::Const(Const::Inf | Const::NaN) => "constant",
        Node::Const(_) => "constant",
        Node::Sym(_) => "variable",
        Node::Bool(_) => "logicalconstant",
        // Doc symType: every relation (==, ~=, <, <=, >, >=) is an "equation".
        Node::Rel(..) => "equation",
        Node::Logic(..) => "logicalexpression",
        _ => "expression",
    }
}

/// `symFunType` of one element: the top-level operator or function name.
pub fn sym_fun_type(e: &Expr) -> String {
    match e.node() {
        Node::Add(_) => "plus".into(),
        Node::Mul(_) => "times".into(),
        Node::Pow(..) => "power".into(),
        Node::Fn(f, _) => f.name().to_string(),
        Node::Logic(op, _) => match op {
            crate::expr::LogicOp::And => "and",
            crate::expr::LogicOp::Or => "or",
            crate::expr::LogicOp::Not => "not",
            crate::expr::LogicOp::Xor => "xor",
        }
        .into(),
        // Doc symFunType: a > b is stored as b < a ("lt"), a >= b as b <= a ("le").
        Node::Rel(op, ..) => match op {
            crate::expr::RelOp::Eq => "eq",
            crate::expr::RelOp::Ne => "ne",
            crate::expr::RelOp::Lt | crate::expr::RelOp::Gt => "lt",
            crate::expr::RelOp::Le | crate::expr::RelOp::Ge => "le",
        }
        .into(),
        _ => sym_type(e).into(),
    }
}

/// Text result for scalars, a cell of texts for arrays.
pub fn type_query(args: &[Arg], ctx: &Context, f: fn(&Expr) -> String) -> Result<Arg, SymError> {
    if args.len() != 1 {
        return Err(invalid("Expected one input argument."));
    }
    let s = funcs::to_sym(&args[0], ctx)?;
    if s.is_scalar() {
        return Ok(Arg::Text(f(&s.data[0])));
    }
    Ok(Arg::List(s.data.iter().map(|e| Arg::Text(f(e))).collect()))
}

/// Doc ordering for `symvar(s, n)`: distance of the first letter from 'x', letters after 'x'
/// first on ties (y before w), lowercase before uppercase, then the full name.
fn closeness(name: &str) -> (u32, bool, bool, String) {
    let c = name.chars().next().unwrap_or('x');
    let lower = c.to_ascii_lowercase();
    let d = (lower as i64 - 'x' as i64).unsigned_abs() as u32;
    (d, lower < 'x', c.is_ascii_uppercase(), name.to_string())
}

/// The first `n` variables of `s` closest to x.
pub fn symvar_n(s: &SymArray, n: usize) -> Vec<Expr> {
    let mut names: Vec<Arc<str>> = s.data.iter().flat_map(assume::symbols).collect();
    names.sort();
    names.dedup();
    names.sort_by_key(|n| closeness(n));
    names.into_iter().take(n).map(|n| Expr::sym(&n)).collect()
}

/// `symvar(s, n)` as a row, like the one-argument form.
pub fn symvar_fn(args: &[Arg], ctx: &Context) -> Result<SymArray, SymError> {
    let s = funcs::to_sym(&args[0], ctx)?;
    let n = match &args[1] {
        Arg::Double { re, .. } if re.len() == 1 && re[0] >= 0.0 && re[0].fract() == 0.0 => {
            re[0] as usize
        }
        Arg::Sym(v) if v.is_scalar() => v.data[0]
            .as_number()
            .and_then(|n| n.to_ibig())
            .and_then(|i| usize::try_from(&i).ok())
            .ok_or_else(|| invalid("Second argument must be a nonnegative integer."))?,
        _ => return Err(invalid("Second argument must be a nonnegative integer.")),
    };
    let v = symvar_n(&s, n);
    if v.is_empty() {
        return Ok(SymArray::empty(1, 0));
    }
    Ok(SymArray::row(v))
}

/// `lhs`/`rhs` of relations, elementwise.
pub fn side(right: bool, args: &[Arg], ctx: &Context) -> Result<SymArray, SymError> {
    if args.len() != 1 {
        return Err(invalid("Expected one input argument."));
    }
    let s = funcs::to_sym(&args[0], ctx)?;
    s.map(|e| match e.node() {
        Node::Rel(_, a, b) => Ok(if right { b.clone() } else { a.clone() }),
        _ => Err(invalid("Input must be a symbolic equation or inequality.")),
    })
}
