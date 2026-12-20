//! Special functions (stage 4 t2): gamma family (`gammaln`, `igamma`, `pochhammer`, `beta`)
//! and error function family (`erf`, `erfc`, `erfi`, `erfinv`, `erfcinv`, `dawson`), plus
//! arbitrary-precision `vpa` (dashu `FBig`) and `double` (`f64`) kernels.
//!
//! Every series, continued-fraction, and root-finding loop respects `Limits` and checks the
//! cancellation flag so no input can hang or overflow the stack.

use std::sync::atomic::{AtomicBool, Ordering};

use dashu_int::ops::{Abs, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::array;
use crate::elem::{self, could_extract_minus, factorial_int};
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::float::{
    self, Cx, D, DEFAULT_DIGITS, GUARD, WORK, cadd, cdiv, cexp, clog, cmul, csub, cx_real,
    cx_to_number, dint, exp_real, is_neg, is_real_cx, is_zero, lead_zeros, mag10, num_cx,
    round_number, sin_cos_real, to_d, to_f64, too_large,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::{Limits, SymError};

type R = Result<Expr, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), SymError> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(SymError::Cancelled);
    }
    Ok(())
}

fn fun1(f: Func, x: &Expr) -> Expr {
    Expr::func(f, vec![x.clone()])
}

fn negate(x: &Expr, lim: &Limits) -> R {
    if let Node::Add(v) = x.node() {
        let mut acc = Expr::int(0);
        for t in v {
            acc = try_add(&acc, &try_mul(&Expr::int(-1), t, lim)?, lim)?;
        }
        return Ok(acc);
    }
    try_mul(&Expr::int(-1), x, lim)
}

fn is_nonpos_int_number(n: &Number) -> bool {
    n.is_real() && n.is_integer() && (n.is_zero() || n.is_negative())
}

fn small_pos_int(x: &Expr, max: u64) -> Option<u64> {
    let n = x.as_number().filter(|n| n.is_real() && n.is_integer())?;
    let i = n.to_ibig()?;
    if i <= IBig::ZERO {
        return None;
    }
    u64::try_from(&i).ok().filter(|&v| v <= max)
}

fn small_signed_int(x: &Expr, max_abs: i64) -> Option<i64> {
    if max_abs < 0 {
        return None;
    }
    let n = x.as_number().filter(|n| n.is_real() && n.is_integer())?;
    let i = n.to_ibig()?;
    i64::try_from(&i)
        .ok()
        .filter(|&v| v.unsigned_abs() <= max_abs as u64)
}

fn is_half_int(n: &Number) -> bool {
    if !n.is_real() {
        return false;
    }
    let t = &n.re * RBig::from(2);
    t.denominator() == &UBig::ONE
}

fn is_exact_half(x: &Expr) -> bool {
    x.as_number()
        .is_some_and(|n| n.is_real() && n.re == RBig::from_parts(IBig::ONE, UBig::from(2u8)))
}

fn float_prec_of(a: &Expr, b: Option<&Expr>) -> Option<u32> {
    let da = a.as_number().and_then(|n| n.float);
    let db = b.and_then(|e| e.as_number()).and_then(|n| n.float);
    match (da, db) {
        (Some(p1), Some(p2)) => Some(p1.max(p2)),
        (Some(p), None) | (None, Some(p)) => Some(p),
        (None, None) => None,
    }
}

// ============================================================================
// Symbolic evaluation rules (called from funcs.rs, simplify.rs, float.rs, ...)
// ============================================================================

/// `gammaln(x)`: exact rules at 1, 2, small positive integers, 1/2, Inf, nonpositive integers.
pub fn eval_gammaln(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if x.inf_sign() == Some(1) {
        return Ok(Expr::inf());
    }
    if let Some(n) = x.as_number() {
        if n.float.is_some() {
            let d = n.float.unwrap_or(DEFAULT_DIGITS);
            return eval_vpa_1_expr(&Func::Gammaln, n, d, lim, Some(&ctx.cancel))
                .map(|o| o.unwrap_or_else(|| fun1(Func::Gammaln, x)));
        }
        if is_nonpos_int_number(n) {
            return Ok(Expr::inf());
        }
        if let Some(k) = small_pos_int(x, 20) {
            if k <= 2 {
                return Ok(Expr::int(0));
            }
            let f = factorial_int(k - 1, ctx)?;
            return elem::log(&Expr::num(Number::from_ibig(f)), lim);
        }
        if is_exact_half(x) {
            let lpi = elem::log(&Expr::pi(), lim)?;
            return try_div(&lpi, &Expr::int(2), lim);
        }
    }
    Ok(fun1(Func::Gammaln, x))
}

/// `igamma(a, z)` (upper incomplete gamma, SymPy `uppergamma(a, z)`).
pub fn eval_igamma(a: &Expr, z: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if a.is_nan() || z.is_nan() {
        return Ok(Expr::nan());
    }
    if let (Some(na), Some(nz)) = (a.as_number(), z.as_number())
        && let Some(d) = float_prec_of(a, Some(z))
    {
        return eval_vpa_2_expr(&Func::Igamma, na, nz, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| Expr::func(Func::Igamma, vec![a.clone(), z.clone()])));
    }
    if z.is_zero() {
        return elem::gamma(a, ctx);
    }
    if z.inf_sign() == Some(1) {
        return Ok(Expr::int(0));
    }
    if let Some(n) = small_pos_int(a, 12) {
        // igamma(n, z) = (n - 1)! * exp(-z) * sum_{k=0}^{n-1} z^k / k!
        //              = exp(-z) * sum_{k=0}^{n-1} ((n - 1)!/k!) * z^k
        let nz = negate(z, lim)?;
        let ez = elem::exp(&nz, lim)?;
        if n == 1 {
            return Ok(ez);
        }
        let nm1_fact = factorial_int(n - 1, ctx)?;
        let mut terms = Vec::with_capacity(n as usize);
        let mut k_fact = IBig::ONE;
        for k in 0..n {
            if k > 0 {
                k_fact *= IBig::from(k);
            }
            let coeff = Expr::num(Number::from_ibig(&nm1_fact / &k_fact));
            let zk = try_pow(z, &Expr::int(k as i64), lim)?;
            terms.push(try_mul(&coeff, &zk, lim)?);
        }
        let poly = try_add_all(&terms, lim)?;
        return try_mul(&ez, &poly, lim);
    }
    if is_exact_half(a) {
        let sp = try_pow(&Expr::pi(), &Expr::rational(1, 2), lim)?;
        let sz = try_pow(z, &Expr::rational(1, 2), lim)?;
        let ec = eval_erfc(&sz, ctx)?;
        return try_mul(&sp, &ec, lim);
    }
    Ok(Expr::func(Func::Igamma, vec![a.clone(), z.clone()]))
}

/// `pochhammer(x, n)` (rising factorial `(x)_n = gamma(x + n)/gamma(x)`, SymPy `rf(x, n)`).
pub fn eval_pochhammer(x: &Expr, n: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() || n.is_nan() {
        return Ok(Expr::nan());
    }
    if let (Some(nx), Some(nn)) = (x.as_number(), n.as_number())
        && let Some(d) = float_prec_of(x, Some(n))
    {
        return eval_vpa_2_expr(&Func::Pochhammer, nx, nn, d, lim, Some(&ctx.cancel)).map(|o| {
            o.unwrap_or_else(|| Expr::func(Func::Pochhammer, vec![x.clone(), n.clone()]))
        });
    }
    if n.is_zero() {
        return Ok(Expr::int(1));
    }
    if n.is_one() {
        return Ok(x.clone());
    }
    if let Some(k) = small_signed_int(n, 20) {
        return pochhammer_int_product(x, k, ctx);
    }
    // Exact numeric values for rational/integer (x, n)
    if let (Some(nx), Some(nn)) = (x.as_number(), n.as_number())
        && nx.is_real()
        && nn.is_real()
    {
        if nn.is_integer() {
            if let Some(k) = nn.to_ibig().and_then(|v| i64::try_from(&v).ok())
                && k.unsigned_abs() <= 10_000
            {
                return pochhammer_int_product(x, k, ctx);
            }
            return Ok(Expr::func(Func::Pochhammer, vec![x.clone(), n.clone()]));
        }
        let sum = nx.add(nn);
        if is_half_int(nx) && is_half_int(&sum) {
            let x_pole = is_nonpos_int_number(nx);
            let s_pole = is_nonpos_int_number(&sum);
            if x_pole && !s_pole {
                return Ok(Expr::int(0));
            }
            if s_pole && !x_pole {
                return Ok(Expr::inf());
            }
            if !x_pole && !s_pole {
                let gx = elem::gamma(x, ctx)?;
                let gxn = elem::gamma(&Expr::num(sum), ctx)?;
                return try_div(&gxn, &gx, lim);
            }
        }
    }
    Ok(Expr::func(Func::Pochhammer, vec![x.clone(), n.clone()]))
}

fn pochhammer_int_product(x: &Expr, k: i64, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if k == 0 {
        return Ok(Expr::int(1));
    }
    if k > 0 {
        // For numeric x, fold incrementally to detect zero and respect max_bits.
        if x.as_number().is_some() {
            let mut acc = Expr::int(1);
            for j in 0..k {
                if j % 256 == 0 {
                    ctx.check_cancel()?;
                }
                let term = try_add(x, &Expr::int(j), lim)?;
                if term.is_zero() {
                    return Ok(Expr::int(0));
                }
                acc = try_mul(&acc, &term, lim)?;
            }
            return Ok(acc);
        }
        let mut factors = Vec::with_capacity(k as usize);
        for j in 0..k {
            factors.push(try_add(x, &Expr::int(j), lim)?);
        }
        return try_mul_all(&factors, lim);
    }
    let m = k.unsigned_abs();
    if m > 10_000 {
        return Ok(Expr::func(Func::Pochhammer, vec![x.clone(), Expr::int(k)]));
    }
    if x.as_number().is_some() {
        let mut acc = Expr::int(1);
        for j in 1..=m {
            if j % 256 == 0 {
                ctx.check_cancel()?;
            }
            let term = try_sub(x, &Expr::int(j as i64), lim)?;
            if term.is_zero() {
                return Ok(Expr::inf());
            }
            acc = try_mul(&acc, &term, lim)?;
        }
        return try_div(&Expr::int(1), &acc, lim);
    }
    let mut factors = Vec::with_capacity(m as usize);
    for j in 1..=m {
        factors.push(try_sub(x, &Expr::int(j as i64), lim)?);
    }
    let denom = try_mul_all(&factors, lim)?;
    try_div(&Expr::int(1), &denom, lim)
}

/// `beta(x, y)`: exact values via `gamma(x)*gamma(y)/gamma(x+y)` for positive integers/half-integers.
pub fn eval_beta(x: &Expr, y: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() || y.is_nan() {
        return Ok(Expr::nan());
    }
    if let (Some(nx), Some(ny)) = (x.as_number(), y.as_number())
        && let Some(d) = float_prec_of(x, Some(y))
    {
        return eval_vpa_2_expr(&Func::Beta, nx, ny, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| Expr::func(Func::Beta, vec![x.clone(), y.clone()])));
    }
    if let (Some(nx), Some(ny)) = (x.as_number(), y.as_number())
        && nx.is_real()
        && ny.is_real()
        && is_half_int(nx)
        && is_half_int(ny)
    {
        let sum = nx.add(ny);
        let xp = is_nonpos_int_number(nx);
        let yp = is_nonpos_int_number(ny);
        let sp = is_nonpos_int_number(&sum);
        if (xp || yp) && !sp {
            return Ok(Expr::inf());
        }
        if !xp && !yp && sp {
            return Ok(Expr::int(0));
        }
        if !xp && !yp && !sp && nx.sign() == Some(1) && ny.sign() == Some(1) {
            let gx = elem::gamma(x, ctx)?;
            let gy = elem::gamma(y, ctx)?;
            let gxy = elem::gamma(&Expr::num(sum), ctx)?;
            return try_div(&try_mul(&gx, &gy, lim)?, &gxy, lim);
        }
    }
    Ok(Expr::func(Func::Beta, vec![x.clone(), y.clone()]))
}

/// `erf(x)`: 0, +-Inf, odd parity, `erf(erfinv(u)) = u`.
pub fn eval_erf(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Erf, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Erf, x)));
    }
    if x.is_zero() {
        return Ok(Expr::int(0));
    }
    if let Some(s) = x.inf_sign() {
        return Ok(Expr::int(i64::from(s)));
    }
    if let Node::Fn(Func::Erfinv, args) = x.node()
        && args.len() == 1
    {
        return Ok(args[0].clone());
    }
    if could_extract_minus(x) {
        let nx = negate(x, lim)?;
        let inner = eval_erf(&nx, ctx)?;
        return negate(&inner, lim);
    }
    Ok(fun1(Func::Erf, x))
}

/// `erfc(x)`: 0 -> 1, Inf -> 0, -Inf -> 2, `erfc(erfcinv(u)) = u`.
pub fn eval_erfc(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Erfc, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Erfc, x)));
    }
    if x.is_zero() {
        return Ok(Expr::int(1));
    }
    match x.inf_sign() {
        Some(1) => return Ok(Expr::int(0)),
        Some(-1) => return Ok(Expr::int(2)),
        _ => {}
    }
    if let Node::Fn(Func::Erfcinv, args) = x.node()
        && args.len() == 1
    {
        return Ok(args[0].clone());
    }
    Ok(fun1(Func::Erfc, x))
}

/// `erfi(x)`: 0 -> 0, Inf -> Inf, -Inf -> -Inf, odd parity.
pub fn eval_erfi(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Erfi, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Erfi, x)));
    }
    if x.is_zero() {
        return Ok(Expr::int(0));
    }
    match x.inf_sign() {
        Some(1) => return Ok(Expr::inf()),
        Some(-1) => return Ok(Expr::neg_inf()),
        _ => {}
    }
    if could_extract_minus(x) {
        let nx = negate(x, lim)?;
        let inner = eval_erfi(&nx, ctx)?;
        return negate(&inner, lim);
    }
    Ok(fun1(Func::Erfi, x))
}

/// `erfinv(x)`: 0 -> 0, 1 -> Inf, -1 -> -Inf, odd parity.
pub fn eval_erfinv(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Erfinv, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Erfinv, x)));
    }
    if x.is_zero() {
        return Ok(Expr::int(0));
    }
    if x.is_one() {
        return Ok(Expr::inf());
    }
    if x.as_number().is_some_and(Number::is_minus_one) {
        return Ok(Expr::neg_inf());
    }
    if could_extract_minus(x) {
        let nx = negate(x, lim)?;
        let inner = eval_erfinv(&nx, ctx)?;
        return negate(&inner, lim);
    }
    Ok(fun1(Func::Erfinv, x))
}

/// `erfcinv(x)`: 1 -> 0, 0 -> Inf, 2 -> -Inf.
pub fn eval_erfcinv(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Erfcinv, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Erfcinv, x)));
    }
    if x.is_one() {
        return Ok(Expr::int(0));
    }
    if x.is_zero() {
        return Ok(Expr::inf());
    }
    if x.as_number()
        .is_some_and(|n| n.is_real() && n.re == RBig::from(2))
    {
        return Ok(Expr::neg_inf());
    }
    Ok(fun1(Func::Erfcinv, x))
}

/// `dawson(x)`: 0 -> 0, +-Inf -> 0, odd parity.
pub fn eval_dawson(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(n) = x.as_number()
        && n.float.is_some()
    {
        let d = n.float.unwrap_or(DEFAULT_DIGITS);
        return eval_vpa_1_expr(&Func::Dawson, n, d, lim, Some(&ctx.cancel))
            .map(|o| o.unwrap_or_else(|| fun1(Func::Dawson, x)));
    }
    if x.is_zero() || x.inf_sign().is_some() {
        return Ok(Expr::int(0));
    }
    if could_extract_minus(x) {
        let nx = negate(x, lim)?;
        let inner = eval_dawson(&nx, ctx)?;
        return negate(&inner, lim);
    }
    Ok(fun1(Func::Dawson, x))
}

// ============================================================================
// Builtin entry points for funcs.rs
// ============================================================================

fn nargs(args: &[Arg], min: usize, max: usize) -> Result<(), SymError> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

fn unary_fn(
    args: &[Arg],
    ctx: &Context,
    f: impl Fn(&Expr, &Context) -> R,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let out = a.map(|x| {
        ctx.check_cancel()?;
        f(x, ctx)
    })?;
    Ok(vec![Arg::Sym(out)])
}

fn binary_fn(
    args: &[Arg],
    ctx: &Context,
    f: impl Fn(&Expr, &Expr, &Context) -> R,
) -> Result<Vec<Out>, SymError> {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    let out = array::zip_with(&a, &b, Some(&ctx.cancel), |x, y| f(x, y, ctx))?;
    Ok(vec![Arg::Sym(out)])
}

pub fn gammaln_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_gammaln)
}

pub fn igamma_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary_fn(args, ctx, eval_igamma)
}

pub fn pochhammer_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary_fn(args, ctx, eval_pochhammer)
}

pub fn beta_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    binary_fn(args, ctx, eval_beta)
}

pub fn erf_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_erf)
}

pub fn erfc_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_erfc)
}

pub fn erfi_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_erfi)
}

pub fn erfinv_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_erfinv)
}

pub fn erfcinv_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_erfcinv)
}

pub fn dawson_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    unary_fn(args, ctx, eval_dawson)
}

pub fn psi_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    if args.len() == 1 {
        let a = to_sym(&args[0], ctx)?;
        return Ok(vec![Arg::Sym(a.map(|x| Ok(fun1(Func::Psi, x)))?)]);
    }
    let k = to_sym(&args[0], ctx)?;
    let x = to_sym(&args[1], ctx)?;
    let out = array::zip_with(&k, &x, Some(&ctx.cancel), |ki, xi| {
        Ok(Expr::func(Func::Psi, vec![ki.clone(), xi.clone()]))
    })?;
    Ok(vec![Arg::Sym(out)])
}

// ============================================================================
// Arbitrary-precision dashu FBig kernels
// ============================================================================

/// `FBig` with explicit precision `p`.
fn dp(v: i64, p: usize) -> D {
    dint(v).with_precision(p).value()
}

fn cneg(z: &Cx) -> Cx {
    (-z.0.clone(), -z.1.clone())
}

fn cx_mag_approx(z: &Cx) -> f64 {
    to_f64(&z.0).hypot(to_f64(&z.1))
}

fn cx_mag_exp10(z: &Cx) -> isize {
    let m0 = if is_zero(&z.0) {
        isize::MIN / 2
    } else {
        mag10(&z.0)
    };
    let m1 = if is_zero(&z.1) {
        isize::MIN / 2
    } else {
        mag10(&z.1)
    };
    m0.max(m1)
}

fn cx_is_zero(z: &Cx) -> bool {
    is_zero(&z.0) && is_zero(&z.1)
}

fn cx_is_nonpos_int(z: &Cx) -> Option<u64> {
    if !is_zero(&z.1) {
        return None;
    }
    if z.0.clone().floor() != z.0 {
        return None;
    }
    if !is_zero(&z.0) && !is_neg(&z.0) {
        return None;
    }
    let i = (-z.0.clone()).to_int().value();
    u64::try_from(&i).ok()
}

fn cx_int_ibig(z: &Cx) -> Option<IBig> {
    if !is_zero(&z.1) || z.0.clone().floor() != z.0 {
        return None;
    }
    Some(z.0.to_int().value())
}

fn cx_small_int(z: &Cx, max_abs: i64) -> Option<i64> {
    if max_abs < 0 {
        return None;
    }
    let i = cx_int_ibig(z)?;
    i64::try_from(&i)
        .ok()
        .filter(|&v| v.unsigned_abs() <= max_abs as u64)
}

fn cx_with_prec(z: &Cx, p: usize) -> Cx {
    (
        z.0.clone().with_precision(p).value(),
        z.1.clone().with_precision(p).value(),
    )
}

/// Next row of the Seidel boustrophedon triangle for Euler zigzag / tangent numbers.
fn next_seidel_row(row: &[UBig]) -> Vec<UBig> {
    let mut next = Vec::with_capacity(row.len() + 1);
    let mut acc = UBig::ZERO;
    next.push(UBig::ZERO);
    for v in row.iter().rev() {
        acc += v;
        next.push(acc.clone());
    }
    next
}

/// Stirling's asymptotic series for `loggamma(w)` assuming `Re(w) >= R(p)`.
fn stirling_loggamma(
    w: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    let _ = lim;
    let wp = cx_with_prec(w, p);
    let half = D::from_parts(IBig::from(5), -1).with_precision(p).value();
    let one = dp(1, p);
    let two_pi = D::pi(p) * dp(2, p);
    let half_log_2pi = two_pi.ln() * &half;

    let Some(ln_w) = clog(&wp, p) else {
        return Err(invalid("loggamma pole at 0"));
    };
    let w_minus_half = (&wp.0 - &half, wp.1.clone());
    let mut s = csub(&cmul(&w_minus_half, &ln_w), &wp);
    s = cadd(&s, &cx_real(half_log_2pi));

    let Some(inv_w) = cdiv(&cx_real(one.clone()), &wp) else {
        return Err(invalid("loggamma pole at 0"));
    };
    let inv_w2 = cmul(&inv_w, &inv_w);
    let mut pw = inv_w;

    let mut seidel = vec![UBig::ONE];
    let max_k = (p * 4).clamp(64, 50_000);
    let target_diff = -(p as isize) - 2;

    for k in 1..=max_k {
        if k % 16 == 0 {
            check_cancel(cancel)?;
        }
        if k == 1 {
            seidel = next_seidel_row(&seidel);
        } else {
            seidel = next_seidel_row(&seidel);
            seidel = next_seidel_row(&seidel);
        }
        let tk = seidel.last().cloned().unwrap_or(UBig::ZERO);
        // coeff_k = (-1)^(k-1) * T_k / ((2k - 1) * 2^(2k) * (2^(2k) - 1))
        let p2: UBig = UBig::ONE << (2 * k);
        let denom = UBig::from(2 * k - 1) * &p2 * (&p2 - UBig::ONE);
        let num_d = D::from_parts(IBig::from(tk), 0).with_precision(p).value();
        let den_d = D::from_parts(IBig::from(denom), 0)
            .with_precision(p)
            .value();
        let mut c = num_d / den_d;
        if k % 2 == 0 {
            c = -c;
        }
        let term = (&c * &pw.0, c * &pw.1);
        let term_exp = cx_mag_exp10(&term);
        let sum_exp = cx_mag_exp10(&s).max(0);
        s = cadd(&s, &term);
        if cx_is_zero(&term) || term_exp - sum_exp < target_diff {
            break;
        }
        pw = cmul(&pw, &inv_w2);
    }
    if is_real_cx(w) && !is_neg(&w.0) {
        s.1 = D::ZERO;
    }
    Ok(s)
}

/// `loggamma(z)` for `Re(z) >= 0.5` by shifting up to `Re >= R(p)` and applying Stirling.
fn loggamma_right(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    let r_thresh = ((p as f64) * 0.65).ceil() as usize + 10;
    let re_f = to_f64(&z.0);
    let shift: usize = if re_f < r_thresh as f64 {
        ((r_thresh as f64) - re_f).ceil().max(0.0) as usize
    } else {
        0
    };
    let w = (&z.0 + dp(shift as i64, p), z.1.clone());
    let mut s = stirling_loggamma(&w, p, lim, cancel)?;
    for j in 0..shift {
        if j % 32 == 0 {
            check_cancel(cancel)?;
        }
        let zj = (&z.0 + dp(j as i64, p), z.1.clone());
        let Some(lj) = clog(&zj, p) else {
            return Err(invalid("loggamma pole"));
        };
        s = csub(&s, &lj);
    }
    if is_real_cx(z) && !is_neg(&z.0) {
        s.1 = D::ZERO;
    }
    Ok(s)
}

/// Principal analytic continuation of `gammaln(z)` (matching `mpmath.loggamma`).
/// Returns `Ok(None)` at poles (`z = 0, -1, -2, ...`).
fn fbig_loggamma(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if cx_is_nonpos_int(z).is_some() {
        return Ok(None);
    }
    let half = D::from_parts(IBig::from(5), -1).with_precision(p).value();
    if z.0 >= half {
        return loggamma_right(z, p, lim, cancel).map(Some);
    }
    // Real negative non-integer: exact branch Im = -n*pi, Re = ln(pi/sin(pi*f)) - loggamma(1 - x).
    if is_real_cx(z) {
        let fl = z.0.clone().floor();
        let n_big = -fl.to_int().value(); // n = -floor(x) >= 1
        let f = &z.0 - &fl; // f in (0, 1)
        let pi = D::pi(p);
        let (sf, _) = sin_cos_real(&(&pi * &f), p);
        let one_m_x = (dp(1, p) - &z.0, D::ZERO);
        let lg1 = loggamma_right(&one_m_x, p, lim, cancel)?;
        let re = (&pi / sf).ln() - &lg1.0;
        let im = -D::from_parts(n_big, 0).with_precision(p).value() * pi;
        return Ok(Some((re, im)));
    }
    // Complex z with Re(z) < 0.5: conjugate symmetry if Im(z) < 0.
    if is_neg(&z.1) {
        let zc = (z.0.clone(), -z.1.clone());
        let Some(r) = fbig_loggamma(&zc, p, lim, cancel)? else {
            return Ok(None);
        };
        return Ok(Some((r.0, -r.1)));
    }
    // Complex z with Re(z) < 0.5 and Im(z) > 0:
    // ln(Gamma(z)) = ln(pi) - ln(sin(pi*z)) - ln(Gamma(1 - z))
    // where ln(sin(pi*z)) = -ln(2) + i*pi*(1/2 - z) + ln(1 - exp(2*i*pi*w)), w = (z.0 - floor(z.0)) + i*z.1
    let pi = D::pi(p);
    let fl = z.0.clone().floor();
    let zr = &z.0 - &fl;
    let two_pi = &pi * dp(2, p);
    // 2*i*pi*(zr + i*z.1) = (-2*pi*z.1, 2*pi*zr)
    let exp_arg = (-&two_pi * &z.1, two_pi * zr);
    let e2 = if to_f64(&exp_arg.0) < -((p as f64) * std::f64::consts::LN_10 + 20.0) {
        (D::ZERO, D::ZERO)
    } else {
        cexp(&exp_arg, p, lim)?
    };
    let one_m_e2 = csub(&cx_real(dp(1, p)), &e2);
    let Some(ln_1me2) = clog(&one_m_e2, p) else {
        return Ok(None);
    };
    let ln2 = dp(2, p).ln();
    let half_m_z = csub(&cx_real(half), z);
    // i*pi*(1/2 - z) = (-pi * half_m_z.1, pi * half_m_z.0)
    let ipi_term = (-&pi * &half_m_z.1, &pi * &half_m_z.0);
    let lnsin = cadd(&cadd(&cx_real(-ln2), &ipi_term), &ln_1me2);
    let one_m_z = csub(&cx_real(dp(1, p)), z);
    let lg1 = loggamma_right(&one_m_z, p, lim, cancel)?;
    let res = csub(&csub(&cx_real(pi.ln()), &lnsin), &lg1);
    Ok(Some(res))
}

/// Complex `sin(pi * z)` using integer shift `z = m + w` to preserve precision for large `Re(z)`.
fn sin_pi_cx(z: &Cx, p: usize, lim: &Limits) -> Result<Cx, SymError> {
    let half = D::from_parts(IBig::from(5), -1).with_precision(p).value();
    let m_d = (&z.0 + &half).floor();
    let m_odd = m_d.to_int().value().unsigned_abs() % UBig::from(2u8) == UBig::ONE;
    let w_re = &z.0 - &m_d;
    let pi = D::pi(p);
    let a = &pi * w_re;
    let (sa, ca) = sin_cos_real(&a, p);
    let mut res = if is_zero(&z.1) {
        cx_real(sa)
    } else {
        let b = &pi * &z.1;
        let max_b = lim.max_bits as f64 * std::f64::consts::LN_2;
        if to_f64(&b).abs() > max_b {
            return Err(too_large(lim));
        }
        (sa * b.cosh(), ca * b.sinh())
    };
    if m_odd {
        res = cneg(&res);
    }
    Ok(res)
}

/// `gamma(z)` for real and complex `z`. Returns `Ok(None)` at poles (`z = 0, -1, -2, ...`).
fn fbig_gamma(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if cx_is_nonpos_int(z).is_some() {
        return Ok(None);
    }
    let half = D::from_parts(IBig::from(5), -1).with_precision(p).value();
    if z.0 < half {
        // Reflection: Gamma(z) = pi / (sin(pi*z) * Gamma(1 - z))
        let one_m_z = csub(&cx_real(dp(1, p)), z);
        let Some(g1) = fbig_gamma(&one_m_z, p, lim, cancel)? else {
            return Ok(None);
        };
        let sp = sin_pi_cx(z, p, lim)?;
        let den = cmul(&sp, &g1);
        let Some(mut res) = cdiv(&cx_real(D::pi(p)), &den) else {
            return Ok(None);
        };
        if is_real_cx(z) {
            res.1 = D::ZERO;
        }
        return Ok(Some(res));
    }
    let r_thresh = ((p as f64) * 0.65).ceil() as usize + 10;
    let re_f = to_f64(&z.0);
    let shift: usize = if re_f < r_thresh as f64 {
        ((r_thresh as f64) - re_f).ceil().max(0.0) as usize
    } else {
        0
    };
    let w = (&z.0 + dp(shift as i64, p), z.1.clone());
    let lg_w = stirling_loggamma(&w, p, lim, cancel)?;
    let gw = cexp(&lg_w, p, lim)?;
    if shift == 0 {
        return Ok(Some(if is_real_cx(z) { cx_real(gw.0) } else { gw }));
    }
    let mut prod = cx_real(dp(1, p));
    for j in 0..shift {
        if j % 32 == 0 {
            check_cancel(cancel)?;
        }
        let zj = (&z.0 + dp(j as i64, p), z.1.clone());
        prod = cmul(&prod, &zj);
    }
    let Some(mut res) = cdiv(&gw, &prod) else {
        return Ok(None);
    };
    if is_real_cx(z) {
        res.1 = D::ZERO;
    }
    Ok(Some(res))
}

/// Euler-Mascheroni constant `gamma_E` to `p` decimal digits via Brent-McMillan.
fn euler_gamma_d(p: usize, cancel: Option<&AtomicBool>) -> Result<D, SymError> {
    let n = ((p as f64) * 0.6).ceil() as u64 + 8;
    let n_d = dp(n as i64, p);
    let n2 = &n_d * &n_d;
    let mut a = dp(1, p);
    let mut b = -n_d.ln();
    let mut u = b.clone();
    let mut v = a.clone();
    let target = -(p as isize) - 3;
    let max_k = (n as usize * 8).clamp(1000, 200_000);
    for k in 1..=max_k {
        if k % 64 == 0 {
            check_cancel(cancel)?;
        }
        let kd = dp(k as i64, p);
        let k2 = &kd * &kd;
        a = &a * &n2 / &k2;
        b = &b * &n2 / &k2 + &a / &kd;
        u = &u + &b;
        v = &v + &a;
        let a_small = is_zero(&a) || mag10(&a) - mag10(&v) < target;
        let b_small = is_zero(&b) || mag10(&b) - mag10(&u) < target;
        if a_small && b_small {
            break;
        }
    }
    Ok(u / v)
}

/// Exponential integral `E_1(z) = Gamma(0, z)` for small/moderate `|z|`.
fn fbig_e1_series(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    let _ = lim;
    let az = cx_mag_approx(z);
    let extra = (az / std::f64::consts::LN_10).ceil() as usize + 15;
    let pw = p + extra;
    let zp = cx_with_prec(z, pw);
    let Some(ln_z) = clog(&zp, pw) else {
        return Ok(None);
    };
    let eg = euler_gamma_d(pw, cancel)?;
    let neg_z = cneg(&zp);
    let mut term = neg_z.clone(); // (-z)^1 / 1!
    let mut sum = term.clone();
    let target = -(pw as isize) - 2;
    let max_k = (pw * 16 + az as usize * 8).clamp(2000, 200_000);
    for k in 2..=max_k {
        if k % 64 == 0 {
            check_cancel(cancel)?;
        }
        let kd = dp(k as i64, pw);
        term = cmul(&term, &neg_z);
        term = (&term.0 / &kd, &term.1 / &kd);
        let contrib = (&term.0 / &kd, &term.1 / &kd);
        let te = cx_mag_exp10(&contrib);
        let se = cx_mag_exp10(&sum).max(0);
        sum = cadd(&sum, &contrib);
        if cx_is_zero(&contrib) || te - se < target {
            break;
        }
    }
    let mut res = csub(&csub(&cx_real(-eg), &ln_z), &sum);
    if is_real_cx(z) && !is_neg(&z.0) {
        res.1 = D::ZERO;
    }
    Ok(Some(cx_with_prec(&res, p)))
}

/// Upper incomplete gamma `igamma(a, z)` for real & complex `(a, z)`.
fn fbig_igamma(
    a: &Cx,
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if cx_is_zero(z) {
        return fbig_gamma(a, p, lim, cancel);
    }
    let az = cx_mag_approx(z);
    let aa = cx_mag_approx(a);
    let rz = to_f64(&z.0);
    let iz = to_f64(&z.1);
    let both_real_pos_z = is_real_cx(a) && is_real_cx(z) && !is_neg(&z.0);

    // Continued fraction region: |z| > max(|a| + 1, 2) and away from negative real cut.
    let use_cf = az > (aa + 1.0).max(2.0) && (rz > 0.0 || iz.abs() > 0.5 * az);
    if use_cf {
        let pw = p + 12;
        let ap = cx_with_prec(a, pw);
        let zp = cx_with_prec(z, pw);
        let one = dp(1, pw);
        let tiny_d = D::from_parts(IBig::ONE, -((pw + 20) as isize))
            .with_precision(pw)
            .value();
        let tiny = cx_real(tiny_d.clone());
        let is_tiny = |v: &Cx| cx_is_zero(v) || cx_mag_exp10(v) < -((pw + 18) as isize);

        // Even-contracted Legendre CF:
        // Gamma(a, z) = z^a * exp(-z) / (b0 + a1/(b1 + a2/(b2 + ...)))
        // b0 = z + 1 - a, a_k = -k*(k - a), b_k = z + 2k + 1 - a
        let b0 = csub(&cadd(&zp, &cx_real(one.clone())), &ap);
        let mut f = if is_tiny(&b0) { tiny.clone() } else { b0 };
        let mut c = f.clone();
        let mut d = (D::ZERO, D::ZERO);
        let target = -(pw as isize) - 2;
        let max_k = (pw * 32).clamp(4000, 200_000);

        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            let kd = dp(k as i64, pw);
            let k_m_a = csub(&cx_real(kd.clone()), &ap);
            let ak = (-&kd * &k_m_a.0, -&kd * &k_m_a.1);
            let bk = csub(&cadd(&zp, &cx_real(dp(2 * k as i64 + 1, pw))), &ap);

            d = cadd(&bk, &cmul(&ak, &d));
            if is_tiny(&d) {
                d = tiny.clone();
            }
            c = cadd(&bk, &cdiv(&ak, &c).unwrap_or_else(|| cx_real(D::ZERO)));
            if is_tiny(&c) {
                c = tiny.clone();
            }
            d = cdiv(&cx_real(one.clone()), &d).unwrap_or_else(|| tiny.clone());
            let delta = cmul(&c, &d);
            f = cmul(&f, &delta);

            let diff = csub(&delta, &cx_real(one.clone()));
            if cx_is_zero(&diff) || cx_mag_exp10(&diff) < target {
                break;
            }
        }
        let Some(ln_z) = clog(&zp, pw) else {
            return Ok(None);
        };
        let pre = cexp(&csub(&cmul(&ap, &ln_z), &zp), pw, lim)?;
        let Some(mut res) = cdiv(&pre, &f) else {
            return Ok(None);
        };
        if both_real_pos_z {
            res.1 = D::ZERO;
        }
        return Ok(Some(cx_with_prec(&res, p)));
    }

    // Series region:
    // Case 1: a is a nonpositive integer -n (n >= 0).
    if let Some(n) = cx_is_nonpos_int(a) {
        if n > 500 {
            return Err(too_large(lim));
        }
        let pw = p + (n as usize / 2) + 15;
        let zp = cx_with_prec(z, pw);
        let Some(mut cur) = fbig_e1_series(&zp, pw, lim, cancel)? else {
            return Ok(None);
        };
        if n > 0 {
            let ez = cexp(&cneg(&zp), pw, lim)?;
            let Some(inv_z) = cdiv(&cx_real(dp(1, pw)), &zp) else {
                return Ok(None);
            };
            let mut z_pow = inv_z.clone(); // z^(-1)
            for j in 1..=n {
                if j % 32 == 0 {
                    check_cancel(cancel)?;
                }
                // Gamma(-j, z) = (Gamma(1 - j, z) - z^(-j)*exp(-z)) / (-j)
                let num = csub(&cur, &cmul(&z_pow, &ez));
                let neg_j = dp(-(j as i64), pw);
                cur = (&num.0 / &neg_j, &num.1 / &neg_j);
                if j < n {
                    z_pow = cmul(&z_pow, &inv_z);
                }
            }
        }
        if both_real_pos_z {
            cur.1 = D::ZERO;
        }
        return Ok(Some(cx_with_prec(&cur, p)));
    }

    // Case 2: general a (not a nonpositive integer): Gamma(a, z) = Gamma(a) - gamma(a, z).
    // Use extra digits for cancellation when Re(z) < 0 or near negative integers.
    let extra = (az / std::f64::consts::LN_10).ceil() as usize + 20;
    let pw = p + extra;
    let ap = cx_with_prec(a, pw);
    let zp = cx_with_prec(z, pw);
    let Some(ga) = fbig_gamma(&ap, pw, lim, cancel)? else {
        return Ok(None);
    };
    let Some(ln_z) = clog(&zp, pw) else {
        return Ok(None);
    };

    let lower = if rz >= 0.0 && to_f64(&a.0) > 0.0 {
        // Positive-term Kummer form: gamma(a, z) = z^a * exp(-z) * sum_{k>=0} z^k / (a*(a+1)*...*(a+k))
        let Some(mut term) = cdiv(&cx_real(dp(1, pw)), &ap) else {
            return Ok(None);
        };
        let mut sum = term.clone();
        let target = -(pw as isize) - 2;
        let max_k = (pw * 16 + az as usize * 8).clamp(2000, 200_000);
        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            let apk = cadd(&ap, &cx_real(dp(k as i64, pw)));
            let Some(next) = cdiv(&cmul(&term, &zp), &apk) else {
                return Ok(None);
            };
            term = next;
            let te = cx_mag_exp10(&term);
            let se = cx_mag_exp10(&sum).max(0);
            sum = cadd(&sum, &term);
            if cx_is_zero(&term) || te - se < target {
                break;
            }
        }
        let pre = cexp(&csub(&cmul(&ap, &ln_z), &zp), pw, lim)?;
        cmul(&pre, &sum)
    } else {
        // Direct power series: gamma(a, z) = z^a * sum_{k>=0} (-z)^k / (k! * (a + k))
        let neg_z = cneg(&zp);
        let mut z_pow = cx_real(dp(1, pw)); // (-z)^k / k!
        let Some(mut sum) = cdiv(&z_pow, &ap) else {
            return Ok(None);
        };
        let target = -(pw as isize) - 2;
        let max_k = (pw * 16 + az as usize * 8).clamp(2000, 200_000);
        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            let kd = dp(k as i64, pw);
            z_pow = cmul(&z_pow, &neg_z);
            z_pow = (&z_pow.0 / &kd, &z_pow.1 / &kd);
            let apk = cadd(&ap, &cx_real(kd));
            let Some(term) = cdiv(&z_pow, &apk) else {
                return Ok(None);
            };
            let te = cx_mag_exp10(&term);
            let se = cx_mag_exp10(&sum).max(0);
            sum = cadd(&sum, &term);
            if cx_is_zero(&term) || te - se < target {
                break;
            }
        }
        let za = cexp(&cmul(&ap, &ln_z), pw, lim)?;
        cmul(&za, &sum)
    };

    let mut res = csub(&ga, &lower);
    if both_real_pos_z {
        res.1 = D::ZERO;
    }
    Ok(Some(cx_with_prec(&res, p)))
}

/// `pochhammer(x, n)` numeric kernel. Returns `Ok(None)` at poles.
fn fbig_pochhammer(
    x: &Cx,
    n: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if let Some(k) = cx_small_int(n, 200) {
        let pw = p + 10;
        let xp = cx_with_prec(x, pw);
        if k == 0 {
            return Ok(Some(cx_real(dp(1, p))));
        }
        if k > 0 {
            let mut acc = cx_real(dp(1, pw));
            for j in 0..k {
                if j % 32 == 0 {
                    check_cancel(cancel)?;
                }
                acc = cmul(&acc, &cadd(&xp, &cx_real(dp(j, pw))));
            }
            if is_real_cx(x) {
                acc.1 = D::ZERO;
            }
            return Ok(Some(cx_with_prec(&acc, p)));
        }
        let m = k.unsigned_abs();
        let mut acc = cx_real(dp(1, pw));
        for j in 1..=m {
            if j % 32 == 0 {
                check_cancel(cancel)?;
            }
            acc = cmul(&acc, &csub(&xp, &cx_real(dp(j as i64, pw))));
        }
        let Some(mut res) = cdiv(&cx_real(dp(1, pw)), &acc) else {
            return Ok(None);
        };
        if is_real_cx(x) {
            res.1 = D::ZERO;
        }
        return Ok(Some(cx_with_prec(&res, p)));
    }
    let xpn = cadd(x, n);
    let x_int = cx_int_ibig(x);
    let s_int = cx_int_ibig(&xpn);
    let x_pole = x_int.as_ref().is_some_and(|v| *v <= IBig::ZERO);
    let s_pole = s_int.as_ref().is_some_and(|v| *v <= IBig::ZERO);
    if x_pole && !s_pole {
        return Ok(Some(cx_real(D::ZERO)));
    }
    if s_pole && !x_pole {
        return Ok(None);
    }
    if let (Some(xi), Some(si)) = (x_int, s_int)
        && xi <= IBig::ZERO
        && si <= IBig::ZERO
    {
        // Removable pole cancellation: (-a)_{a - b} = (-1)^(a - b) * Gamma(a + 1) / Gamma(b + 1).
        let odd = (&si - &xi) % 2 != 0;
        let extra = (mag10(&x.0).max(mag10(&xpn.0)).max(0) as usize)
            .min(64)
            .saturating_add(16);
        let pw = p + extra;
        let one = cx_real(dp(1, pw));
        let ap1 = csub(&one, &cx_with_prec(x, pw));
        let bp1 = csub(&one, &cx_with_prec(&xpn, pw));
        let Some(lg_a) = fbig_loggamma(&ap1, pw, lim, cancel)? else {
            return Ok(None);
        };
        let Some(lg_b) = fbig_loggamma(&bp1, pw, lim, cancel)? else {
            return Ok(None);
        };
        let mut res = cexp(&csub(&lg_a, &lg_b), pw, lim)?;
        if odd {
            res.0 = -res.0;
        }
        res.1 = D::ZERO;
        return Ok(Some(cx_with_prec(&res, p)));
    }
    let pw = p + 12;
    let xp = cx_with_prec(x, pw);
    let xpn_p = cx_with_prec(&xpn, pw);
    let Some(lg1) = fbig_loggamma(&xpn_p, pw, lim, cancel)? else {
        return Ok(None);
    };
    let Some(lg0) = fbig_loggamma(&xp, pw, lim, cancel)? else {
        return Ok(None);
    };
    let mut res = cexp(&csub(&lg1, &lg0), pw, lim)?;
    if is_real_cx(x) && is_real_cx(n) {
        res.1 = D::ZERO;
    }
    Ok(Some(cx_with_prec(&res, p)))
}

/// `beta(x, y)` numeric kernel. Returns `Ok(None)` at poles.
fn fbig_beta(
    x: &Cx,
    y: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    let xpy = cadd(x, y);
    let x_int = cx_int_ibig(x);
    let y_int = cx_int_ibig(y);
    let s_int = cx_int_ibig(&xpy);
    let xp = x_int.as_ref().is_some_and(|v| *v <= IBig::ZERO);
    let yp = y_int.as_ref().is_some_and(|v| *v <= IBig::ZERO);
    let sp = s_int.as_ref().is_some_and(|v| *v <= IBig::ZERO);
    if (xp && yp) || ((xp || yp) && !sp) {
        return Ok(None);
    }
    if !xp && !yp && sp {
        return Ok(Some(cx_real(D::ZERO)));
    }
    if (xp ^ yp) && sp {
        // Removable pole cancellation: B(-a, m) = (-1)^m * (m-1)! * (a-m)! / a! for positive
        // integer m = a - b <= a (continuation with the positive-integer argument fixed).
        let (neg_arg, pos_arg, pos_int) = if xp {
            (x, y, y_int.as_ref())
        } else {
            (y, x, x_int.as_ref())
        };
        if let Some(m_ibig) = pos_int
            && *m_ibig > IBig::ZERO
        {
            if let Ok(m) = u64::try_from(m_ibig)
                && m <= 200
            {
                let pw = p + 12;
                let neg_w = cx_with_prec(neg_arg, pw);
                let mut num = dp(1, pw);
                let mut den = cx_real(dp(1, pw));
                for j in 0..m {
                    if j.is_multiple_of(32) {
                        check_cancel(cancel)?;
                    }
                    if j >= 1 {
                        num = &num * &dp(j as i64, pw);
                    }
                    den = cmul(&den, &cadd(&neg_w, &cx_real(dp(j as i64, pw))));
                }
                let Some(mut res) = cdiv(&cx_real(num), &den) else {
                    return Ok(None);
                };
                res.1 = D::ZERO;
                return Ok(Some(cx_with_prec(&res, p)));
            }
            let odd = m_ibig % 2 != 0;
            let extra = (mag10(&neg_arg.0).max(mag10(&pos_arg.0)).max(0) as usize)
                .min(64)
                .saturating_add(16);
            let pw = p + extra;
            let one = cx_real(dp(1, pw));
            let pos_w = cx_with_prec(pos_arg, pw);
            let one_m_neg = csub(&one, &cx_with_prec(neg_arg, pw));
            let one_m_sum = csub(&one, &cx_with_prec(&xpy, pw));
            let Some(lg_m) = fbig_loggamma(&pos_w, pw, lim, cancel)? else {
                return Ok(None);
            };
            let Some(lg_b) = fbig_loggamma(&one_m_sum, pw, lim, cancel)? else {
                return Ok(None);
            };
            let Some(lg_a) = fbig_loggamma(&one_m_neg, pw, lim, cancel)? else {
                return Ok(None);
            };
            let mut res = cexp(&csub(&cadd(&lg_m, &lg_b), &lg_a), pw, lim)?;
            if odd {
                res.0 = -res.0;
            }
            res.1 = D::ZERO;
            return Ok(Some(cx_with_prec(&res, p)));
        }
    }
    let pw = p + 12;
    let x_w = cx_with_prec(x, pw);
    let y_w = cx_with_prec(y, pw);
    let s_w = cadd(&x_w, &y_w);
    let Some(lgx) = fbig_loggamma(&x_w, pw, lim, cancel)? else {
        return Ok(None);
    };
    let Some(lgy) = fbig_loggamma(&y_w, pw, lim, cancel)? else {
        return Ok(None);
    };
    let Some(lgs) = fbig_loggamma(&s_w, pw, lim, cancel)? else {
        return Ok(None);
    };
    let mut res = cexp(&csub(&cadd(&lgx, &lgy), &lgs), pw, lim)?;
    if is_real_cx(x) && is_real_cx(y) {
        res.1 = D::ZERO;
    }
    Ok(Some(cx_with_prec(&res, p)))
}

/// Laplace even-contracted continued fraction for `erfc(z)` with `Re(z) > 0`.
fn fbig_erfc_cf(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    let pw = p + 12;
    let zp = cx_with_prec(z, pw);
    let z2 = cmul(&zp, &zp);
    let one = dp(1, pw);
    let half = D::from_parts(IBig::from(5), -1).with_precision(pw).value();
    let tiny_d = D::from_parts(IBig::ONE, -((pw + 20) as isize))
        .with_precision(pw)
        .value();
    let tiny = cx_real(tiny_d);
    let is_tiny = |v: &Cx| cx_is_zero(v) || cx_mag_exp10(v) < -((pw + 18) as isize);

    let b0 = cadd(&z2, &cx_real(half.clone()));
    let mut f = if is_tiny(&b0) { tiny.clone() } else { b0 };
    let mut c = f.clone();
    let mut d = (D::ZERO, D::ZERO);
    let target = -(pw as isize) - 2;
    let max_k = (pw * 32).clamp(4000, 200_000);

    for k in 1..=max_k {
        if k % 64 == 0 {
            check_cancel(cancel)?;
        }
        let kd = dp(k as i64, pw);
        let ak = cx_real(-&kd * (&kd - &half));
        let bk = cadd(&z2, &cx_real(dp(2 * k as i64, pw) + &half));

        d = cadd(&bk, &cmul(&ak, &d));
        if is_tiny(&d) {
            d = tiny.clone();
        }
        c = cadd(&bk, &cdiv(&ak, &c).unwrap_or_else(|| cx_real(D::ZERO)));
        if is_tiny(&c) {
            c = tiny.clone();
        }
        d = cdiv(&cx_real(one.clone()), &d).unwrap_or_else(|| tiny.clone());
        let delta = cmul(&c, &d);
        f = cmul(&f, &delta);

        let diff = csub(&delta, &cx_real(one.clone()));
        if cx_is_zero(&diff) || cx_mag_exp10(&diff) < target {
            break;
        }
    }
    let ez2 = cexp(&cneg(&z2), pw, lim)?;
    let spi = D::pi(pw).sqrt();
    let num = cmul(&zp, &ez2);
    let den = (&spi * &f.0, spi * &f.1);
    let mut res = cdiv(&num, &den).unwrap_or_else(|| cx_real(D::ZERO));
    if is_real_cx(z) {
        res.1 = D::ZERO;
    }
    Ok(cx_with_prec(&res, p))
}

/// Kummer series for `erf(z)`: `(2*z*exp(-z^2)/sqrt(pi)) * sum_{k>=0} (2*z^2)^k / (2k + 1)!!`.
/// All terms are positive when `z` is real (zero cancellation!).
fn fbig_erf_series(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    let az = cx_mag_approx(z);
    let extra = ((az * az) / std::f64::consts::LN_10).ceil() as usize + 12;
    let pw = p + extra;
    let zp = cx_with_prec(z, pw);
    let z2 = cmul(&zp, &zp);
    let two_z2 = (&dp(2, pw) * &z2.0, &dp(2, pw) * &z2.1);

    let mut term = cx_real(dp(1, pw));
    let mut sum = term.clone();
    let target = -(pw as isize) - 2;
    let max_k = (pw * 16 + (az * az) as usize * 8).clamp(2000, 200_000);

    for k in 1..=max_k {
        if k % 64 == 0 {
            check_cancel(cancel)?;
        }
        let den = dp(2 * k as i64 + 1, pw);
        term = cmul(&term, &two_z2);
        term = (&term.0 / &den, &term.1 / &den);
        let te = cx_mag_exp10(&term);
        let se = cx_mag_exp10(&sum).max(0);
        sum = cadd(&sum, &term);
        if cx_is_zero(&term) || te - se < target {
            break;
        }
    }
    let ez2 = cexp(&cneg(&z2), pw, lim)?;
    let two_over_spi = dp(2, pw) / D::pi(pw).sqrt();
    let pre = cmul(&(&two_over_spi * &zp.0, two_over_spi * &zp.1), &ez2);
    let mut res = cmul(&pre, &sum);
    if is_real_cx(z) {
        res.1 = D::ZERO;
    }
    Ok(cx_with_prec(&res, p))
}

/// `erf(z)` and `erfc(z)` for real and complex `z` without cancellation.
fn fbig_erf_erfc(
    z: &Cx,
    want_erfc: bool,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    if cx_is_zero(z) {
        return Ok(cx_real(if want_erfc { dp(1, p) } else { D::ZERO }));
    }
    let rx = to_f64(&z.0);
    let ry = to_f64(&z.1);
    let one = cx_real(dp(1, p));
    let two = cx_real(dp(2, p));

    // Large positive Re(z) with Re(z) >= |Im(z)|: Laplace CF directly for erfc(z).
    if rx >= 3.5 && rx >= ry.abs() {
        let ec = fbig_erfc_cf(z, p, lim, cancel)?;
        return Ok(if want_erfc { ec } else { csub(&one, &ec) });
    }
    // Large negative Re(z) with -Re(z) >= |Im(z)|: symmetry erfc(z) = 2 - erfc(-z), erf(z) = erfc(-z) - 1.
    if rx <= -3.5 && -rx >= ry.abs() {
        let ec_neg = fbig_erfc_cf(&cneg(z), p, lim, cancel)?;
        return Ok(if want_erfc {
            csub(&two, &ec_neg)
        } else {
            csub(&ec_neg, &one)
        });
    }
    // Pure imaginary z = i*y: erf(i*y) = i*erfi(y)
    if is_zero(&z.0) {
        let ey = fbig_erfi_real(&z.1, p, lim, cancel)?;
        let ef = (D::ZERO, ey);
        return Ok(if want_erfc { csub(&one, &ef) } else { ef });
    }
    // Moderate |z| (or |Im(z)| > |Re(z)|): Kummer series with extra digits when computing erfc.
    let extra = if want_erfc && rx > 0.0 {
        ((rx * rx) / std::f64::consts::LN_10).ceil() as usize + 6
    } else {
        4
    };
    let ef = fbig_erf_series(z, p + extra, lim, cancel)?;
    let mut res = if want_erfc {
        csub(&cx_real(dp(1, p + extra)), &ef)
    } else {
        ef
    };
    if is_real_cx(z) {
        res.1 = D::ZERO;
    }
    Ok(cx_with_prec(&res, p))
}

/// Real `erfi(x)`: all-positive Maclaurin series for moderate `|x|`, asymptotic for huge `|x|`.
fn fbig_erfi_real(
    x: &D,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<D, SymError> {
    if is_zero(x) {
        return Ok(D::ZERO);
    }
    let neg = is_neg(x);
    let ax = x.clone().abs().with_precision(p + 8).value();
    let xf = to_f64(&ax);
    let x2_thresh = (p as f64) * std::f64::consts::LN_10 + 12.0;

    let res = if xf * xf > x2_thresh {
        // Asymptotic: erfi(x) ~ exp(x^2)/(sqrt(pi)*x) * sum_{k>=0} (2k - 1)!! / (2*x^2)^k
        let pw = p + 10;
        let axp = ax.with_precision(pw).value();
        let x2 = &axp * &axp;
        let two_x2 = &x2 * dp(2, pw);
        let mut term = dp(1, pw);
        let mut sum = term.clone();
        let target = -(pw as isize) - 2;
        let max_k = (pw * 8).clamp(500, 50_000);
        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            let next = &term * dp(2 * k as i64 - 1, pw) / &two_x2;
            if next >= term {
                break;
            }
            term = next;
            sum = &sum + &term;
            if is_zero(&term) || mag10(&term) - mag10(&sum) < target {
                break;
            }
        }
        let ex2 = exp_real(&x2, pw, lim)?;
        let spi = D::pi(pw).sqrt();
        ex2 * sum / (spi * axp)
    } else {
        // Maclaurin: erfi(x) = (2/sqrt(pi)) * sum_{k>=0} x^(2k+1) / (k! * (2k+1)) (all positive!)
        let pw = p + 10;
        let axp = ax.with_precision(pw).value();
        let x2 = &axp * &axp;
        let mut xp = axp; // x^(2k+1) / k!
        let mut sum = xp.clone();
        let target = -(pw as isize) - 2;
        let max_k = (pw * 16 + (xf * xf) as usize * 8).clamp(2000, 200_000);
        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            xp = &xp * &x2 / dp(k as i64, pw);
            let term = &xp / dp(2 * k as i64 + 1, pw);
            let te = if is_zero(&term) {
                isize::MIN / 2
            } else {
                mag10(&term)
            };
            let se = mag10(&sum);
            sum = &sum + &term;
            if is_zero(&term) || te - se < target {
                break;
            }
        }
        dp(2, pw) / D::pi(pw).sqrt() * sum
    };
    let out = res.with_precision(p).value();
    Ok(if neg { -out } else { out })
}

/// `erfi(z)` for real and complex `z`.
fn fbig_erfi(z: &Cx, p: usize, lim: &Limits, cancel: Option<&AtomicBool>) -> Result<Cx, SymError> {
    if is_real_cx(z) {
        return Ok(cx_real(fbig_erfi_real(&z.0, p, lim, cancel)?));
    }
    // erfi(z) = -i * erf(i*z), where i*z = (-z.1, z.0)
    let iz = (-z.1.clone(), z.0.clone());
    let e = fbig_erf_erfc(&iz, false, p, lim, cancel)?;
    // -i * (a + b*i) = b - a*i
    Ok((e.1, -e.0))
}

/// Real `dawson(x)`: all-positive `sqrt(pi)/2 * exp(-x^2) * erfi(x)` for moderate `|x|`,
/// asymptotic `1/(2x) * sum (2k-1)!! / (2x^2)^k` for large `|x|`.
fn fbig_dawson_real(
    x: &D,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<D, SymError> {
    if is_zero(x) {
        return Ok(D::ZERO);
    }
    let neg = is_neg(x);
    let ax = x.clone().abs().with_precision(p + 10).value();
    let xf = to_f64(&ax);
    let x2_thresh = (p as f64) * std::f64::consts::LN_10 + 12.0;

    let res = if xf * xf > x2_thresh {
        let pw = p + 10;
        let axp = ax.with_precision(pw).value();
        let two_x2 = &axp * &axp * dp(2, pw);
        let mut term = dp(1, pw);
        let mut sum = term.clone();
        let target = -(pw as isize) - 2;
        let max_k = (pw * 8).clamp(500, 50_000);
        for k in 1..=max_k {
            if k % 64 == 0 {
                check_cancel(cancel)?;
            }
            let next = &term * dp(2 * k as i64 - 1, pw) / &two_x2;
            if next >= term {
                break;
            }
            term = next;
            sum = &sum + &term;
            if is_zero(&term) || mag10(&term) - mag10(&sum) < target {
                break;
            }
        }
        sum / (dp(2, pw) * axp)
    } else {
        let pw = p + 10;
        let axp = ax.with_precision(pw).value();
        let erfi_x = fbig_erfi_real(&axp, pw, lim, cancel)?;
        let emx2 = exp_real(&(-&axp * &axp), pw, lim)?;
        let spi_2 = D::pi(pw).sqrt() / dp(2, pw);
        spi_2 * emx2 * erfi_x
    };
    let out = res.with_precision(p).value();
    Ok(if neg { -out } else { out })
}

/// `dawson(z)` for real and complex `z`.
fn fbig_dawson(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Cx, SymError> {
    if is_real_cx(z) {
        return Ok(cx_real(fbig_dawson_real(&z.0, p, lim, cancel)?));
    }
    let pw = p + 12;
    let zp = cx_with_prec(z, pw);
    let erfi_z = fbig_erfi(&zp, pw, lim, cancel)?;
    let emz2 = cexp(&cneg(&cmul(&zp, &zp)), pw, lim)?;
    let spi_2 = D::pi(pw).sqrt() / dp(2, pw);
    let prod = cmul(&emz2, &erfi_z);
    Ok(cx_with_prec(&(&spi_2 * &prod.0, spi_2 * &prod.1), p))
}

/// Initial guess for `erfinv(y)` with `y in (0, 1)` or `erfcinv(q)` with `q in (0, 1)`.
fn erfinv_initial_guess(y: &D, is_erfc: bool, p: usize) -> D {
    let pi = std::f64::consts::PI;
    if is_erfc {
        // Asymptotic for small q: erfc(x) ~ exp(-x^2)/(sqrt(pi)*x) => x ~ sqrt(u - 0.5*ln(u)), u = -ln(q*sqrt(pi))
        let q_f = to_f64(y);
        if q_f < 0.25 {
            let p_init = p.clamp(16, 30);
            let qp = y.clone().with_precision(p_init).value();
            let u = -(qp * D::pi(p_init).sqrt()).ln();
            let u_f = to_f64(&u);
            if u_f > 2.5 {
                let half = D::from_parts(IBig::from(5), -1)
                    .with_precision(p_init)
                    .value();
                let x0 = (&u - &half * u.ln()).sqrt();
                return x0.with_precision(p).value();
            }
        }
        let yf = (1.0 - q_f).clamp(1e-15, 1.0 - 1e-15);
        let a = 0.147;
        let l = (1.0 - yf * yf).ln();
        let t = 2.0 / (pi * a) + 0.5 * l;
        let x0 = ((t * t - l / a).sqrt() - t).max(1e-15).sqrt();
        let r = crate::convert::exact_rational(x0).unwrap_or(RBig::ONE);
        return to_d(&r, p);
    }
    let yf = to_f64(y).clamp(1e-15, 1.0 - 1e-15);
    let a = 0.147;
    let l = (1.0 - yf * yf).ln();
    let t = 2.0 / (pi * a) + 0.5 * l;
    let x0 = ((t * t - l / a).sqrt() - t).max(1e-15).sqrt();
    let r = crate::convert::exact_rational(x0).unwrap_or(RBig::ONE);
    to_d(&r, p)
}

/// Solve `erf(x) = target` (`use_erfc == false`, `target in (0, 1)`) or
/// `erfc(x) = target` (`use_erfc == true`, `target in (0, 1)`) via Halley's method.
fn halley_erfinv_pos(
    target: &D,
    use_erfc: bool,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<D, SymError> {
    let pw = p + 12;
    let mut x = erfinv_initial_guess(target, use_erfc, 20);
    // Start at moderate working precision and triple each step (Halley is cubically convergent).
    let mut cur_p = 20usize.min(pw);
    for iter in 0..64 {
        check_cancel(cancel)?;
        let eval_p = cur_p.min(pw);
        let xp = x.clone().with_precision(eval_p).value();
        let tp = target.clone().with_precision(eval_p).value();
        let fv = fbig_erf_erfc(&cx_real(xp.clone()), use_erfc, eval_p, lim, cancel)?.0;
        // f(x) = erf(x) - y  OR  f(x) = q - erfc(x)  =>  f'(x) = +2/sqrt(pi) * exp(-x^2) > 0
        let diff = if use_erfc { &tp - &fv } else { &fv - &tp };
        let spi_over_2 = D::pi(eval_p).sqrt() / dp(2, eval_p);
        let ex2 = exp_real(&(&xp * &xp), eval_p, lim)?;
        let u = &diff * spi_over_2 * ex2;
        let denom = dp(1, eval_p) + &xp * &u;
        let step = &u / denom;
        x = &xp - &step;
        if is_neg(&x) {
            x = dp(1, eval_p) / dp(10, eval_p);
        }
        let converged =
            is_zero(&step) || mag10(&step) - mag10(&x).max(0) < -((eval_p as isize) - 4);
        if eval_p >= pw
            && (converged || iter >= 12 && mag10(&step) - mag10(&x).max(0) < -(p as isize) - 2)
        {
            break;
        }
        if cur_p < pw {
            cur_p = (cur_p * 3).min(pw);
        }
    }
    Ok(x.with_precision(p).value())
}

/// Real `erfinv(y)` for `y in (-1, 1)`. Returns `Ok(None)` if outside `(-1, 1)` or complex.
fn fbig_erfinv(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if !is_real_cx(z) {
        return Ok(None);
    }
    if is_zero(&z.0) {
        return Ok(Some(cx_real(D::ZERO)));
    }
    let one = dp(1, p + 8);
    let ax = z.0.clone().abs();
    if ax >= one {
        return Ok(None);
    }
    let neg = is_neg(&z.0);
    let half = D::from_parts(IBig::from(5), -1)
        .with_precision(p + 8)
        .value();
    let x = if ax > half {
        // Near 1: solve erfc(x) = 1 - |y| to avoid losing precision.
        let q = &dp(1, z.0.precision().max(p + 12)) - &ax;
        halley_erfinv_pos(&q, true, p, lim, cancel)?
    } else {
        halley_erfinv_pos(&ax, false, p, lim, cancel)?
    };
    Ok(Some(cx_real(if neg { -x } else { x })))
}

/// Real `erfcinv(y)` for `y in (0, 2)`. Returns `Ok(None)` if outside `(0, 2)` or complex.
fn fbig_erfcinv(
    z: &Cx,
    p: usize,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Cx>, SymError> {
    if !is_real_cx(z) {
        return Ok(None);
    }
    let one = dp(1, p + 8);
    let two = dp(2, p + 8);
    if is_zero(&z.0) || is_neg(&z.0) || z.0 >= two {
        return Ok(None);
    }
    if z.0 == one {
        return Ok(Some(cx_real(D::ZERO)));
    }
    let half = D::from_parts(IBig::from(5), -1)
        .with_precision(p + 8)
        .value();
    let (neg, q) = if z.0 > one {
        (true, &dp(2, z.0.precision().max(p + 12)) - &z.0)
    } else {
        (false, z.0.clone())
    };
    let x = if q > half {
        // q in (0.5, 1): solve erf(x) = 1 - q directly.
        let y = &dp(1, q.precision().max(p + 12)) - &q;
        halley_erfinv_pos(&y, false, p, lim, cancel)?
    } else {
        halley_erfinv_pos(&q, true, p, lim, cancel)?
    };
    Ok(Some(cx_real(if neg { -x } else { x })))
}

// ============================================================================
// Public bridges for float.rs (`vpa`) and convert.rs (`double`)
// ============================================================================

/// Evaluate a 1-argument special function at `vpa` precision `d`, returning an `Expr`
/// (which may be `Expr::num(...)`, `Expr::inf()`, `Expr::neg_inf()`, or `None` to stay symbolic).
pub(crate) fn eval_vpa_1_expr(
    f: &Func,
    n: &Number,
    d: u32,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Expr>, SymError> {
    // Handle exact poles / boundary values first (before rounding into FBig).
    match f {
        Func::Gamma | Func::Gammaln => {
            if is_nonpos_int_number(n) {
                return Ok(Some(Expr::inf()));
            }
        }
        Func::Factorial => {
            if n.is_real() && n.is_integer() && n.is_negative() {
                return Ok(Some(Expr::inf()));
            }
        }
        Func::Erfinv if n.is_real() => {
            if n.is_zero() {
                return Ok(Some(Expr::num(round_number(Number::zero(), d))));
            }
            if n.is_one() {
                return Ok(Some(Expr::inf()));
            }
            if n.is_minus_one() {
                return Ok(Some(Expr::neg_inf()));
            }
        }
        Func::Erfcinv if n.is_real() => {
            if n.is_one() {
                return Ok(Some(Expr::num(round_number(Number::zero(), d))));
            }
            if n.is_zero() {
                return Ok(Some(Expr::inf()));
            }
            if n.re == RBig::from(2) {
                return Ok(Some(Expr::neg_inf()));
            }
        }
        _ => {}
    }

    let p = (d + GUARD) as usize + WORK;
    let extra_near = match f {
        Func::Erfinv => {
            let lz = |t: Number| {
                if t.is_zero() {
                    0
                } else {
                    lead_zeros(&t.re).min(lead_zeros(&t.im))
                }
            };
            lz(n.sub(&Number::one())).max(lz(n.add(&Number::one())))
        }
        Func::Erfcinv => {
            let t = n.sub(&Number::int(2));
            if t.is_zero() {
                0
            } else {
                lead_zeros(&t.re).min(lead_zeros(&t.im))
            }
        }
        _ => 0,
    };
    let z = num_cx(n, p + extra_near);
    let res = match f {
        Func::Gamma => match fbig_gamma(&z, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(Some(Expr::inf())),
        },
        Func::Gammaln => match fbig_loggamma(&z, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(Some(Expr::inf())),
        },
        Func::Factorial => {
            let zp1 = cadd(&z, &cx_real(dp(1, p)));
            match fbig_gamma(&zp1, p, lim, cancel)? {
                Some(v) => v,
                None => return Ok(Some(Expr::inf())),
            }
        }
        Func::Erf => fbig_erf_erfc(&z, false, p, lim, cancel)?,
        Func::Erfc => fbig_erf_erfc(&z, true, p, lim, cancel)?,
        Func::Erfi => fbig_erfi(&z, p, lim, cancel)?,
        Func::Dawson => fbig_dawson(&z, p, lim, cancel)?,
        Func::Erfinv => match fbig_erfinv(&z, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(None),
        },
        Func::Erfcinv => match fbig_erfcinv(&z, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some(Expr::num(cx_to_number(&res, d, lim)?)))
}

/// Evaluate a 2-argument special function at `vpa` precision `d`.
pub(crate) fn eval_vpa_2_expr(
    f: &Func,
    a: &Number,
    b: &Number,
    d: u32,
    lim: &Limits,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Expr>, SymError> {
    let p = (d + GUARD) as usize + WORK;
    let za = num_cx(a, p);
    let zb = num_cx(b, p);
    let res = match f {
        Func::Igamma => match fbig_igamma(&za, &zb, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(Some(Expr::inf())),
        },
        Func::Pochhammer => match fbig_pochhammer(&za, &zb, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(Some(Expr::inf())),
        },
        Func::Beta => match fbig_beta(&za, &zb, p, lim, cancel)? {
            Some(v) => v,
            None => return Ok(Some(Expr::inf())),
        },
        Func::Nchoosek => {
            // nchoosek(n, k) = gamma(n + 1) / (gamma(k + 1) * gamma(n - k + 1))
            let one = cx_real(dp(1, p + 12));
            let np1 = cadd(&cx_with_prec(&za, p + 12), &one);
            let kp1 = cadd(&cx_with_prec(&zb, p + 12), &one);
            let nmkp1 = cadd(
                &csub(&cx_with_prec(&za, p + 12), &cx_with_prec(&zb, p + 12)),
                &one,
            );
            if cx_is_nonpos_int(&kp1).is_some() || cx_is_nonpos_int(&nmkp1).is_some() {
                if cx_is_nonpos_int(&np1).is_none() {
                    return Ok(Some(Expr::num(round_number(Number::zero(), d))));
                }
                return Ok(None);
            }
            let Some(lgn) = fbig_loggamma(&np1, p + 12, lim, cancel)? else {
                return Ok(Some(Expr::inf()));
            };
            let Some(lgk) = fbig_loggamma(&kp1, p + 12, lim, cancel)? else {
                return Ok(Some(Expr::num(round_number(Number::zero(), d))));
            };
            let Some(lgnk) = fbig_loggamma(&nmkp1, p + 12, lim, cancel)? else {
                return Ok(Some(Expr::num(round_number(Number::zero(), d))));
            };
            let mut v = cexp(&csub(&lgn, &cadd(&lgk, &lgnk)), p + 12, lim)?;
            if is_real_cx(&za) && is_real_cx(&zb) {
                v.1 = D::ZERO;
            }
            cx_with_prec(&v, p)
        }
        _ => return Ok(None),
    };
    Ok(Some(Expr::num(cx_to_number(&res, d, lim)?)))
}

// ============================================================================
// `double` (f64 / complex f64) bridges for convert.rs
// ============================================================================

const F64_PREC: usize = 24;

fn f64_to_cx(c: (f64, f64)) -> Option<Cx> {
    let re = crate::convert::exact_rational(c.0)?;
    let im = crate::convert::exact_rational(c.1)?;
    Some((to_d(&re, F64_PREC), to_d(&im, F64_PREC)))
}

fn cx_to_f64(z: &Cx) -> (f64, f64) {
    let re = to_f64(&z.0);
    let im = if is_zero(&z.1) { 0.0 } else { to_f64(&z.1) };
    (re, im)
}

/// Evaluate a 1-argument special function to complex `f64` for `convert::to_complex`.
pub(crate) fn eval_f64_1(
    f: &Func,
    x: (f64, f64),
    lim: &Limits,
) -> Result<Option<(f64, f64)>, SymError> {
    if !matches!(
        f,
        Func::Gamma
            | Func::Gammaln
            | Func::Factorial
            | Func::Erf
            | Func::Erfc
            | Func::Erfi
            | Func::Erfinv
            | Func::Erfcinv
            | Func::Dawson
    ) {
        return Ok(None);
    }
    if x.0.is_nan() || x.1.is_nan() {
        return Ok(Some((f64::NAN, 0.0)));
    }
    // Handle infinite real inputs cleanly before converting to FBig.
    if x.1 == 0.0 && x.0.is_infinite() {
        let pos = x.0 > 0.0;
        let v = match f {
            Func::Gamma | Func::Factorial => {
                if pos {
                    f64::INFINITY
                } else {
                    f64::NAN
                }
            }
            Func::Gammaln => {
                if pos {
                    f64::INFINITY
                } else {
                    f64::NAN
                }
            }
            Func::Erf => {
                if pos {
                    1.0
                } else {
                    -1.0
                }
            }
            Func::Erfc => {
                if pos {
                    0.0
                } else {
                    2.0
                }
            }
            Func::Erfi => {
                if pos {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            }
            Func::Dawson => 0.0,
            Func::Erfinv | Func::Erfcinv => f64::NAN,
            _ => f64::NAN,
        };
        return Ok(Some((v, 0.0)));
    }
    if !x.0.is_finite() || !x.1.is_finite() {
        return Ok(Some((f64::NAN, 0.0)));
    }
    // Fast f64 edge / overflow checks
    if x.1 == 0.0 {
        match f {
            Func::Gamma => {
                if x.0 <= 0.0 && x.0.fract() == 0.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
                if x.0 > 172.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
            }
            Func::Factorial => {
                if x.0 < 0.0 && x.0.fract() == 0.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
                if x.0 > 171.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
            }
            Func::Gammaln => {
                if x.0 <= 0.0 && x.0.fract() == 0.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
            }
            Func::Erf => {
                if x.0 >= 7.0 {
                    return Ok(Some((1.0, 0.0)));
                }
                if x.0 <= -7.0 {
                    return Ok(Some((-1.0, 0.0)));
                }
            }
            Func::Erfc => {
                if x.0 >= 28.0 {
                    return Ok(Some((0.0, 0.0)));
                }
                if x.0 <= -7.0 {
                    return Ok(Some((2.0, 0.0)));
                }
            }
            Func::Erfi => {
                if x.0 >= 27.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
                if x.0 <= -27.0 {
                    return Ok(Some((f64::NEG_INFINITY, 0.0)));
                }
            }
            Func::Erfinv => {
                if x.0 == 0.0 {
                    return Ok(Some((0.0, 0.0)));
                }
                if x.0 == 1.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
                if x.0 == -1.0 {
                    return Ok(Some((f64::NEG_INFINITY, 0.0)));
                }
                if x.0.abs() > 1.0 {
                    return Ok(Some((f64::NAN, 0.0)));
                }
            }
            Func::Erfcinv => {
                if x.0 == 1.0 {
                    return Ok(Some((0.0, 0.0)));
                }
                if x.0 == 0.0 {
                    return Ok(Some((f64::INFINITY, 0.0)));
                }
                if x.0 == 2.0 {
                    return Ok(Some((f64::NEG_INFINITY, 0.0)));
                }
                if x.0 < 0.0 || x.0 > 2.0 {
                    return Ok(Some((f64::NAN, 0.0)));
                }
            }
            _ => {}
        }
    } else if matches!(f, Func::Erfinv | Func::Erfcinv) {
        return Err(invalid(&format!(
            "double of {} with a complex argument is not supported yet.",
            f.name()
        )));
    }

    let Some(z) = f64_to_cx(x) else {
        return Ok(Some((f64::NAN, 0.0)));
    };
    let out = match f {
        Func::Gamma => match fbig_gamma(&z, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::INFINITY, 0.0),
        },
        Func::Gammaln => match fbig_loggamma(&z, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::INFINITY, 0.0),
        },
        Func::Factorial => {
            let zp1 = cadd(&z, &cx_real(dp(1, F64_PREC)));
            match fbig_gamma(&zp1, F64_PREC, lim, None)? {
                Some(v) => cx_to_f64(&v),
                None => (f64::INFINITY, 0.0),
            }
        }
        Func::Erf => cx_to_f64(&fbig_erf_erfc(&z, false, F64_PREC, lim, None)?),
        Func::Erfc => cx_to_f64(&fbig_erf_erfc(&z, true, F64_PREC, lim, None)?),
        Func::Erfi => cx_to_f64(&fbig_erfi(&z, F64_PREC, lim, None)?),
        Func::Dawson => cx_to_f64(&fbig_dawson(&z, F64_PREC, lim, None)?),
        Func::Erfinv => match fbig_erfinv(&z, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::NAN, 0.0),
        },
        Func::Erfcinv => match fbig_erfcinv(&z, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::NAN, 0.0),
        },
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// Evaluate a 2-argument special function to complex `f64` for `convert::to_complex`.
pub(crate) fn eval_f64_2(
    f: &Func,
    a: (f64, f64),
    b: (f64, f64),
    lim: &Limits,
) -> Result<Option<(f64, f64)>, SymError> {
    if !matches!(
        f,
        Func::Igamma | Func::Pochhammer | Func::Beta | Func::Nchoosek
    ) {
        return Ok(None);
    }
    if a.0.is_nan() || a.1.is_nan() || b.0.is_nan() || b.1.is_nan() {
        return Ok(Some((f64::NAN, 0.0)));
    }
    if *f == Func::Igamma && b.1 == 0.0 && b.0 == f64::INFINITY {
        return Ok(Some((0.0, 0.0)));
    }
    let (Some(za), Some(zb)) = (f64_to_cx(a), f64_to_cx(b)) else {
        return Ok(Some((f64::NAN, 0.0)));
    };
    let out = match f {
        Func::Igamma => match fbig_igamma(&za, &zb, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::INFINITY, 0.0),
        },
        Func::Pochhammer => match fbig_pochhammer(&za, &zb, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::INFINITY, 0.0),
        },
        Func::Beta => match fbig_beta(&za, &zb, F64_PREC, lim, None)? {
            Some(v) => cx_to_f64(&v),
            None => (f64::INFINITY, 0.0),
        },
        Func::Nchoosek => {
            let one = cx_real(dp(1, F64_PREC + 8));
            let np1 = cadd(&cx_with_prec(&za, F64_PREC + 8), &one);
            let kp1 = cadd(&cx_with_prec(&zb, F64_PREC + 8), &one);
            let nmkp1 = cadd(
                &csub(
                    &cx_with_prec(&za, F64_PREC + 8),
                    &cx_with_prec(&zb, F64_PREC + 8),
                ),
                &one,
            );
            if cx_is_nonpos_int(&kp1).is_some() || cx_is_nonpos_int(&nmkp1).is_some() {
                return Ok(Some((0.0, 0.0)));
            }
            let Some(lgn) = fbig_loggamma(&np1, F64_PREC + 8, lim, None)? else {
                return Ok(Some((f64::INFINITY, 0.0)));
            };
            let Some(lgk) = fbig_loggamma(&kp1, F64_PREC + 8, lim, None)? else {
                return Ok(Some((0.0, 0.0)));
            };
            let Some(lgnk) = fbig_loggamma(&nmkp1, F64_PREC + 8, lim, None)? else {
                return Ok(Some((0.0, 0.0)));
            };
            let mut v = cexp(&csub(&lgn, &cadd(&lgk, &lgnk)), F64_PREC + 8, lim)?;
            if is_real_cx(&za) && is_real_cx(&zb) {
                v.1 = D::ZERO;
            }
            cx_to_f64(&v)
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// Expose `float::apply_float` helper for `elem.rs` gamma/factorial float evaluation.
pub(crate) fn apply_float_ctx(f: &Func, x: &Expr, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let Some(n) = x.as_number() else {
        return Ok(None);
    };
    let Some(d) = n.float else {
        return Ok(None);
    };
    let _ = float::DEFAULT_DIGITS;
    eval_vpa_1_expr(f, n, d, &ctx.limits, Some(&ctx.cancel))
}
