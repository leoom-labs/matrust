//! Builtin registry: ONE `match` in `call` that later pieces append to (never reorder lines).
//! `call` returns `None` for an unknown name (eval.rs then builds an undefined function `f(x)`).

use std::sync::Arc;

use crate::array::{self, BinOp, SymArray};
use crate::convert::{self, Flag};
use crate::eval::{Context, eval_str, logic2};
use crate::expr::{Expr, LogicOp, Node, RelOp};
use crate::{Limits, SymError};

use crate::elem::{self, Rounding};
use crate::expr::Func;
use crate::{assume, logic as logic_mod, subs};

/// One argument of a symbolic builtin, in MATLAB classes.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Sym(SymArray),
    Double {
        dims: Vec<usize>,
        re: Vec<f64>,
        im: Option<Vec<f64>>,
    },
    Text(String),
    Logical {
        dims: Vec<usize>,
        data: Vec<bool>,
    },
    /// Cell array (row): `{x, y}` arguments and cell outputs (c8).
    List(Vec<Arg>),
    /// s1: scalar struct output (`S = solve(eqn, [x y])`), fields in order.
    Struct(Vec<(String, Arg)>),
}

/// Outputs use the same classes as inputs.
pub type Out = Arg;

impl Arg {
    pub fn scalar_f64(v: f64) -> Arg {
        Arg::Double {
            dims: vec![1, 1],
            re: vec![v],
            im: None,
        }
    }
    pub fn logical(b: bool) -> Arg {
        Arg::Logical {
            dims: vec![1, 1],
            data: vec![b],
        }
    }
    pub fn dims(&self) -> Vec<usize> {
        match self {
            Arg::Sym(s) => s.dims.clone(),
            Arg::Double { dims, .. } | Arg::Logical { dims, .. } => dims.clone(),
            Arg::Text(t) => vec![1, t.chars().count()],
            Arg::List(v) => vec![1, v.len()],
            Arg::Struct(_) => vec![1, 1],
        }
    }
}

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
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

/// Any argument as sym: doubles through flag 'r', logicals as 0/1.
pub fn to_sym(a: &Arg, ctx: &Context) -> Result<SymArray, SymError> {
    match a {
        Arg::Sym(s) => Ok(s.clone()),
        Arg::Double { dims, re, im } => {
            double_to_sym(dims, re, im.as_deref(), Flag::R, &ctx.limits)
        }
        Arg::Logical { dims, data } => {
            SymArray::from_vec(data.iter().map(|&b| Expr::int(b as i64)).collect(), dims)
        }
        Arg::Text(_) => Err(invalid(
            "Text arguments are not valid here. Use sym('text') to create a symbolic expression.",
        )),
        Arg::List(_) => Err(invalid("Cell array arguments are not valid here.")),
        Arg::Struct(_) => Err(invalid("Unable to convert a struct value to sym")),
    }
}

fn double_to_sym(
    dims: &[usize],
    re: &[f64],
    im: Option<&[f64]>,
    flag: Flag,
    lim: &Limits,
) -> Result<SymArray, SymError> {
    let mut out = Vec::with_capacity(re.len());
    for (k, &r) in re.iter().enumerate() {
        let mut e = convert::from_f64(r, flag, lim)?;
        if let Some(iv) = im.and_then(|v| v.get(k))
            && *iv != 0.0
        {
            let ie = convert::from_f64(*iv, flag, lim)?;
            e = crate::expr::try_add(&e, &crate::expr::try_mul(&ie, &Expr::i(), lim)?, lim)?;
        }
        out.push(e);
    }
    SymArray::from_vec(out, dims)
}

/// Real integer values of a size argument.
fn size_values(a: &Arg) -> Result<Vec<Option<usize>>, SymError> {
    let bad = || invalid("Size arguments must be nonnegative integers.");
    let vals: Vec<Option<f64>> = match a {
        Arg::Double { re, .. } => re.iter().map(|&v| Some(v)).collect(),
        Arg::Sym(s) => s
            .data
            .iter()
            .map(|e| {
                e.as_number()
                    .and_then(|n| n.to_ibig())
                    .and_then(|i| i64::try_from(&i).ok())
                    .map(|v| v as f64)
            })
            .collect(),
        _ => return Err(bad()),
    };
    if vals.is_empty() {
        return Ok(vec![None]);
    }
    vals.into_iter()
        .map(|v| match v {
            Some(v) if v >= 0.0 && v.fract() == 0.0 && v < 1e15 => Ok(Some(v as usize)),
            _ => Err(bad()),
        })
        .collect()
}

fn binary(
    args: &[Arg],
    ctx: &Context,
    f: impl FnOnce(&SymArray, &SymArray, &Context) -> Result<SymArray, SymError>,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    Ok(vec![Arg::Sym(f(&a, &b, ctx)?)])
}

fn ew(op: BinOp, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary(args, ctx, |a, b, c| {
        array::elementwise(op, a, b, &c.limits, Some(&c.cancel))
    })
}

fn rel(op: RelOp, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary(args, ctx, |a, b, c| {
        array::zip_with(a, b, Some(&c.cancel), |x, y| Ok(Expr::rel(op, x, y)))
    })
}

fn logic(op: LogicOp, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary(args, ctx, |a, b, c| {
        array::zip_with(a, b, Some(&c.cancel), |x, y| Ok(logic2(op, x, y)))
    })
}

fn unary(
    args: &[Arg],
    ctx: &Context,
    f: impl FnOnce(&SymArray, &Context) -> Result<SymArray, SymError>,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(f(&a, ctx)?)])
}

fn cat_args(dim: usize, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    let parts: Vec<SymArray> = args
        .iter()
        .map(|a| to_sym(a, ctx))
        .collect::<Result<_, _>>()?;
    Ok(vec![Arg::Sym(array::cat(dim, &parts)?)])
}

fn text_arg(a: &Arg) -> Option<&str> {
    match a {
        Arg::Text(t) => Some(t),
        _ => None,
    }
}

fn sym_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let flag = match args.get(1) {
        None => Flag::R,
        Some(a) => {
            let t = text_arg(a).ok_or_else(|| invalid("Second argument must be a flag text."))?;
            match Flag::from_text(t) {
                Some(f) => f,
                None => {
                    return Err(invalid(
                        "Assumptions and symbolic matrix sizes in sym are not supported yet.",
                    ));
                }
            }
        }
    };
    let out = match &args[0] {
        Arg::Sym(s) => s.clone(),
        Arg::Double { dims, re, im } => double_to_sym(dims, re, im.as_deref(), flag, &ctx.limits)?,
        Arg::Logical { dims, data } => {
            SymArray::from_vec(data.iter().map(|&b| Expr::boolean(b)).collect(), dims)?
        }
        Arg::Text(t) => eval_str(t, ctx)?,
        Arg::List(_) => return Err(invalid("Cell array arguments are not valid here.")),
        Arg::Struct(_) => return Err(invalid("Unable to convert a struct value to sym")),
    };
    Ok(vec![Arg::Sym(out)])
}

fn double_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    if let Arg::Double { .. } = &args[0] {
        return Ok(vec![args[0].clone()]);
    }
    let s = to_sym(&args[0], ctx)?;
    let mut re = Vec::with_capacity(s.numel());
    let mut im = Vec::with_capacity(s.numel());
    for e in s.data.iter() {
        ctx.check_cancel()?;
        let (r, i) = convert::to_complex(e, &ctx.limits)?;
        re.push(r);
        im.push(i);
    }
    let im = if im.iter().any(|&v| v != 0.0) {
        Some(im)
    } else {
        None
    };
    Ok(vec![Arg::Double {
        dims: s.dims.clone(),
        re,
        im,
    }])
}

fn symvar_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let s = to_sym(&args[0], ctx)?;
    let mut names: Vec<Arc<str>> = Vec::new();
    let mut stack: Vec<Expr> = s.data.iter().cloned().collect();
    while let Some(e) = stack.pop() {
        match e.node() {
            // Quoted names are in() type tags ('integer'), not variables.
            Node::Sym(n) if n.starts_with('\'') => {}
            Node::Sym(n) => names.push(n.clone()),
            n => stack.extend(n.children().cloned()),
        }
    }
    names.sort();
    names.dedup();
    let out: Vec<Expr> = names.iter().map(|n| Expr::sym(n)).collect();
    if out.is_empty() {
        return Ok(vec![Arg::Sym(SymArray::empty(1, 0))]);
    }
    Ok(vec![Arg::Sym(SymArray::row(out))])
}

fn isequal_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, usize::MAX)?;
    let first = to_sym(&args[0], ctx)?;
    for a in &args[1..] {
        let s = to_sym(a, ctx)?;
        if s.dims != first.dims || s.data != first.data {
            return Ok(vec![Arg::logical(false)]);
        }
    }
    Ok(vec![Arg::logical(true)])
}

fn size_fn(args: &[Arg], nargout: usize) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let dims = args[0].dims();
    if let Some(d) = args.get(1) {
        let k = size_values(d)?;
        let vals: Vec<f64> = k
            .iter()
            .map(|v| match v {
                Some(k) if *k >= 1 => Ok(dims.get(k - 1).copied().unwrap_or(1) as f64),
                _ => Err(invalid(
                    "Dimension argument must be a positive integer scalar or a vector of unique positive integers.",
                )),
            })
            .collect::<Result<_, _>>()?;
        return Ok(vec![Arg::Double {
            dims: vec![1, vals.len()],
            re: vals,
            im: None,
        }]);
    }
    if nargout <= 1 {
        let re: Vec<f64> = dims.iter().map(|&d| d as f64).collect();
        return Ok(vec![Arg::Double {
            dims: vec![1, re.len()],
            re,
            im: None,
        }]);
    }
    let mut out = Vec::with_capacity(nargout);
    for k in 0..nargout {
        let v = if k + 1 == nargout {
            dims.iter().skip(k).product::<usize>()
        } else {
            dims.get(k).copied().unwrap_or(1)
        };
        out.push(Arg::scalar_f64(v as f64));
    }
    Ok(out)
}

fn reshape_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, usize::MAX)?;
    let a = to_sym(&args[0], ctx)?;
    let mut dims: Vec<Option<usize>> = Vec::new();
    if args.len() == 2 {
        dims = size_values(&args[1])?;
        if dims.len() < 2 {
            return Err(invalid("Size vector must have at least two elements."));
        }
    } else {
        for d in &args[1..] {
            let v = size_values(d)?;
            if v.len() != 1 {
                return Err(invalid("Size arguments must be integer scalars."));
            }
            dims.push(v[0]);
        }
    }
    let unknown = dims.iter().filter(|d| d.is_none()).count();
    if unknown > 1 {
        return Err(invalid("Size can only have one unknown dimension."));
    }
    let known = dims
        .iter()
        .flatten()
        .try_fold(1usize, |x, &y| x.checked_mul(y))
        .ok_or_else(|| {
            invalid("Number of elements must not change. Use [] as one of the size inputs to automatically calculate the appropriate size for that dimension.")
        })?;
    let filled: Vec<usize> = dims
        .iter()
        .map(|d| match d {
            Some(v) => Ok(*v),
            None if known > 0 && a.numel() % known == 0 => Ok(a.numel() / known),
            None => Err(invalid(&format!(
                "Product of known dimensions, {known}, not divisible into total number of elements, {}.",
                a.numel()
            ))),
        })
        .collect::<Result<_, _>>()?;
    Ok(vec![Arg::Sym(array::reshape(&a, &filled)?)])
}

fn mrdivide_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    Ok(vec![Arg::Sym(crate::linsolve::mrdivide(&a, &b, ctx)?)])
}

fn mldivide_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    Ok(vec![Arg::Sym(crate::linsolve::mldivide(&a, &b, ctx)?)])
}

/// Call a symbolic builtin. `None` = unknown name.
pub fn call(
    name: &str,
    args: &[Arg],
    nargout: usize,
    ctx: &mut Context,
) -> Option<Result<Vec<Out>, SymError>> {
    // r1: root objects become numbers (vpa, double) or exact values (simplify, expand) first
    if matches!(name, "vpa" | "double" | "simplify" | "expand") {
        match crate::rootof::prepare_args(name, args, ctx) {
            Ok(Some(v)) => return call(name, &v, nargout, ctx),
            Ok(None) => {}
            Err(e) => return Some(Err(e)),
        }
    }
    let r = match name {
        "sym" => sym_fn(args, ctx),
        "double" => double_fn(args, ctx),
        "symvar" if args.len() == 2 => subs::symvar_fn(args, ctx).map(|s| vec![Arg::Sym(s)]),
        "symvar" => symvar_fn(args, ctx),
        "isequal" => isequal_fn(args, ctx),
        "size" => size_fn(args, nargout),
        "numel" => nargs(args, 1, 1).map(|_| {
            vec![Arg::scalar_f64(
                args[0].dims().iter().product::<usize>() as f64
            )]
        }),
        "transpose" => unary(args, ctx, |a, _| array::transpose(a)),
        "ctranspose" => unary(args, ctx, |a, c| {
            array::transpose(a)?.map(|x| elem::conj_ctx(x, c))
        }),
        "reshape" => reshape_fn(args, ctx),
        "horzcat" => cat_args(1, args, ctx),
        "vertcat" => cat_args(0, args, ctx),
        "plus" => ew(BinOp::Plus, args, ctx),
        "minus" => ew(BinOp::Minus, args, ctx),
        "times" => ew(BinOp::Times, args, ctx),
        "mtimes" => binary(args, ctx, |a, b, c| {
            array::mtimes(a, b, &c.limits, Some(&c.cancel))
        }),
        "rdivide" => ew(BinOp::RDivide, args, ctx),
        "ldivide" => ew(BinOp::LDivide, args, ctx),
        "mrdivide" => mrdivide_fn(args, ctx),
        "mldivide" => mldivide_fn(args, ctx),
        "power" => ew(BinOp::Power, args, ctx),
        "mpower" => binary(args, ctx, |a, b, c| {
            array::mpower(a, b, &c.limits, Some(&c.cancel))
        }),
        "uminus" => unary(args, ctx, |a, c| array::uminus(a, &c.limits)),
        "uplus" => unary(args, ctx, |a, _| Ok(a.clone())),
        "eq" => rel(RelOp::Eq, args, ctx),
        "ne" => rel(RelOp::Ne, args, ctx),
        "lt" => rel(RelOp::Lt, args, ctx),
        "le" => rel(RelOp::Le, args, ctx),
        "gt" => rel(RelOp::Gt, args, ctx),
        "ge" => rel(RelOp::Ge, args, ctx),
        "and" => logic(LogicOp::And, args, ctx),
        "or" => logic(LogicOp::Or, args, ctx),
        "not" => unary(args, ctx, |a, _| {
            a.map(|e| Ok(Expr::logic(LogicOp::Not, vec![e.clone()])))
        }),
        "sin" | "cos" | "tan" | "cot" | "sec" | "csc" => {
            let f = Func::from_name(name);
            map1(args, ctx, |x, l| elem::trig(f.clone(), x, l))
        }
        "asin" | "acos" | "atan" | "acot" | "asec" | "acsc" => {
            let f = Func::from_name(name);
            map1(args, ctx, |x, l| elem::inv_trig(f.clone(), x, l))
        }
        "sinh" | "cosh" | "tanh" | "coth" | "sech" | "csch" | "asinh" | "acosh" | "atanh"
        | "acoth" | "asech" | "acsch" => {
            let f = Func::from_name(name);
            map1(args, ctx, |x, l| elem::hyp(f.clone(), x, l))
        }
        "exp" => map1(args, ctx, elem::exp),
        "log" => map1c(args, ctx, elem::log_ctx),
        "log2" => map1(args, ctx, |x, l| elem::log_base(x, 2, l)),
        "log10" => map1(args, ctx, |x, l| elem::log_base(x, 10, l)),
        "sqrt" => map1c(args, ctx, elem::sqrt_ctx),
        "nthroot" => map2(args, ctx, elem::nthroot),
        "abs" => map1c(args, ctx, elem::abs_ctx),
        "sign" => map1c(args, ctx, elem::sign_ctx),
        "real" => map1c(args, ctx, |x, c| elem::re_im_ctx(false, x, c)),
        "imag" => map1c(args, ctx, |x, c| elem::re_im_ctx(true, x, c)),
        "conj" => map1c(args, ctx, elem::conj_ctx),
        "angle" => map1(args, ctx, elem::angle),
        "floor" => map1c(args, ctx, |x, c| elem::rounding_ctx(Rounding::Floor, x, c)),
        "ceil" => map1c(args, ctx, |x, c| elem::rounding_ctx(Rounding::Ceil, x, c)),
        "round" => map1c(args, ctx, |x, c| elem::rounding_ctx(Rounding::Round, x, c)),
        "fix" => map1c(args, ctx, |x, c| elem::rounding_ctx(Rounding::Fix, x, c)),
        "mod" => map2(args, ctx, |a, b, l| elem::mod_rem(false, a, b, l)),
        "rem" => map2(args, ctx, |a, b, l| elem::mod_rem(true, a, b, l)),
        "atan2" => map2(args, ctx, elem::atan2),
        "sinc" => map1(args, ctx, |x, _| elem::sinc(x)),
        "factorial" => map1c(args, ctx, elem::factorial),
        "gamma" => map1c(args, ctx, elem::gamma),
        "nchoosek" => nchoosek_fn(args, ctx),
        "max" => max_min_fn(true, args, ctx),
        "min" => max_min_fn(false, args, ctx),
        "sort" => sort_fn(args, ctx),
        "all" => all_any_fn(true, args, ctx),
        "any" => all_any_fn(false, args, ctx),
        "isnan" => class_fn(0, args, ctx),
        "isinf" => class_fn(1, args, ctx),
        "isfinite" => class_fn(2, args, ctx),
        "expand" => crate::poly::expand_fn(args, ctx),
        "collect" => crate::poly::collect_fn(args, ctx),
        "coeffs" => crate::poly::coeffs_fn(args, nargout, ctx),
        "numden" => crate::poly::numden_fn(args, nargout, ctx),
        "horner" => crate::poly::horner_fn(args, ctx),
        "sym2poly" => crate::poly::sym2poly_fn(args, ctx),
        "poly2sym" => crate::poly::poly2sym_fn(args, ctx),
        "polynomialDegree" => crate::poly::polynomial_degree_fn(args, ctx),
        "gcd" => crate::poly::gcd_lcm_fn(true, args, nargout, ctx),
        "lcm" => crate::poly::gcd_lcm_fn(false, args, nargout, ctx),
        "simplifyFraction" => crate::poly::simplify_fraction_fn(args, ctx),
        "factor" => crate::factor::factor_fn(args, nargout, ctx),
        // ---- c8 substitution, structure queries, logic, assumptions
        "subs" => subs::subs(args, ctx).map(|s| vec![Arg::Sym(s)]),
        "compose" => subs::compose(args, ctx).map(|s| vec![Arg::Sym(s)]),
        "has" => subs::has(args, ctx).map(|a| vec![a]),
        "children" => subs::children(args, ctx).map(|a| vec![a]),
        "symType" => {
            subs::type_query(args, ctx, |e| subs::sym_type(e).to_string()).map(|a| vec![a])
        }
        "symFunType" => subs::type_query(args, ctx, subs::sym_fun_type).map(|a| vec![a]),
        "lhs" => subs::side(false, args, ctx).map(|s| vec![Arg::Sym(s)]),
        "rhs" => subs::side(true, args, ctx).map(|s| vec![Arg::Sym(s)]),
        "xor" => logic(LogicOp::Xor, args, ctx),
        "symtrue" | "symfalse" => nargs(args, 0, 0)
            .map(|_| vec![Arg::Sym(SymArray::scalar(Expr::boolean(name == "symtrue")))]),
        "isAlways" => is_always_fn(args, ctx),
        "logical" => logical_fn(args, ctx),
        "in" => in_fn(args, ctx),
        "assume" => assume_fn(false, args, ctx),
        "assumeAlso" => assume_fn(true, args, ctx),
        "assumptions" => assumptions_fn(args, ctx),
        "simplify" => crate::simplify::simplify_fn(args, ctx),
        "combine" => crate::simplify::combine_fn(args, ctx),
        "rewrite" => crate::simplify::rewrite_fn(args, ctx),
        "vpa" => crate::float::vpa_fn(args, ctx),
        "digits" => crate::float::digits_fn(args, nargout, ctx),
        // ---- g2 array builtins (arrayfns.rs)
        "sum" | "prod" | "cumsum" | "cumprod" | "dot" | "cross" | "kron" | "diag" | "tril"
        | "triu" | "trace" | "repmat" | "flip" | "fliplr" | "flipud" | "circshift" | "permute"
        | "squeeze" | "cat" | "colon" | "isrow" | "iscolumn" | "isvector" | "isscalar"
        | "ismatrix" | "isempty" | "length" | "ndims" => {
            return crate::arrayfns::call(name, args, ctx);
        }
        // ---- g3 symbolic functions, pretty (symfun.rs, pretty.rs)
        "argnames" => crate::symfun::argnames_fn(args),
        "formula" => crate::symfun::formula_fn(args),
        "pretty" => crate::pretty::pretty_fn(args, ctx),
        // ---- d1 diff and vector calculus (diff.rs)
        "diff" => crate::diff::diff_fn(args, ctx),
        "jacobian" => crate::diff::jacobian_fn(args, ctx),
        "hessian" => crate::diff::hessian_fn(args, ctx),
        "gradient" => crate::diff::gradient_fn(args, ctx),
        "curl" => crate::diff::curl_fn(args, ctx),
        "divergence" => crate::diff::divergence_fn(args, ctx),
        "laplacian" => crate::diff::laplacian_fn(args, ctx),
        // ---- g1 stage 2 equationsToMatrix (mcode.rs)
        "equationsToMatrix" => crate::mcode::equations_to_matrix_fn(args, nargout, ctx),
        // ---- i1 int and vpaintegral (integrate.rs)
        "int" => crate::integrate::int_fn(args, ctx),
        "vpaintegral" => crate::integrate::vpaintegral_fn(args, ctx),
        // ---- l1 limit (limit.rs)
        "limit" => crate::limit::limit_fn(args, ctx),
        // ---- t1 taylor, series, symsum, symprod (series.rs, sums.rs)
        "taylor" => crate::series::taylor_fn(args, ctx),
        "series" => crate::series::series_fn(args, ctx),
        "symsum" => crate::sums::symsum_fn(args, ctx),
        "symprod" => crate::sums::symprod_fn(args, ctx),
        // a1 square det / inv (mldivide and mrdivide keep their arms above)
        "det" => nargs(args, 1, 1).and_then(|_| {
            let a = to_sym(&args[0], ctx)?;
            Ok(vec![Arg::Sym(crate::linsolve::det(&a, ctx)?)])
        }),
        "inv" => nargs(args, 1, 1).and_then(|_| {
            let a = to_sym(&args[0], ctx)?;
            Ok(vec![Arg::Sym(crate::linsolve::inv(&a, ctx)?)])
        }),
        // r1 stage 3: quorem, partfrac, root, poles (ratfun.rs, rootof.rs)
        "quorem" => crate::ratfun::quorem_fn(args, ctx),
        "partfrac" => crate::ratfun::partfrac_fn(args, ctx),
        "root" => crate::rootof::root_fn(args, ctx),
        // s1 stage 3: solve (one equation), isolate, finverse
        "solve" => crate::solve::solve_fn(args, nargout, ctx),
        "isolate" => crate::solve::isolate_fn(args, ctx),
        "finverse" => crate::solve::finverse_fn(args, ctx),
        "poles" => crate::ratfun::poles_fn(args, nargout, ctx),
        // a1 stage 3: exact linear algebra (linalg.rs)
        "rank" => crate::linalg::rank_fn(args, ctx),
        "rref" => crate::linalg::rref_fn(args, nargout, ctx),
        "null" => crate::linalg::null_fn(args, ctx),
        "colspace" => crate::linalg::colspace_fn(args, ctx),
        "orth" => crate::linalg::orth_fn(args, ctx),
        "adjoint" => crate::linalg::adjoint_fn(args, ctx),
        "charpoly" => crate::linalg::charpoly_fn(args, ctx),
        "pinv" => crate::linalg::pinv_fn(args, ctx),
        "norm" => crate::linalg::norm_fn(args, ctx),
        "cond" => crate::linalg::cond_fn(args, ctx),
        "linsolve" => crate::linalg::linsolve_fn(args, nargout, ctx),
        // s2 stage 3: vpasolve (solve_sys.rs; solve systems route through solve::solve_fn)
        "vpasolve" => crate::solve_sys::vpasolve_fn(args, nargout, ctx),
        // a2 stage 3: eig, lu, qr, chol, expm (eigen.rs)
        "eig" => crate::eigen::eig_fn(args, nargout, ctx),
        "lu" => crate::eigen::lu_fn(args, nargout, ctx),
        "qr" => crate::eigen::qr_fn(args, nargout, ctx),
        "chol" => crate::eigen::chol_fn(args, nargout, ctx),
        "expm" => crate::eigen::expm_fn(args, ctx),
        // o1 stage 3: dsolve, odeToVectorField (dsolve.rs)
        "dsolve" => crate::dsolve::dsolve_fn(args, nargout, ctx),
        "odeToVectorField" => crate::dsolve::ode_to_vector_field_fn(args, nargout, ctx),
        // t1 stage 4: heaviside, dirac, kroneckerDelta, rectangularPulse, triangularPulse, piecewise
        "heaviside" => crate::piecewise::heaviside_fn(args, ctx),
        "dirac" => crate::piecewise::dirac_fn(args, ctx),
        "kroneckerDelta" => crate::piecewise::kronecker_delta_fn(args, ctx),
        "rectangularPulse" => crate::piecewise::rectangular_pulse_fn(args, ctx),
        "triangularPulse" => crate::piecewise::triangular_pulse_fn(args, ctx),
        "piecewise" => crate::piecewise::piecewise_fn(args, ctx),
        // t2 stage 4: gamma family + erf family + psi
        "gammaln" => crate::specfn::gammaln_fn(args, ctx),
        "igamma" => crate::specfn::igamma_fn(args, ctx),
        "pochhammer" => crate::specfn::pochhammer_fn(args, ctx),
        "beta" => crate::specfn::beta_fn(args, ctx),
        "erf" => crate::specfn::erf_fn(args, ctx),
        "erfc" => crate::specfn::erfc_fn(args, ctx),
        "erfi" => crate::specfn::erfi_fn(args, ctx),
        "erfinv" => crate::specfn::erfinv_fn(args, ctx),
        "erfcinv" => crate::specfn::erfcinv_fn(args, ctx),
        "dawson" => crate::specfn::dawson_fn(args, ctx),
        "psi" => crate::specfn::psi_fn(args, ctx),
        // t3 stage 4: laplace and ilaplace
        "laplace" => crate::laplace::laplace_fn(args, ctx),
        "ilaplace" => crate::laplace::ilaplace_fn(args, ctx),
        // t5 stage 4: ztrans, iztrans
        "ztrans" => crate::ztrans::ztrans_fn(args, ctx),
        "iztrans" => crate::ztrans::iztrans_fn(args, ctx),
        // t4 stage 4: fourier, ifourier
        "fourier" => crate::fourier::fourier_fn(args, ctx),
        "ifourier" => crate::fourier::ifourier_fn(args, ctx),
        // p1 stage 5: latex, mathml, texlabel
        "latex" => crate::markup::latex_fn(args, ctx),
        "mathml" => crate::markup::mathml_fn(args, ctx),
        "texlabel" => crate::markup::texlabel_fn(args, ctx),
        _ => return None,
    };
    Some(r)
}

// ---- c3 elementary functions: elementwise helpers

fn map1(
    args: &[Arg],
    ctx: &Context,
    f: impl Fn(&Expr, &Limits) -> Result<Expr, SymError>,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let out = a.map(|x| {
        ctx.check_cancel()?;
        f(x, &ctx.limits)
    })?;
    Ok(vec![Arg::Sym(out)])
}

fn map1c(
    args: &[Arg],
    ctx: &Context,
    f: impl Fn(&Expr, &Context) -> Result<Expr, SymError>,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let out = a.map(|x| {
        ctx.check_cancel()?;
        f(x, ctx)
    })?;
    Ok(vec![Arg::Sym(out)])
}

fn map2(
    args: &[Arg],
    ctx: &Context,
    f: impl Fn(&Expr, &Expr, &Limits) -> Result<Expr, SymError>,
) -> Result<Vec<Out>, SymError> {
    binary(args, ctx, |a, b, c| {
        array::zip_with(a, b, Some(&c.cancel), |x, y| f(x, y, &c.limits))
    })
}

fn nchoosek_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary(args, ctx, |a, b, c| {
        if !b.is_scalar() {
            return Err(invalid("K must be an integer scalar."));
        }
        if !a.is_scalar() {
            return Err(invalid(
                "nchoosek of a vector (combinations) is not supported yet.",
            ));
        }
        array::zip_with(a, b, Some(&c.cancel), |x, y| elem::nchoosek(x, y, c))
    })
}

fn max_min_fn(is_max: bool, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    if args.len() >= 3 {
        // `max(a, b, c, ...)` of scalars: the unevaluated form symbolic `norm(v, Inf)` prints
        // (doc `max(|Vx|, |Vy|, |Vz|)`), so `subs` into it evaluates.
        let mut best: Option<Expr> = None;
        for a in args {
            let s = to_sym(a, ctx)?;
            if !s.is_scalar() {
                return Err(invalid(
                    "max and min with more than two arguments need scalar arguments.",
                ));
            }
            let e = s.data[0].clone();
            best = Some(match best {
                None => e,
                Some(b) => elem::max_min2(is_max, &b, &e, &ctx.limits)?,
            });
        }
        return Ok(vec![Arg::Sym(SymArray::scalar(best.expect("n >= 3")))]);
    }
    nargs(args, 1, 2)?;
    if args.len() == 2 {
        return map2(args, ctx, |a, b, l| elem::max_min2(is_max, a, b, l));
    }
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(elem::max_min1(is_max, &a, ctx)?)])
}

fn sort_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let descend = match args.get(1) {
        None => false,
        Some(a) => match text_arg(a) {
            Some(t) if t.eq_ignore_ascii_case("ascend") => false,
            Some(t) if t.eq_ignore_ascii_case("descend") => true,
            _ => return Err(invalid("Sorting direction must be 'ascend' or 'descend'.")),
        },
    };
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(elem::sort(&a, descend, ctx)?)])
}

fn all_any_fn(is_all: bool, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    if a.dims.len() > 2 {
        return Err(invalid(
            "all and any of N-D symbolic arrays are not supported yet.",
        ));
    }
    let (r, c) = (a.rows(), a.cols());
    let (groups, len) = if r == 1 || a.is_empty() && r == 0 && c == 0 {
        (1, a.numel())
    } else {
        (c, r)
    };
    let mut data = Vec::with_capacity(groups);
    for g in 0..groups {
        let mut acc = is_all;
        for k in 0..len {
            let t = elem::truth(&a.data[g * len + k])?;
            if is_all { acc &= t } else { acc |= t }
        }
        data.push(acc);
    }
    Ok(vec![Arg::Logical {
        dims: vec![1, groups],
        data,
    }])
}

fn class_fn(which: u8, args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Logical {
        dims: a.dims.clone(),
        data: a.data.iter().map(|e| elem::class_test(which, e)).collect(),
    }])
}

// ---- c8 logic and assumption builtins

fn is_always_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut mode = logic_mod::Unknown::Warn;
    let rest = &args[1..];
    if !rest.is_empty() {
        if rest.len() != 2 || !text_arg(&rest[0]).is_some_and(|t| t.eq_ignore_ascii_case("unknown"))
        {
            return Err(invalid("Expected the name-value argument 'Unknown'."));
        }
        mode = text_arg(&rest[1])
            .and_then(logic_mod::Unknown::from_text)
            .ok_or_else(|| invalid("Value of 'Unknown' must be 'false', 'true' or 'error'."))?;
    }
    let a = to_sym(&args[0], ctx)?;
    let mut data = Vec::with_capacity(a.numel());
    for e in a.data.iter() {
        data.push(logic_mod::is_always(e, mode, ctx)?);
    }
    Ok(vec![Arg::Logical {
        dims: a.dims.clone(),
        data,
    }])
}

fn logical_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    if let Arg::Logical { .. } = &args[0] {
        return Ok(vec![args[0].clone()]);
    }
    let a = to_sym(&args[0], ctx)?;
    let data = a
        .data
        .iter()
        .map(|e| logic_mod::logical(e, ctx))
        .collect::<Result<Vec<bool>, _>>()?;
    Ok(vec![Arg::Logical {
        dims: a.dims.clone(),
        data,
    }])
}

fn in_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, 2)?;
    let ty =
        text_arg(&args[1]).ok_or_else(|| invalid("Second argument must be a set name text."))?;
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(a.map(|x| logic_mod::in_type(x, ty))?)])
}

fn assume_fn(also: bool, args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    if let Some(t) = args.get(1) {
        let ty = text_arg(t)
            .ok_or_else(|| invalid("Second argument must be an assumption type text."))?;
        // Atomic: an error on any element leaves the store unchanged.
        let saved = ctx.assumptions.clone();
        for x in a.data.iter() {
            if let Err(e) = assume::assume_type(x, ty, also, ctx) {
                ctx.assumptions = saved;
                return Err(e);
            }
        }
        return Ok(Vec::new());
    }
    // An array of conditions is one conjunction: assume([x > 0, x < 2]) keeps both.
    let cond = if a.is_scalar() {
        a.data[0].clone()
    } else {
        Expr::logic(crate::expr::LogicOp::And, a.data.to_vec())
    };
    assume::assume(&cond, also, ctx)?;
    Ok(Vec::new())
}

fn assumptions_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 0, 1)?;
    let conds: Vec<Expr> = match args.first() {
        None => ctx.assumptions.all().to_vec(),
        Some(a) => {
            let s = to_sym(a, ctx)?;
            let mut out: Vec<Expr> = Vec::new();
            for c in ctx.assumptions.all() {
                let names = assume::symbols(c);
                let hit = s
                    .data
                    .iter()
                    .flat_map(assume::symbols)
                    .any(|n| names.contains(&n));
                if hit && !out.contains(c) {
                    out.push(c.clone());
                }
            }
            out
        }
    };
    if conds.is_empty() {
        return Ok(vec![Arg::Sym(SymArray::empty(1, 0))]);
    }
    Ok(vec![Arg::Sym(SymArray::row(conds))])
}
