//! g2 array builtins on sym values: reductions (sum, prod, cumsum, cumprod), products (dot,
//! cross, kron), shape functions (diag, tril, triu, trace, repmat, flip, circshift, permute,
//! squeeze, cat), `colon` with sym endpoints and the shape predicates (isrow ... ndims).
//! Behaviour follows the MATLAB doc pages of the double functions; values are exact.

use crate::array::{self, SymArray};
use crate::eval::Context;
use crate::expr::{Expr, try_add, try_add_all, try_div, try_mul, try_mul_all, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::{SymError, elem};

type R = Result<Vec<Out>, SymError>;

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

fn sym_out(a: SymArray) -> R {
    Ok(vec![Arg::Sym(a)])
}

/// Integer values of a numeric (double or exact sym) argument.
fn int_values(a: &Arg) -> Option<Vec<i64>> {
    let vals: Vec<Option<i64>> = match a {
        Arg::Double { re, im: None, .. } => re
            .iter()
            .map(|&v| (v.fract() == 0.0 && v.abs() < 1e15).then_some(v as i64))
            .collect(),
        Arg::Sym(s) => s
            .data
            .iter()
            .map(|e| {
                e.as_number()
                    .and_then(|n| n.to_ibig())
                    .and_then(|i| i64::try_from(&i).ok())
            })
            .collect(),
        Arg::Logical { data, .. } => data.iter().map(|&b| Some(b as i64)).collect(),
        _ => return None,
    };
    vals.into_iter().collect()
}

/// A dimension argument (1-based in MATLAB), returned 0-based.
fn dim_arg(a: &Arg) -> Result<usize, SymError> {
    match int_values(a).as_deref() {
        Some([d]) if *d >= 1 && *d <= 1 << 20 => Ok(*d as usize - 1),
        _ => Err(invalid(
            "Dimension argument must be a positive integer scalar within indexing range.",
        )),
    }
}

/// First non-singleton dimension (0-based), MATLAB's default for reductions.
fn first_dim(a: &SymArray) -> usize {
    a.dims.iter().position(|&d| d != 1).unwrap_or(0)
}

/// `(inner, n, outer)`: element `(i, k, o)` of the lines along `d` is `i + k*inner + o*inner*n`.
fn split(dims: &[usize], d: usize) -> (usize, usize, usize) {
    let get = |k: usize| dims.get(k).copied().unwrap_or(1);
    let inner: usize = (0..d).map(get).product();
    let n = get(d);
    let outer: usize = (d + 1..dims.len().max(d + 1)).map(get).product();
    (inner, n, outer)
}

fn padded(dims: &[usize], d: usize) -> Vec<usize> {
    let mut v = dims.to_vec();
    while v.len() <= d {
        v.push(1);
    }
    v
}

/// One value per line along `d` (that dim becomes 1).
fn reduce(
    a: &SymArray,
    d: usize,
    ctx: &Context,
    f: impl Fn(&[Expr]) -> Result<Expr, SymError>,
) -> Result<SymArray, SymError> {
    let (inner, n, outer) = split(&a.dims, d);
    let mut dims = padded(&a.dims, d);
    dims[d] = 1;
    let mut out = Vec::with_capacity(inner * outer);
    let mut line = Vec::with_capacity(n);
    for o in 0..outer {
        for i in 0..inner {
            ctx.check_cancel()?;
            line.clear();
            line.extend((0..n).map(|k| a.data[i + k * inner + o * inner * n].clone()));
            out.push(f(&line)?);
        }
    }
    SymArray::from_vec(out, &dims)
}

/// The reduction dimension of `sum(A)`, `sum(A, dim)` and `sum(A, 'all')` (`None` = all).
fn reduce_dim(args: &[Arg], a: &SymArray, name: &str) -> Result<Option<usize>, SymError> {
    match args.get(1) {
        None => Ok(Some(first_dim(a))),
        Some(Arg::Text(t)) if t.eq_ignore_ascii_case("all") => Ok(None),
        Some(Arg::Text(t)) => Err(invalid(&format!(
            "{name}(A, '{t}') of a sym array is not supported yet."
        ))),
        Some(d) => dim_arg(d).map(Some),
    }
}

fn sum_prod(is_sum: bool, args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let lim = &ctx.limits;
    let f = |line: &[Expr]| {
        if is_sum {
            try_add_all(line, lim)
        } else {
            try_mul_all(line, lim)
        }
    };
    let name = if is_sum { "sum" } else { "prod" };
    match reduce_dim(args, &a, name)? {
        // sum([]) = 0 and prod([]) = 1 (doc pages: a 0-by-0 input gives the identity).
        Some(_) if args.len() == 1 && a.dims == [0, 0] => sym_out(SymArray::scalar(f(&[])?)),
        Some(d) => sym_out(reduce(&a, d, ctx, f)?),
        None => sym_out(SymArray::scalar(f(&a.data)?)),
    }
}

fn cumulative(is_sum: bool, args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let d = match args.get(1) {
        None => first_dim(&a),
        Some(x) => dim_arg(x)?,
    };
    let (inner, n, outer) = split(&a.dims, d);
    let mut out: Vec<Expr> = a.data.to_vec();
    for o in 0..outer {
        for i in 0..inner {
            ctx.check_cancel()?;
            for k in 1..n {
                let at = i + k * inner + o * inner * n;
                let prev = &out[at - inner];
                out[at] = if is_sum {
                    try_add(prev, &a.data[at], &ctx.limits)?
                } else {
                    try_mul(prev, &a.data[at], &ctx.limits)?
                };
            }
        }
    }
    sym_out(SymArray::from_vec(out, &a.dims)?)
}

fn is_vector(a: &SymArray) -> bool {
    a.dims.len() == 2 && (a.dims[0] == 1 || a.dims[1] == 1)
}

/// `dot(A, B)` = `sum(conj(A).*B)` (doc page); vectors of equal length may differ in orientation.
fn dot(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 3)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    let vectors = is_vector(&a) && is_vector(&b) && a.numel() == b.numel();
    if !vectors && a.dims != b.dims {
        return Err(invalid("Sizes of A and B must match."));
    }
    let b = if vectors && a.dims != b.dims {
        array::reshape(&b, &a.dims)?
    } else {
        b
    };
    let prod = array::zip_with(&a, &b, Some(&ctx.cancel), |x, y| {
        try_mul(&elem::conj_ctx(x, ctx)?, y, &ctx.limits)
    })?;
    let d = match args.get(2) {
        None => first_dim(&prod),
        Some(x) => dim_arg(x)?,
    };
    if args.len() == 2 && prod.dims == [0, 0] {
        return sym_out(SymArray::scalar(Expr::int(0)));
    }
    sym_out(reduce(&prod, d, ctx, |l| try_add_all(l, &ctx.limits))?)
}

/// `cross(A, B)`: along the first dimension of length 3 (or `dim`).
fn cross(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 3)?;
    let a = to_sym(&args[0], ctx)?;
    let mut b = to_sym(&args[1], ctx)?;
    if is_vector(&a) && is_vector(&b) && a.numel() == 3 && b.numel() == 3 {
        b = array::reshape(&b, &a.dims)?;
    }
    if a.dims != b.dims {
        return Err(invalid("A and B must be of the same size."));
    }
    let d = match args.get(2) {
        Some(x) => dim_arg(x)?,
        None => a.dims.iter().position(|&n| n == 3).unwrap_or(usize::MAX),
    };
    if a.dims.get(d) != Some(&3) {
        return Err(invalid(
            "A and B must be of length 3 in the dimension in which the cross product is taken.",
        ));
    }
    let (inner, _, outer) = split(&a.dims, d);
    let lim = &ctx.limits;
    let mut out: Vec<Expr> = a.data.to_vec();
    for o in 0..outer {
        for i in 0..inner {
            ctx.check_cancel()?;
            let at = |k: usize| i + k * inner + o * inner * 3;
            let (x, y) = (|k: usize| &a.data[at(k)], |k: usize| &b.data[at(k)]);
            for (k, (p, q)) in [(1, 2), (2, 0), (0, 1)].into_iter().enumerate() {
                out[at(k)] = try_sub(&try_mul(x(p), y(q), lim)?, &try_mul(x(q), y(p), lim)?, lim)?;
            }
        }
    }
    sym_out(SymArray::from_vec(out, &a.dims)?)
}

fn two_d(a: &SymArray, name: &str) -> Result<(usize, usize), SymError> {
    if a.dims.len() > 2 {
        return Err(invalid(&format!(
            "{name} of N-D sym arrays is not supported yet."
        )));
    }
    Ok((a.dims[0], a.dims[1]))
}

fn kron(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    let (ra, ca) = two_d(&a, "kron")?;
    let (rb, cb) = two_d(&b, "kron")?;
    let (r, c) = (ra * rb, ca * cb);
    if r.checked_mul(c).is_none_or(|n| n > 100_000_000) {
        return Err(invalid("Requested array exceeds the maximum size."));
    }
    let mut out = Vec::with_capacity(r * c);
    for j in 0..c {
        for i in 0..r {
            ctx.check_cancel()?;
            let x = &a.data[i / rb + (j / cb) * ra];
            let y = &b.data[i % rb + (j % cb) * rb];
            out.push(try_mul(x, y, &ctx.limits)?);
        }
    }
    sym_out(SymArray::from_vec(out, &[r, c])?)
}

fn offset_arg(args: &[Arg], k: usize) -> Result<i64, SymError> {
    match args.get(k) {
        None => Ok(0),
        Some(a) => match int_values(a).as_deref() {
            Some([v]) if v.unsigned_abs() <= 1 << 20 => Ok(*v),
            _ => Err(invalid("K-th diagonal input must be an integer scalar.")),
        },
    }
}

fn diag(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let k = offset_arg(args, 1)?;
    let (r, c) = two_d(&a, "diag")?;
    if is_vector(&a) && !a.is_empty() {
        let n = a.numel() + k.unsigned_abs() as usize;
        // Size check before allocating (`diag(sym(1), 1e6)` would ask for ~1e12 slots).
        let cells = n.checked_mul(n).filter(|&c| c <= ctx.limits.max_nodes);
        let Some(cells) = cells else {
            return Err(SymError::TooManyNodes {
                limit: ctx.limits.max_nodes,
            });
        };
        let mut out = vec![Expr::int(0); cells];
        for (t, e) in a.data.iter().enumerate() {
            let (i, j) = if k >= 0 {
                (t, t + k as usize)
            } else {
                (t + k.unsigned_abs() as usize, t)
            };
            out[i + j * n] = e.clone();
        }
        return sym_out(SymArray::from_vec(out, &[n, n])?);
    }
    let mut out = Vec::new();
    for i in 0..r {
        let j = i as i64 + k;
        if j >= 0 && (j as usize) < c {
            out.push(a.data[i + j as usize * r].clone());
        }
    }
    let n = out.len();
    if a.dims == [0, 0] {
        return sym_out(SymArray::empty(0, 0));
    }
    sym_out(SymArray::from_vec(out, &[n, 1])?)
}

fn tri(lower: bool, args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let k = offset_arg(args, 1)?;
    let (r, _) = two_d(&a, if lower { "tril" } else { "triu" })?;
    let mut out = a.data.to_vec();
    for (t, e) in out.iter_mut().enumerate() {
        let (i, j) = ((t % r.max(1)) as i64, (t / r.max(1)) as i64);
        let keep = if lower { j - i <= k } else { j - i >= k };
        if !keep {
            *e = Expr::int(0);
        }
    }
    sym_out(SymArray::from_vec(out, &a.dims)?)
}

fn trace(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let (r, c) = two_d(&a, "trace")?;
    if r != c {
        return Err(invalid("Matrix must be square."));
    }
    let d: Vec<Expr> = (0..r).map(|i| a.data[i + i * r].clone()).collect();
    sym_out(SymArray::scalar(try_add_all(&d, &ctx.limits)?))
}

/// Visit every 0-based subscript of `dims` in column-major order.
fn for_each_sub(
    dims: &[usize],
    ctx: &Context,
    mut f: impl FnMut(&[usize]) -> Result<(), SymError>,
) -> Result<(), SymError> {
    let n: usize = dims.iter().product();
    let mut sub = vec![0usize; dims.len()];
    for t in 0..n {
        if t % 1024 == 0 {
            ctx.check_cancel()?;
        }
        f(&sub)?;
        for (i, s) in sub.iter_mut().enumerate() {
            *s += 1;
            if *s < dims[i] {
                break;
            }
            *s = 0;
        }
    }
    Ok(())
}

/// Column-major linear index of `sub` in `dims` (missing dims are 0).
fn lin(dims: &[usize], sub: &[usize]) -> usize {
    let mut k = 0;
    let mut stride = 1;
    for (i, &d) in dims.iter().enumerate() {
        k += sub.get(i).copied().unwrap_or(0) * stride;
        stride *= d;
    }
    k
}

fn bounded(dims: &[usize]) -> Result<(), SymError> {
    match dims.iter().try_fold(1usize, |x, &y| x.checked_mul(y)) {
        Some(n) if n <= 100_000_000 => Ok(()),
        _ => Err(invalid("Requested array exceeds the maximum size.")),
    }
}

fn repmat(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, usize::MAX)?;
    let a = to_sym(&args[0], ctx)?;
    let bad =
        || invalid("Replication factors must be a row vector of integers or integer scalars.");
    let mut reps: Vec<usize> = Vec::new();
    for x in &args[1..] {
        let v = int_values(x).ok_or_else(bad)?;
        if args.len() > 2 && v.len() != 1 {
            return Err(bad());
        }
        reps.extend(v.iter().map(|&n| n.max(0) as usize));
    }
    if reps.len() == 1 {
        reps.push(reps[0]);
    }
    if reps.is_empty() {
        return Err(bad());
    }
    let nd = reps.len().max(a.dims.len());
    let src: Vec<usize> = (0..nd)
        .map(|k| a.dims.get(k).copied().unwrap_or(1))
        .collect();
    let dims: Vec<usize> = (0..nd)
        .map(|k| src[k] * reps.get(k).copied().unwrap_or(1))
        .collect();
    bounded(&dims)?;
    let mut out = Vec::with_capacity(dims.iter().product());
    let mut s = vec![0usize; nd];
    for_each_sub(&dims, ctx, |sub| {
        for (k, v) in s.iter_mut().enumerate() {
            *v = sub[k] % src[k];
        }
        out.push(a.data[lin(&src, &s)].clone());
        Ok(())
    })?;
    sym_out(SymArray::from_vec(out, &dims)?)
}

/// Element `sub` of the result comes from `map(sub)` of `a`.
fn remap(
    a: &SymArray,
    dims: &[usize],
    ctx: &Context,
    mut map: impl FnMut(&[usize], &mut [usize]),
) -> Result<SymArray, SymError> {
    let mut out = Vec::with_capacity(a.numel());
    let mut s = vec![0usize; a.dims.len().max(dims.len())];
    for_each_sub(dims, ctx, |sub| {
        map(sub, &mut s);
        out.push(a.data[lin(&a.dims, &s)].clone());
        Ok(())
    })?;
    SymArray::from_vec(out, dims)
}

fn flip_dim(a: &SymArray, d: usize, ctx: &Context) -> Result<SymArray, SymError> {
    if d >= a.dims.len() {
        return Ok(a.clone());
    }
    let n = a.dims[d];
    remap(a, &a.dims.clone(), ctx, |sub, s| {
        s[..sub.len()].copy_from_slice(sub);
        s[d] = n - 1 - sub[d];
    })
}

fn flip(args: &[Arg], ctx: &Context, fixed: Option<usize>) -> R {
    nargs(args, 1, if fixed.is_some() { 1 } else { 2 })?;
    let a = to_sym(&args[0], ctx)?;
    let d = match (fixed, args.get(1)) {
        (Some(d), _) => d,
        (None, Some(x)) => dim_arg(x)?,
        (None, None) => first_dim(&a),
    };
    sym_out(flip_dim(&a, d, ctx)?)
}

fn circshift(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 3)?;
    let a = to_sym(&args[0], ctx)?;
    let k = int_values(&args[1])
        .ok_or_else(|| invalid("Shift amount must be an integer scalar or vector."))?;
    let mut shifts = vec![0i64; a.dims.len()];
    match args.get(2) {
        Some(x) => {
            let d = dim_arg(x)?;
            if k.len() != 1 {
                return Err(invalid(
                    "Shift amount must be a scalar when a dimension is specified.",
                ));
            }
            if d < shifts.len() {
                shifts[d] = k[0];
            }
        }
        None if k.len() == 1 => shifts[first_dim(&a)] = k[0],
        None => {
            for (s, v) in shifts.iter_mut().zip(&k) {
                *s = *v;
            }
        }
    }
    let dims = a.dims.clone();
    sym_out(remap(&a, &dims, ctx, |sub, s| {
        for (i, &x) in sub.iter().enumerate() {
            let n = dims[i] as i64;
            s[i] = (x as i64 - shifts[i]).rem_euclid(n.max(1)) as usize;
        }
    })?)
}

fn permute(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let order = int_values(&args[1]).unwrap_or_default();
    let n = order.len();
    let mut seen = vec![false; n];
    let valid = n >= a.dims.len()
        && order.iter().all(|&p| {
            p >= 1 && (p as usize) <= n && !std::mem::replace(&mut seen[p as usize - 1], true)
        });
    if !valid {
        return Err(invalid(
            "ORDER must have at least N elements for an N-D array.",
        ));
    }
    let order: Vec<usize> = order.iter().map(|&p| p as usize - 1).collect();
    let src: Vec<usize> = (0..n)
        .map(|k| a.dims.get(k).copied().unwrap_or(1))
        .collect();
    let dims: Vec<usize> = order.iter().map(|&p| src[p]).collect();
    let b = SymArray {
        dims: src,
        data: a.data.clone(),
    };
    let out = remap(&b, &dims, ctx, |sub, s| {
        for (k, &p) in order.iter().enumerate() {
            s[p] = sub[k];
        }
    })?;
    sym_out(out)
}

fn squeeze(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    if a.dims.len() <= 2 {
        return sym_out(a);
    }
    let mut dims: Vec<usize> = a.dims.iter().copied().filter(|&d| d != 1).collect();
    if dims.len() == 1 {
        dims.push(1);
    }
    sym_out(array::reshape(&a, &dims)?)
}

fn cat(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 1, usize::MAX)?;
    let d = dim_arg(&args[0])?;
    let parts: Vec<SymArray> = args[1..]
        .iter()
        .map(|a| to_sym(a, ctx))
        .collect::<Result<_, _>>()?;
    if parts.is_empty() {
        return sym_out(SymArray::empty(0, 0));
    }
    sym_out(array::cat(d, &parts)?)
}

fn real_number(e: &Expr) -> Option<&Number> {
    e.as_number().filter(|n| n.is_real())
}

/// `a:b`, `a:s:b` with sym operands: the step count `(b - a)/s` must be a real number.
pub fn colon(args: &[Arg], ctx: &Context) -> R {
    nargs(args, 2, 3)?;
    // An empty operand gives an empty row (`sym([]):3` is 1x0).
    let one =
        |a: &Arg| -> Result<Option<Expr>, SymError> { Ok(to_sym(a, ctx)?.data.first().cloned()) };
    let ops = args.iter().map(one).collect::<Result<Vec<_>, _>>()?;
    let Some(ops) = ops.into_iter().collect::<Option<Vec<Expr>>>() else {
        return sym_out(SymArray::empty(1, 0));
    };
    let start = ops[0].clone();
    let (step, stop) = if ops.len() == 3 {
        (ops[1].clone(), ops[2].clone())
    } else {
        (Expr::int(1), ops[1].clone())
    };
    let lim = &ctx.limits;
    // colon doc page: a zero step gives an empty row.
    if step.is_zero() {
        return sym_out(SymArray::empty(1, 0));
    }
    let steps = try_div(&try_sub(&stop, &start, lim)?, &step, lim)?;
    let Some(q) = real_number(&steps) else {
        if steps.is_nan() {
            return sym_out(SymArray::empty(1, 0));
        }
        return Err(invalid(&format!(
            "Unable to compute number of steps from {} to {} by {}.",
            crate::to_matlab(&start),
            crate::to_matlab(&stop),
            crate::to_matlab(&step)
        )));
    };
    let count = q.re.floor();
    if count < dashu_int::IBig::ZERO {
        return sym_out(SymArray::empty(1, 0));
    }
    let count = usize::try_from(&count)
        .ok()
        .filter(|&n| n < 10_000_000)
        .ok_or_else(|| invalid("Requested array exceeds the maximum size."))?
        + 1;
    let mut out = Vec::with_capacity(count);
    let mut cur = start;
    for k in 0..count {
        if k % 1024 == 0 {
            ctx.check_cancel()?;
        }
        if k > 0 {
            cur = try_add(&cur, &step, lim)?;
        }
        out.push(cur.clone());
    }
    sym_out(SymArray::row(out))
}

/// isrow, iscolumn, isvector, isscalar, ismatrix, isempty, length, ndims (any argument class).
pub fn shape_query(name: &str, args: &[Arg]) -> Option<R> {
    let d = args.first()?.dims();
    if args.len() != 1 {
        return Some(nargs(args, 1, 1).map(|_| Vec::new()));
    }
    let two = d.len() == 2;
    let b = |v: bool| Some(Ok(vec![Arg::logical(v)]));
    match name {
        "isrow" => b(two && d[0] == 1),
        "iscolumn" => b(two && d[1] == 1),
        "isvector" => b(two && (d[0] == 1 || d[1] == 1)),
        "isscalar" => b(d.iter().all(|&n| n == 1)),
        "ismatrix" => b(two),
        "isempty" => b(d.contains(&0)),
        "length" => {
            let n = if d.contains(&0) {
                0
            } else {
                d.iter().copied().max().unwrap_or(0)
            };
            Some(Ok(vec![Arg::scalar_f64(n as f64)]))
        }
        "ndims" => Some(Ok(vec![Arg::scalar_f64(d.len() as f64)])),
        _ => None,
    }
}

/// The g2 registry, called from `funcs::call` for names not matched before it.
pub fn call(name: &str, args: &[Arg], ctx: &Context) -> Option<R> {
    Some(match name {
        "sum" => sum_prod(true, args, ctx),
        "prod" => sum_prod(false, args, ctx),
        "cumsum" => cumulative(true, args, ctx),
        "cumprod" => cumulative(false, args, ctx),
        "dot" => dot(args, ctx),
        "cross" => cross(args, ctx),
        "kron" => kron(args, ctx),
        "diag" => diag(args, ctx),
        "tril" => tri(true, args, ctx),
        "triu" => tri(false, args, ctx),
        "trace" => trace(args, ctx),
        "repmat" => repmat(args, ctx),
        "flip" => flip(args, ctx, None),
        "fliplr" => flip(args, ctx, Some(1)),
        "flipud" => flip(args, ctx, Some(0)),
        "circshift" => circshift(args, ctx),
        "permute" => permute(args, ctx),
        "squeeze" => squeeze(args, ctx),
        "cat" => cat(args, ctx),
        "colon" => colon(args, ctx),
        "isrow" | "iscolumn" | "isvector" | "isscalar" | "ismatrix" | "isempty" | "length"
        | "ndims" => {
            if args.is_empty() {
                Err(invalid("Not enough input arguments."))
            } else {
                shape_query(name, args)?
            }
        }
        _ => return None,
    })
}
