//! `SymArray`: column-major array of `Expr` with MATLAB dimension rules (>= 2 dims, trailing
//! singleton dims dropped), shared immutable storage, elementwise ops with implicit expansion,
//! matrix product and integer matrix powers.

use std::sync::Arc;

use dashu_int::IBig;

use crate::expr::{Const, Expr, Func, Node, try_add, try_div, try_mul, try_pow, try_sub};
use crate::num::Number;
use crate::{Limits, SymError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymArray {
    pub dims: Vec<usize>,
    pub data: Arc<[Expr]>,
}

/// Elementwise binary operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Plus,
    Minus,
    Times,
    RDivide,
    LDivide,
    Power,
}

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// MATLAB dims: at least 2, trailing singleton dims removed.
pub fn norm_dims(dims: &[usize]) -> Vec<usize> {
    let mut d: Vec<usize> = dims.to_vec();
    while d.len() > 2 && d[d.len() - 1] == 1 {
        d.pop();
    }
    while d.len() < 2 {
        d.push(1);
    }
    d
}

impl SymArray {
    pub fn scalar(e: Expr) -> SymArray {
        SymArray {
            dims: vec![1, 1],
            data: Arc::from(vec![e]),
        }
    }
    /// From column-major data; `numel(dims)` must equal `data.len()`.
    pub fn from_vec(data: Vec<Expr>, dims: &[usize]) -> Result<SymArray, SymError> {
        let dims = norm_dims(dims);
        let n = dims.iter().try_fold(1usize, |a, &b| a.checked_mul(b));
        if n != Some(data.len()) {
            return Err(invalid("Number of elements must match the dimensions."));
        }
        Ok(SymArray {
            dims,
            data: Arc::from(data),
        })
    }
    pub fn zeros(dims: &[usize]) -> Result<SymArray, SymError> {
        let n = dims
            .iter()
            .try_fold(1usize, |a, &b| a.checked_mul(b))
            .filter(|&n| n <= 100_000_000)
            .ok_or_else(|| invalid("Requested array exceeds the maximum size."))?;
        SymArray::from_vec(vec![Expr::int(0); n], dims)
    }
    pub fn row(data: Vec<Expr>) -> SymArray {
        let n = data.len();
        SymArray {
            dims: vec![1, n],
            data: Arc::from(data),
        }
    }
    pub fn empty(rows: usize, cols: usize) -> SymArray {
        SymArray {
            dims: vec![rows, cols],
            data: Arc::from(Vec::new()),
        }
    }
    pub fn numel(&self) -> usize {
        self.data.len()
    }
    pub fn is_scalar(&self) -> bool {
        self.data.len() == 1
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub fn rows(&self) -> usize {
        self.dims[0]
    }
    /// Columns counting all trailing dims (MATLAB `size(A, 2)` for 2-D).
    pub fn cols(&self) -> usize {
        self.dims[1..].iter().product()
    }
    pub fn is_matrix(&self) -> bool {
        self.dims.len() == 2
    }
    /// Element by linear (0-based) index.
    pub fn get_linear(&self, k: usize) -> Option<&Expr> {
        self.data.get(k)
    }
    /// Element by 0-based subscripts (missing trailing subscripts are 0).
    pub fn get(&self, subs: &[usize]) -> Option<&Expr> {
        self.linear_index(subs).and_then(|k| self.data.get(k))
    }
    /// Column-major linear index of 0-based subscripts.
    pub fn linear_index(&self, subs: &[usize]) -> Option<usize> {
        let mut k = 0usize;
        let mut stride = 1usize;
        for (i, &d) in self.dims.iter().enumerate() {
            let s = subs.get(i).copied().unwrap_or(0);
            if s >= d {
                return None;
            }
            k += s * stride;
            stride *= d;
        }
        if subs.len() > self.dims.len() && subs[self.dims.len()..].iter().any(|&s| s != 0) {
            return None;
        }
        Some(k)
    }
    pub fn map(
        &self,
        mut f: impl FnMut(&Expr) -> Result<Expr, SymError>,
    ) -> Result<SymArray, SymError> {
        let data = self
            .data
            .iter()
            .map(&mut f)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SymArray {
            dims: self.dims.clone(),
            data: Arc::from(data),
        })
    }
}

/// `.'`: N-D arrays are an error like MATLAB.
pub fn transpose(a: &SymArray) -> Result<SymArray, SymError> {
    if !a.is_matrix() {
        return Err(invalid("Transpose on ND array is not defined."));
    }
    let (r, c) = (a.dims[0], a.dims[1]);
    let mut out = Vec::with_capacity(a.numel());
    for i in 0..r {
        for j in 0..c {
            out.push(a.data[i + j * r].clone());
        }
    }
    SymArray::from_vec(out, &[c, r])
}

/// Complex conjugate of one element: numbers and real constants exactly; sums and products
/// distribute; integer powers distribute; anything else is `conj(e)` (no assumptions yet).
pub fn conj(e: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    conj_depth(e, lim, 0)
}

fn conj_depth(e: &Expr, lim: &Limits, depth: usize) -> Result<Expr, SymError> {
    if depth > lim.max_depth {
        return Ok(Expr::func(Func::Conj, vec![e.clone()]));
    }
    Ok(match e.node() {
        Node::Num(n) => Expr::num(Number {
            re: n.re.clone(),
            im: -n.im.clone(),
            float: n.float,
        }),
        Node::Const(_) | Node::Bool(_) => e.clone(),
        Node::Fn(Func::Conj, args) if args.len() == 1 => args[0].clone(),
        Node::Add(v) => {
            let mut acc = Expr::int(0);
            for t in v {
                acc = try_add(&acc, &conj_depth(t, lim, depth + 1)?, lim)?;
            }
            acc
        }
        Node::Mul(v) => {
            let mut acc = Expr::int(1);
            for t in v {
                acc = try_mul(&acc, &conj_depth(t, lim, depth + 1)?, lim)?;
            }
            acc
        }
        Node::Pow(b, x) if x.as_number().is_some_and(|n| n.is_integer()) => {
            try_pow(&conj_depth(b, lim, depth + 1)?, x, lim)?
        }
        _ => Expr::func(Func::Conj, vec![e.clone()]),
    })
}

/// `'`: conjugate transpose.
pub fn ctranspose(a: &SymArray, lim: &Limits) -> Result<SymArray, SymError> {
    transpose(a)?.map(|e| conj(e, lim))
}

/// `reshape(A, dims)`.
pub fn reshape(a: &SymArray, dims: &[usize]) -> Result<SymArray, SymError> {
    let n = dims.iter().try_fold(1usize, |x, &y| x.checked_mul(y));
    if n != Some(a.numel()) {
        return Err(invalid(
            "Number of elements must not change. Use [] as one of the size inputs to automatically calculate the appropriate size for that dimension.",
        ));
    }
    Ok(SymArray {
        dims: norm_dims(dims),
        data: a.data.clone(),
    })
}

/// Concatenate along `dim` (0-based); empty `0-by-0` operands are skipped like MATLAB.
pub fn cat(dim: usize, parts: &[SymArray]) -> Result<SymArray, SymError> {
    let parts: Vec<&SymArray> = parts
        .iter()
        .filter(|p| !(p.is_empty() && p.dims.iter().all(|&d| d == 0) && p.dims.len() == 2))
        .collect();
    if parts.is_empty() {
        return Ok(SymArray::empty(0, 0));
    }
    if parts.len() == 1 {
        return Ok(parts[0].clone());
    }
    let nd = parts
        .iter()
        .map(|p| p.dims.len())
        .max()
        .unwrap_or(2)
        .max(dim + 1);
    let dim_of = |p: &SymArray, k: usize| p.dims.get(k).copied().unwrap_or(1);
    let first = parts[0];
    for p in &parts[1..] {
        for k in 0..nd {
            if k != dim && dim_of(p, k) != dim_of(first, k) {
                return Err(invalid(
                    "Dimensions of arrays being concatenated are not consistent.",
                ));
            }
        }
    }
    let mut out_dims: Vec<usize> = (0..nd).map(|k| dim_of(first, k)).collect();
    out_dims[dim] = parts.iter().map(|p| dim_of(p, dim)).sum();
    // Block size below `dim` and number of blocks above it.
    let inner: usize = (0..dim).map(|k| out_dims[k]).product();
    let outer: usize = (dim + 1..nd).map(|k| out_dims[k]).product();
    let mut out = Vec::with_capacity(out_dims.iter().product());
    for o in 0..outer {
        for p in &parts {
            let chunk = inner * dim_of(p, dim);
            out.extend_from_slice(&p.data[o * chunk..(o + 1) * chunk]);
        }
    }
    SymArray::from_vec(out, &out_dims)
}

pub fn horzcat(parts: &[SymArray]) -> Result<SymArray, SymError> {
    cat(1, parts)
}

pub fn vertcat(parts: &[SymArray]) -> Result<SymArray, SymError> {
    cat(0, parts)
}

/// Result dims of implicit expansion, or the MATLAB error.
pub fn broadcast_dims(a: &[usize], b: &[usize]) -> Result<Vec<usize>, SymError> {
    let nd = a.len().max(b.len());
    let mut out = Vec::with_capacity(nd);
    for k in 0..nd {
        let x = a.get(k).copied().unwrap_or(1);
        let y = b.get(k).copied().unwrap_or(1);
        out.push(if x == y {
            x
        } else if x == 1 {
            y
        } else if y == 1 {
            x
        } else {
            return Err(invalid(
                "Arrays have incompatible sizes for this operation.",
            ));
        });
    }
    Ok(out)
}

/// Elementwise `f(a_k, b_k)` with implicit expansion; checks the cancel flag between elements.
pub fn zip_with(
    a: &SymArray,
    b: &SymArray,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    mut f: impl FnMut(&Expr, &Expr) -> Result<Expr, SymError>,
) -> Result<SymArray, SymError> {
    let dims = broadcast_dims(&a.dims, &b.dims)?;
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    let nd = dims.len();
    let mut sub = vec![0usize; nd];
    let idx = |arr: &SymArray, sub: &[usize]| -> usize {
        let mut k = 0;
        let mut stride = 1;
        for (i, &s) in sub.iter().enumerate() {
            let d = arr.dims.get(i).copied().unwrap_or(1);
            if d != 1 {
                k += s * stride;
            }
            stride *= d;
        }
        k
    };
    for _ in 0..n {
        if let Some(c) = cancel
            && c.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(SymError::Cancelled);
        }
        out.push(f(&a.data[idx(a, &sub)], &b.data[idx(b, &sub)])?);
        for (i, s) in sub.iter_mut().enumerate() {
            *s += 1;
            if *s < dims[i] {
                break;
            }
            *s = 0;
        }
    }
    SymArray::from_vec(out, &dims)
}

/// One elementwise scalar operation.
pub fn scalar_op(op: BinOp, x: &Expr, y: &Expr, lim: &Limits) -> Result<Expr, SymError> {
    match op {
        BinOp::Plus => try_add(x, y, lim),
        BinOp::Minus => try_sub(x, y, lim),
        BinOp::Times => try_mul(x, y, lim),
        BinOp::RDivide => try_div(x, y, lim),
        BinOp::LDivide => try_div(y, x, lim),
        BinOp::Power => try_pow(x, y, lim),
    }
}

pub fn elementwise(
    op: BinOp,
    a: &SymArray,
    b: &SymArray,
    lim: &Limits,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<SymArray, SymError> {
    zip_with(a, b, cancel, |x, y| scalar_op(op, x, y, lim))
}

pub fn uminus(a: &SymArray, lim: &Limits) -> Result<SymArray, SymError> {
    a.map(|e| try_mul(&Expr::int(-1), e, lim))
}

/// Matrix product; a scalar operand multiplies elementwise.
pub fn mtimes(
    a: &SymArray,
    b: &SymArray,
    lim: &Limits,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<SymArray, SymError> {
    if a.is_scalar() || b.is_scalar() {
        return elementwise(BinOp::Times, a, b, lim, cancel);
    }
    if !a.is_matrix() || !b.is_matrix() {
        return Err(invalid(
            "Arguments must be 2-D, or at least one argument must be scalar. Use TIMES (.*) for elementwise multiplication.",
        ));
    }
    let (m, k, n) = (a.dims[0], a.dims[1], b.dims[1]);
    if b.dims[0] != k {
        return Err(invalid(
            "Incorrect dimensions for matrix multiplication. Check that the number of columns in the first matrix matches the number of rows in the second matrix. To operate on each element of the matrix individually, use TIMES (.*) for elementwise multiplication.",
        ));
    }
    let cells = m
        .checked_mul(n)
        .filter(|&c| c <= 100_000_000)
        .ok_or_else(|| invalid("Requested array exceeds the maximum size."))?;
    let mut out = Vec::with_capacity(cells);
    for j in 0..n {
        for i in 0..m {
            if let Some(c) = cancel
                && c.load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SymError::Cancelled);
            }
            let mut terms = Vec::with_capacity(k);
            for t in 0..k {
                terms.push(try_mul(&a.data[i + t * m], &b.data[t + j * k], lim)?);
            }
            out.push(crate::expr::try_add_all(&terms, lim)?);
        }
    }
    SymArray::from_vec(out, &[m, n])
}

fn identity(n: usize) -> SymArray {
    let mut v = vec![Expr::int(0); n * n];
    for i in 0..n {
        v[i + i * n] = Expr::int(1);
    }
    SymArray {
        dims: vec![n, n],
        data: Arc::from(v),
    }
}

/// `A^p`: scalar^scalar is `power`; square matrix to a non-negative integer by repeated squaring.
pub fn mpower(
    a: &SymArray,
    p: &SymArray,
    lim: &Limits,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<SymArray, SymError> {
    if a.is_scalar() && p.is_scalar() {
        return elementwise(BinOp::Power, a, p, lim, cancel);
    }
    if !p.is_scalar() {
        return Err(invalid(
            "Matrix powers with a matrix exponent are not supported yet.",
        ));
    }
    if !a.is_matrix() || a.dims[0] != a.dims[1] {
        return Err(invalid(
            "Incorrect dimensions for raising a matrix to a power. Check that the matrix is square and the power is a scalar. To operate on each element of the matrix individually, use POWER (.^) for elementwise matrix powers.",
        ));
    }
    let n = match p.data[0].as_number().and_then(Number::to_ibig) {
        Some(n) => n,
        None => {
            return Err(invalid(
                "Matrix powers with a non-integer exponent are not supported yet.",
            ));
        }
    };
    if n < IBig::ZERO {
        return Err(invalid(
            "Negative matrix powers (matrix inverse) are not supported yet.",
        ));
    }
    let mut e: u64 = u64::try_from(&n).map_err(|_| SymError::ExponentTooLarge {
        limit: lim.max_pow_exp,
    })?;
    if e > lim.max_pow_exp {
        return Err(SymError::ExponentTooLarge {
            limit: lim.max_pow_exp,
        });
    }
    // Start from the first set bit, not the identity: [Inf,0;0,1]^1 must keep its 0 (0*Inf = NaN).
    let mut result: Option<SymArray> = None;
    let mut base = a.clone();
    while e > 0 {
        if e & 1 == 1 {
            result = Some(match result {
                None => base.clone(),
                Some(r) => mtimes(&r, &base, lim, cancel)?,
            });
        }
        e >>= 1;
        if e > 0 {
            base = mtimes(&base, &base, lim, cancel)?;
        }
    }
    Ok(result.unwrap_or_else(|| identity(a.dims[0])))
}

/// True when the element contains no symbols (numbers, constants and functions of them).
pub fn is_constant_expr(e: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(_) => return false,
            Node::Fn(Func::Named(_), _) => return false,
            Node::Const(Const::Pi | Const::E | Const::Inf | Const::NaN) | Node::Num(_) => {}
            n => stack.extend(n.children().cloned()),
        }
    }
    true
}
