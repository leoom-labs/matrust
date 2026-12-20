//! c5 factorization: `factor` on sym values.
//! - Integers and rationals: trial division, Miller-Rabin, Pollard rho (Brent); denominator primes
//!   appear as `1/p` (repeated), like the doc page's `factor(sym(112/81))`.
//! - Univariate polynomials over Z/Q: content, Yun square-free decomposition, Zassenhaus (Cantor-Zassenhaus
//!   mod a small prime, multifactor Hensel lifting, recombination with trailing-coefficient pruning).
//! - Multivariate polynomials: Kronecker substitution to one variable (degree-bounded, SymError past it),
//!   then recombination of the univariate factors by exact division.
//! - Rational functions: numerator factors, then denominator factors as `1/f`.
//!
//! Non-polynomial subterms (sin(x), x^(1/2), f(x)) are generators, as in poly.rs.

use std::cmp::Ordering;

use dashu_int::ops::{BitTest, Gcd, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::SymError;
use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Expr, Node, try_mul_all, try_pow};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::poly::{self, Gens, Poly};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Max degree of the univariate image of a multivariate polynomial (Kronecker substitution);
/// up to about 2 s in the gate profile near the bound (Wang EEZ is not implemented).
const KRONECKER_MAX_DEGREE: usize = 250;
/// Max degree of a univariate polynomial handed to Zassenhaus.
const MAX_UNI_DEGREE: usize = 5_000;
/// Max subsets tried in one recombination before giving up with a SymError.
const MAX_SUBSETS: u64 = 1 << 22;
/// Max Pollard rho iterations for one composite (on top of the cancel flag).
const MAX_RHO_ITERS: u64 = 1 << 32;

// ====================================================================== integers

fn small_primes(bound: u32) -> Vec<u32> {
    let n = bound.max(3) as usize;
    let mut sieve = vec![true; n + 1];
    sieve[0] = false;
    sieve[1] = false;
    let mut i = 2;
    while i * i <= n {
        if sieve[i] {
            let mut j = i * i;
            while j <= n {
                sieve[j] = false;
                j += i;
            }
        }
        i += 1;
    }
    (0..=n).filter(|&k| sieve[k]).map(|k| k as u32).collect()
}

/// gcd that is defined for zero arguments (dashu panics on gcd(0, 0)).
fn ugcd(a: &UBig, b: &UBig) -> UBig {
    if a.is_zero() {
        return b.clone();
    }
    if b.is_zero() {
        return a.clone();
    }
    a.gcd(b)
}

fn mulmod(a: &UBig, b: &UBig, m: &UBig) -> UBig {
    (a * b) % m
}

fn powmod(b: &UBig, e: &UBig, m: &UBig) -> UBig {
    let mut result = UBig::ONE % m;
    let mut base = b % m;
    let bits = e.bit_len();
    for k in 0..bits {
        if e.bit(k) {
            result = mulmod(&result, &base, m);
        }
        if k + 1 < bits {
            base = mulmod(&base, &base, m);
        }
    }
    result
}

/// Miller-Rabin with the prime bases 2..53: deterministic for n < 3.317e24 (the first 13 bases
/// 2..41 suffice there, Sorenson & Webster 2015). Above that the strong Lucas test is added (BPSW:
/// no known counterexample; `1543267864443420616877677640751301` passes all 16 MR bases but not Lucas).
pub fn is_probable_prime(n: &UBig) -> bool {
    if !miller_rabin_bases(n) {
        return false;
    }
    // 3.317044064679887385961981e24 (Sorenson & Webster bound for the first 13 prime bases)
    let bound = UBig::from(3_317_044_064_679_887_385_961_981u128);
    *n < bound || strong_lucas_prp(n)
}

/// (a + b) mod m for a, b < m.
fn addmod(a: &UBig, b: &UBig, m: &UBig) -> UBig {
    (a + b) % m
}

/// (a - b) mod m for a, b < m.
fn submod(a: &UBig, b: &UBig, m: &UBig) -> UBig {
    if a >= b { a - b } else { m - b + a }
}

/// x / 2 mod odd m, for x < m.
fn half_mod(x: &UBig, m: &UBig) -> UBig {
    if x.bit(0) { (x + m) >> 1 } else { x >> 1 }
}

/// Jacobi symbol (a / n) for odd n > 0.
fn jacobi(a: &UBig, n: &UBig) -> i32 {
    let mut a = a % n;
    let mut n = n.clone();
    let mut t = 1;
    let eight = UBig::from(8u8);
    let four = UBig::from(4u8);
    while !a.is_zero() {
        let z = a.trailing_zeros().unwrap_or(0);
        a >>= z;
        let r8 = &n % &eight;
        if z % 2 == 1 && (r8 == UBig::from(3u8) || r8 == UBig::from(5u8)) {
            t = -t;
        }
        std::mem::swap(&mut a, &mut n);
        if &a % &four == UBig::from(3u8) && &n % &four == UBig::from(3u8) {
            t = -t;
        }
        a = &a % &n;
    }
    if n == UBig::ONE { t } else { 0 }
}

/// Strong Lucas probable-prime test with Selfridge's parameters (D in 5, -7, 9, ... with (D/n) = -1,
/// P = 1, Q = (1 - D)/4), as in Baillie & Wagstaff 1980 / FIPS 186-4 C.3.3. `n` odd, > 53, no factor <= 53.
// Port of SymPy ntheory.primetest.is_strong_lucas_prp (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
fn strong_lucas_prp(n: &UBig) -> bool {
    if perfect_square(n).is_some() {
        return false;
    }
    // Find D: |D| = 5, 7, 9, ...; sign alternates.
    let mut abs_d: u64 = 5;
    let mut neg = false;
    let d_mod = loop {
        let ad = UBig::from(abs_d);
        let dm = if neg {
            submod(&UBig::ZERO, &(&ad % n), n)
        } else {
            &ad % n
        };
        match jacobi(&dm, n) {
            -1 => break dm,
            0 if ad != *n => return false,
            _ => {}
        }
        abs_d += 2;
        neg = !neg;
        if abs_d > 1_000_000 {
            return false;
        }
    };
    // Q = (1 - D) / 4 mod n
    let one = UBig::ONE;
    let q = {
        let num = submod(&(&one % n), &d_mod, n);
        // divide by 4 mod n (n odd): halve twice
        half_mod(&half_mod(&num, n), n)
    };
    // n + 1 = d * 2^s
    let np1 = n + &one;
    let s = np1.trailing_zeros().unwrap_or(0);
    let k = &np1 >> s;
    // Lucas U_k, V_k with P = 1, binary method from the top bit.
    let mut u = one.clone();
    let mut v = one.clone();
    let mut qk = q.clone();
    let bits = k.bit_len();
    for b in (0..bits.saturating_sub(1)).rev() {
        // double
        u = mulmod(&u, &v, n);
        v = submod(&mulmod(&v, &v, n), &addmod(&qk, &qk, n), n);
        qk = mulmod(&qk, &qk, n);
        if k.bit(b) {
            let u2 = half_mod(&addmod(&u, &v, n), n);
            let v2 = half_mod(&addmod(&mulmod(&d_mod, &u, n), &v, n), n);
            u = u2;
            v = v2;
            qk = mulmod(&qk, &q, n);
        }
    }
    if u.is_zero() || v.is_zero() {
        return true;
    }
    for _ in 1..s {
        v = submod(&mulmod(&v, &v, n), &addmod(&qk, &qk, n), n);
        if v.is_zero() {
            return true;
        }
        qk = mulmod(&qk, &qk, n);
    }
    false
}

/// Miller-Rabin with the prime bases 2..53 (after trial division by them).
fn miller_rabin_bases(n: &UBig) -> bool {
    const BASES: [u32; 16] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53];
    if *n < UBig::from(2u8) {
        return false;
    }
    for &p in &BASES {
        let pb = UBig::from(p);
        if *n == pb {
            return true;
        }
        if (n % &pb).is_zero() {
            return false;
        }
    }
    let one = UBig::ONE;
    let nm1 = n - &one;
    let s = nm1.trailing_zeros().unwrap_or(0);
    let d = &nm1 >> s;
    'bases: for &a in &BASES {
        let mut x = powmod(&UBig::from(a), &d, n);
        if x == one || x == nm1 {
            continue;
        }
        for _ in 1..s {
            x = mulmod(&x, &x, n);
            if x == nm1 {
                continue 'bases;
            }
            if x == one {
                return false;
            }
        }
        return false;
    }
    true
}

/// Hart's one-line factoring (2012), bounded to `HART_STEPS` multipliers: finds factors of
/// `n = p*q` with `p/q` near a small rational fast (1543267864443420616877677640751301 = p*(2p-1)),
/// where rho needs ~sqrt(p) steps. Returns None when no factor is found in budget.
fn hart_olf(n: &UBig, ctx: &Context) -> R<Option<UBig>> {
    const HART_STEPS: u64 = 20_000;
    let one = UBig::ONE;
    for i in 1..=HART_STEPS {
        if i % 1024 == 0 {
            ctx.check_cancel()?;
        }
        let ni = n * UBig::from(i);
        let mut s = ni.nth_root(2);
        if &s * &s != ni {
            s += &one;
        }
        let m = (&s * &s) % n;
        if let Some(t) = perfect_square(&m) {
            let diff = if s > t { &s - &t } else { &t - &s };
            let g = ugcd(&diff, n);
            if g != one && g != *n {
                return Ok(Some(g));
            }
        }
    }
    Ok(None)
}

/// Pollard rho, Brent's variant with batched gcds. Returns a nontrivial divisor of composite `n`.
fn brent_rho(n: &UBig, ctx: &Context) -> R<UBig> {
    if (n % UBig::from(2u8)).is_zero() {
        return Ok(UBig::from(2u8));
    }
    let one = UBig::ONE;
    let mut total: u64 = 0;
    for c0 in 1u32.. {
        let c = UBig::from(c0);
        let f = |x: &UBig| (mulmod(x, x, n) + &c) % n;
        let mut y = UBig::from(2u8 + (c0 % 7) as u8);
        let (mut r, m) = (1u64, 128u64);
        let mut q = one.clone();
        let mut g = one.clone();
        let mut x = y.clone();
        let mut ys = y.clone();
        while g == one {
            x = y.clone();
            for i in 0..r {
                if i % m == 0 {
                    ctx.check_cancel()?;
                }
                y = f(&y);
            }
            let mut k = 0;
            while k < r && g == one {
                ctx.check_cancel()?;
                ys = y.clone();
                let lim = m.min(r - k);
                for _ in 0..lim {
                    y = f(&y);
                    let diff = if x > y { &x - &y } else { &y - &x };
                    q = mulmod(&q, &diff, n);
                }
                g = ugcd(&q, n);
                k += m;
                total += lim;
                if total > MAX_RHO_ITERS {
                    return Err(invalid(
                        "Unable to factor the integer: Pollard rho iteration limit reached.",
                    ));
                }
            }
            r *= 2;
        }
        if g == *n {
            loop {
                ctx.check_cancel()?;
                ys = f(&ys);
                let diff = if x > ys { &x - &ys } else { &ys - &x };
                g = ugcd(&diff, n);
                if g != one {
                    break;
                }
            }
        }
        if g != *n {
            return Ok(g);
        }
    }
    Err(invalid("Unable to factor the integer."))
}

/// Prime factors of `n >= 1`, ascending, with repetition.
pub fn factor_integer(n: &UBig, ctx: &Context) -> R<Vec<UBig>> {
    if n.bit_len() > ctx.limits.max_bits {
        return Err(SymError::NumberTooLarge {
            limit_bits: ctx.limits.max_bits,
        });
    }
    if n.is_zero() {
        return Err(invalid("Unable to factor 0."));
    }
    let mut out = Vec::new();
    let mut m = n.clone();
    for p in small_primes(ctx.limits.trial_division_bound) {
        if m == UBig::ONE {
            break;
        }
        let pb = UBig::from(p);
        if &pb * &pb > m {
            break;
        }
        while (&m % &pb).is_zero() {
            m /= &pb;
            out.push(pb.clone());
        }
    }
    let mut stack = vec![m];
    while let Some(m) = stack.pop() {
        ctx.check_cancel()?;
        if m == UBig::ONE {
            continue;
        }
        if is_probable_prime(&m) {
            out.push(m);
            continue;
        }
        if let Some(r) = perfect_square(&m) {
            stack.push(r.clone());
            stack.push(r);
            continue;
        }
        let d = match hart_olf(&m, ctx)? {
            Some(d) => d,
            None => brent_rho(&m, ctx)?,
        };
        stack.push(&m / &d);
        stack.push(d);
    }
    out.sort();
    Ok(out)
}

fn perfect_square(m: &UBig) -> Option<UBig> {
    let r = crate::num::exact_root(m, 2)?;
    Some(r)
}

// ====================================================================== dense Z[x] (low-to-high)

type Zx = Vec<IBig>;

fn ztrim(mut a: Zx) -> Zx {
    while a.last().is_some_and(|c| *c == IBig::ZERO) {
        a.pop();
    }
    a
}

fn zdeg(a: &Zx) -> isize {
    a.len() as isize - 1
}

fn zlc(a: &Zx) -> IBig {
    a.last().cloned().unwrap_or(IBig::ZERO)
}

fn zadd(a: &Zx, b: &Zx) -> Zx {
    let n = a.len().max(b.len());
    let z = IBig::ZERO;
    ztrim(
        (0..n)
            .map(|k| a.get(k).unwrap_or(&z) + b.get(k).unwrap_or(&z))
            .collect(),
    )
}

fn zsub(a: &Zx, b: &Zx) -> Zx {
    let n = a.len().max(b.len());
    let z = IBig::ZERO;
    ztrim(
        (0..n)
            .map(|k| a.get(k).unwrap_or(&z) - b.get(k).unwrap_or(&z))
            .collect(),
    )
}

fn zmul(a: &Zx, b: &Zx) -> Zx {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![IBig::ZERO; a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        if *x == IBig::ZERO {
            continue;
        }
        for (j, y) in b.iter().enumerate() {
            out[i + j] += x * y;
        }
    }
    ztrim(out)
}

fn zscale(a: &Zx, c: &IBig) -> Zx {
    ztrim(a.iter().map(|x| x * c).collect())
}

fn zderiv(a: &Zx) -> Zx {
    ztrim(
        a.iter()
            .enumerate()
            .skip(1)
            .map(|(k, c)| c * IBig::from(k))
            .collect(),
    )
}

fn zcontent(a: &Zx) -> UBig {
    let mut g = UBig::ZERO;
    for c in a {
        g = ugcd(&g, &c.unsigned_abs());
        if g == UBig::ONE {
            break;
        }
    }
    g
}

/// Primitive part with the sign of the leading coefficient kept.
fn zprimitive(a: &Zx) -> Zx {
    let c = zcontent(a);
    if c == UBig::ZERO || c == UBig::ONE {
        return a.clone();
    }
    let c = IBig::from(c);
    a.iter().map(|x| x / &c).collect()
}

/// Primitive part with a positive leading coefficient.
fn zprim_pos(a: &Zx) -> Zx {
    let p = zprimitive(a);
    if zlc(&p) < IBig::ZERO {
        p.iter().map(|x| -x).collect()
    } else {
        p
    }
}

/// Pseudo-remainder of `a` by `b` (b nonzero).
fn zprem(a: &Zx, b: &Zx, ctx: &Context) -> R<Zx> {
    let db = zdeg(b);
    let lb = zlc(b);
    let mut r = a.clone();
    while zdeg(&r) >= db && !r.is_empty() {
        ctx.check_cancel()?;
        let lr = zlc(&r);
        let shift = (zdeg(&r) - db) as usize;
        let mut next: Zx = r.iter().map(|x| x * &lb).collect();
        for (k, c) in b.iter().enumerate() {
            next[k + shift] -= &lr * c;
        }
        r = ztrim(next);
        r = zprimitive(&r);
    }
    Ok(r)
}

/// gcd over Z (primitive PRS), primitive with a positive leading coefficient.
fn zgcd(a: &Zx, b: &Zx, ctx: &Context) -> R<Zx> {
    let (mut a, mut b) = (zprim_pos(a), zprim_pos(b));
    if a.is_empty() {
        return Ok(b);
    }
    if b.is_empty() {
        return Ok(a);
    }
    if zdeg(&a) < zdeg(&b) {
        std::mem::swap(&mut a, &mut b);
    }
    while !b.is_empty() {
        if zdeg(&b) == 0 {
            return Ok(vec![IBig::ONE]);
        }
        let r = zprem(&a, &b, ctx)?;
        a = b;
        b = zprim_pos(&r);
    }
    Ok(zprim_pos(&a))
}

/// Exact division over Z; `None` when `b` does not divide `a`.
fn zdiv_exact(a: &Zx, b: &Zx) -> Option<Zx> {
    if b.is_empty() {
        return None;
    }
    if a.is_empty() {
        return Some(Vec::new());
    }
    let db = zdeg(b);
    if zdeg(a) < db {
        return None;
    }
    let lb = zlc(b);
    let mut r = a.clone();
    let mut q = vec![IBig::ZERO; (zdeg(a) - db + 1) as usize];
    while !r.is_empty() && zdeg(&r) >= db {
        let lr = zlc(&r);
        if (&lr % &lb) != IBig::ZERO {
            return None;
        }
        let c = &lr / &lb;
        let shift = (zdeg(&r) - db) as usize;
        for (k, x) in b.iter().enumerate() {
            r[k + shift] -= &c * x;
        }
        q[shift] = c;
        r = ztrim(r);
    }
    if r.is_empty() { Some(ztrim(q)) } else { None }
}

/// Division by a monic `b` over Z: (quotient, remainder).
fn zdiv_monic(a: &Zx, b: &Zx) -> (Zx, Zx) {
    let db = zdeg(b);
    let mut r = a.clone();
    if zdeg(a) < db {
        return (Vec::new(), r);
    }
    let mut q = vec![IBig::ZERO; (zdeg(a) - db + 1) as usize];
    while !r.is_empty() && zdeg(&r) >= db {
        let c = zlc(&r);
        let shift = (zdeg(&r) - db) as usize;
        for (k, x) in b.iter().enumerate() {
            r[k + shift] -= &c * x;
        }
        q[shift] = c;
        r = ztrim(r);
    }
    (ztrim(q), r)
}

/// Symmetric reduction of the coefficients mod m.
fn ztrunc(a: &Zx, m: &IBig) -> Zx {
    let half = m / IBig::from(2);
    ztrim(
        a.iter()
            .map(|c| {
                let mut r = c % m;
                if r < IBig::ZERO {
                    r += m;
                }
                if r > half { r - m } else { r }
            })
            .collect(),
    )
}

fn zmax_norm(a: &Zx) -> UBig {
    a.iter()
        .map(|c| c.unsigned_abs())
        .max()
        .unwrap_or(UBig::ZERO)
}

fn zl1_norm(a: &Zx) -> UBig {
    a.iter()
        .map(|c| c.unsigned_abs())
        .fold(UBig::ZERO, |s, c| s + c)
}

/// Yun square-free decomposition of a primitive polynomial with positive leading coefficient.
fn zsqf(f: &Zx, ctx: &Context) -> R<Vec<(Zx, usize)>> {
    let mut out = Vec::new();
    if zdeg(f) <= 0 {
        return Ok(out);
    }
    // modular pre-test: square-free mod a prime not dividing lc(f) => square-free over Z
    // (avoids the PRS gcd with f', whose coefficients grow fast at high degree)
    let lc = zlc(f);
    for p in [10007u64, 10009, 10037, 10039, 10061, 10067] {
        if (&lc % IBig::from(p)) == IBig::ZERO {
            continue;
        }
        let fp = gfrom(f, p);
        if ggcd(&fp, &gderiv(&fp, p), p).len() == 1 {
            out.push((f.clone(), 1));
            return Ok(out);
        }
    }
    let df = zderiv(f);
    let g = zgcd(f, &df, ctx)?;
    let mut b = zdiv_exact(f, &g).ok_or_else(|| invalid("Internal error in factor (sqf)."))?;
    let c = zdiv_exact(&df, &g).ok_or_else(|| invalid("Internal error in factor (sqf)."))?;
    let mut d = zsub(&c, &zderiv(&b));
    let mut i = 1;
    while zdeg(&b) > 0 {
        ctx.check_cancel()?;
        let a = zgcd(&b, &d, ctx)?;
        if zdeg(&a) > 0 {
            out.push((a.clone(), i));
        }
        b = zdiv_exact(&b, &a).ok_or_else(|| invalid("Internal error in factor (sqf)."))?;
        let c = zdiv_exact(&d, &a).ok_or_else(|| invalid("Internal error in factor (sqf)."))?;
        d = zsub(&c, &zderiv(&b));
        i += 1;
    }
    Ok(out)
}

// ====================================================================== GF(p)[x] (low-to-high)

type Gx = Vec<u64>;

pub(crate) fn gtrim(mut a: Gx) -> Gx {
    while a.last() == Some(&0) {
        a.pop();
    }
    a
}

fn gfrom(a: &Zx, p: u64) -> Gx {
    let pb = IBig::from(p);
    gtrim(
        a.iter()
            .map(|c| {
                let mut r = c % &pb;
                if r < IBig::ZERO {
                    r += &pb;
                }
                u64::try_from(&r).unwrap_or(0)
            })
            .collect(),
    )
}

fn gto_int(a: &Gx, p: u64) -> Zx {
    a.iter()
        .map(|&c| {
            if c > p / 2 {
                IBig::from(c) - IBig::from(p)
            } else {
                IBig::from(c)
            }
        })
        .collect()
}

fn ginv(a: u64, p: u64) -> u64 {
    gpow_num(a, p - 2, p)
}

fn gpow_num(mut b: u64, mut e: u64, p: u64) -> u64 {
    let mut r = 1 % p;
    b %= p;
    while e > 0 {
        if e & 1 == 1 {
            r = r * b % p;
        }
        b = b * b % p;
        e >>= 1;
    }
    r
}

fn gsub(a: &Gx, b: &Gx, p: u64) -> Gx {
    let n = a.len().max(b.len());
    gtrim(
        (0..n)
            .map(|k| {
                let x = a.get(k).copied().unwrap_or(0);
                let y = b.get(k).copied().unwrap_or(0);
                (x + p - y) % p
            })
            .collect(),
    )
}

fn gmul(a: &Gx, b: &Gx, p: u64) -> Gx {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u64; a.len() + b.len() - 1];
    if p < 1 << 16 && a.len().min(b.len()) < 1 << 31 {
        // lazy reduction: each product < 2^32, so up to 2^31 of them fit in a u64
        for (k, slot) in out.iter_mut().enumerate() {
            let lo = k.saturating_sub(b.len() - 1);
            let hi = k.min(a.len() - 1);
            let mut acc = 0u64;
            for i in lo..=hi {
                acc += a[i] * b[k - i];
            }
            *slot = acc % p;
        }
        return gtrim(out);
    }
    for (i, &x) in a.iter().enumerate() {
        if x == 0 {
            continue;
        }
        for (j, &y) in b.iter().enumerate() {
            out[i + j] = (out[i + j] + x * y) % p;
        }
    }
    gtrim(out)
}

fn gdivrem(a: &Gx, b: &Gx, p: u64) -> (Gx, Gx) {
    let db = b.len() - 1;
    let mut r = a.clone();
    if r.len() < b.len() {
        return (Vec::new(), r);
    }
    let inv = ginv(b[db], p);
    let mut q = vec![0u64; r.len() - db];
    while !r.is_empty() && r.len() > db {
        let c = r[r.len() - 1] * inv % p;
        let shift = r.len() - 1 - db;
        for (k, &x) in b.iter().enumerate() {
            r[k + shift] = (r[k + shift] + (p - c) * x) % p;
        }
        q[shift] = c;
        r = gtrim(r);
    }
    (gtrim(q), r)
}

fn grem(a: &Gx, b: &Gx, p: u64) -> Gx {
    gdivrem(a, b, p).1
}

fn gmonic(a: &Gx, p: u64) -> Gx {
    match a.last() {
        Some(&l) if l != 1 => {
            let inv = ginv(l, p);
            a.iter().map(|&c| c * inv % p).collect()
        }
        _ => a.clone(),
    }
}

pub(crate) fn ggcd(a: &Gx, b: &Gx, p: u64) -> Gx {
    let (mut a, mut b) = (a.clone(), b.clone());
    while !b.is_empty() {
        let r = grem(&a, &b, p);
        a = b;
        b = r;
    }
    gmonic(&a, p)
}

/// (s, t) with s*a + t*b = gcd(a, b) (monic).
fn ggcdex(a: &Gx, b: &Gx, p: u64) -> (Gx, Gx, Gx) {
    let (mut r0, mut r1) = (a.clone(), b.clone());
    let (mut s0, mut s1) = (vec![1u64], Vec::new());
    let (mut t0, mut t1) = (Vec::new(), vec![1u64]);
    while !r1.is_empty() {
        let (q, r) = gdivrem(&r0, &r1, p);
        r0 = std::mem::replace(&mut r1, r);
        let s = gsub(&s0, &gmul(&q, &s1, p), p);
        s0 = std::mem::replace(&mut s1, s);
        let t = gsub(&t0, &gmul(&q, &t1, p), p);
        t0 = std::mem::replace(&mut t1, t);
    }
    let l = r0.last().copied().unwrap_or(1);
    let inv = ginv(l, p);
    let sc = |v: &Gx| gtrim(v.iter().map(|&c| c * inv % p).collect());
    (sc(&s0), sc(&t0), sc(&r0))
}

fn gpowmod(base: &Gx, mut e: u128, m: &Gx, p: u64) -> Gx {
    let mut r = vec![1u64];
    let mut b = grem(base, m, p);
    while e > 0 {
        if e & 1 == 1 {
            r = grem(&gmul(&r, &b, p), m, p);
        }
        e >>= 1;
        if e > 0 {
            b = grem(&gmul(&b, &b, p), m, p);
        }
    }
    r
}

fn gderiv(a: &Gx, p: u64) -> Gx {
    gtrim(
        a.iter()
            .enumerate()
            .skip(1)
            .map(|(k, &c)| (k as u64 % p) * c % p)
            .collect(),
    )
}

/// Simple deterministic generator for the random splitting polynomials.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Distinct-degree factorization of a monic square-free polynomial.
fn gddf(f: &Gx, p: u64, ctx: &Context) -> R<Vec<(Gx, usize)>> {
    let mut out = Vec::new();
    let mut f = f.clone();
    let x = vec![0u64, 1];
    let mut h = x.clone();
    let mut i = 1;
    while f.len() > 2 * i {
        ctx.check_cancel()?;
        h = gpowmod(&h, p as u128, &f, p);
        let g = ggcd(&f, &gsub(&h, &x, p), p);
        if g.len() > 1 {
            f = gdivrem(&f, &g, p).0;
            h = grem(&h, &f, p);
            out.push((g, i));
        }
        i += 1;
    }
    if f.len() > 1 {
        let d = f.len() - 1;
        out.push((f, d));
    }
    Ok(out)
}

/// Equal-degree factorization (Cantor-Zassenhaus, odd p).
fn gedf(f: &Gx, d: usize, p: u64, rng: &mut Rng, ctx: &Context) -> R<Vec<Gx>> {
    let mut out = Vec::new();
    let mut stack = vec![f.clone()];
    while let Some(g) = stack.pop() {
        ctx.check_cancel()?;
        let n = g.len() - 1;
        if n <= d {
            out.push(g);
            continue;
        }
        loop {
            ctx.check_cancel()?;
            let r: Gx = gtrim((0..n).map(|_| rng.next() % p).collect());
            if r.len() < 2 {
                continue;
            }
            // r^((p^d - 1)/2) = (r * r^p * ... * r^(p^(d-1)))^((p - 1)/2)
            let mut acc = grem(&r, &g, p);
            let mut rk = acc.clone();
            for _ in 1..d {
                rk = gpowmod(&rk, p as u128, &g, p);
                acc = grem(&gmul(&acc, &rk, p), &g, p);
            }
            let t = gpowmod(&acc, ((p - 1) / 2) as u128, &g, p);
            let h = ggcd(&g, &gsub(&t, &vec![1], p), p);
            if h.len() > 1 && h.len() < g.len() {
                let q = gmonic(&gdivrem(&g, &h, p).0, p);
                stack.push(h);
                stack.push(q);
                break;
            }
        }
    }
    Ok(out)
}

/// Monic irreducible factors of a square-free polynomial mod p.
fn gfactor_sqf(f: &Gx, p: u64, ctx: &Context) -> R<Vec<Gx>> {
    let f = gmonic(f, p);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ p);
    let mut out = Vec::new();
    for (g, d) in gddf(&f, p, ctx)? {
        out.extend(gedf(&g, d, p, &mut rng, ctx)?);
    }
    Ok(out)
}

// ====================================================================== Zassenhaus

fn inv_mod_int(a: &IBig, m: &IBig) -> IBig {
    let (mut r0, mut r1) = (a % m, m.clone());
    if r0 < IBig::ZERO {
        r0 += m;
    }
    let (mut s0, mut s1) = (IBig::ONE, IBig::ZERO);
    while r1 != IBig::ZERO {
        let q = &r0 / &r1;
        let r = &r0 - &q * &r1;
        r0 = std::mem::replace(&mut r1, r);
        let s = &s0 - &q * &s1;
        s0 = std::mem::replace(&mut s1, s);
    }
    let mut s = s0 % m;
    if s < IBig::ZERO {
        s += m;
    }
    s
}

// Port of SymPy polys.factortools.dup_zz_hensel_step (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
fn hensel_step(m: &IBig, f: &Zx, g: &Zx, h: &Zx, s: &Zx, t: &Zx) -> (Zx, Zx, Zx, Zx) {
    let mm = m * m;
    let e = ztrunc(&zsub(f, &zmul(g, h)), &mm);
    let (q, r) = zdiv_monic(&zmul(s, &e), h);
    let q = ztrunc(&q, &mm);
    let r = ztrunc(&r, &mm);
    let u = zadd(&zmul(t, &e), &zmul(&q, g));
    let gg = ztrunc(&zadd(g, &u), &mm);
    let hh = ztrunc(&zadd(h, &r), &mm);
    let u = zadd(&zmul(s, &gg), &zmul(t, &hh));
    let b = ztrunc(&zsub(&u, &vec![IBig::ONE]), &mm);
    let (c, d) = zdiv_monic(&zmul(s, &b), &hh);
    let c = ztrunc(&c, &mm);
    let d = ztrunc(&d, &mm);
    let u = zadd(&zmul(t, &b), &zmul(&c, &gg));
    let ss = ztrunc(&zsub(s, &d), &mm);
    let tt = ztrunc(&zsub(t, &u), &mm);
    (gg, hh, ss, tt)
}

// Port of SymPy polys.factortools.dup_zz_hensel_lift (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
fn hensel_lift(p: u64, f: &Zx, flist: &[Gx], l: u32, ctx: &Context) -> R<Vec<Zx>> {
    ctx.check_cancel()?;
    let pb = IBig::from(p);
    let pl = pb.pow(l as usize);
    let r = flist.len();
    let lc = zlc(f);
    if r == 1 {
        let inv = inv_mod_int(&lc, &pl);
        return Ok(vec![ztrunc(&zscale(f, &inv), &pl)]);
    }
    let k = r / 2;
    let mut d = 0u32;
    while (1u32 << d) < l {
        d += 1;
    }
    let lcp = gfrom(&vec![lc.clone()], p);
    let mut g = lcp;
    for fi in &flist[..k] {
        g = gmul(&g, fi, p);
    }
    let mut h = flist[k].clone();
    for fi in &flist[k + 1..] {
        h = gmul(&h, fi, p);
    }
    let (s, t, _) = ggcdex(&g, &h, p);
    let (mut g, mut h, mut s, mut t) = (
        gto_int(&g, p),
        gto_int(&h, p),
        gto_int(&s, p),
        gto_int(&t, p),
    );
    let mut m = pb.clone();
    for _ in 0..d {
        ctx.check_cancel()?;
        (g, h, s, t) = hensel_step(&m, f, &g, &h, &s, &t);
        m = &m * &m;
    }
    let mut out = hensel_lift(p, &g, &flist[..k], l, ctx)?;
    out.extend(hensel_lift(p, &h, &flist[k..], l, ctx)?);
    Ok(out)
}

fn test_pl(fc: &IBig, q: &IBig, pl: &IBig) -> bool {
    let half = pl / IBig::from(2);
    let mut q = q % pl;
    if q < IBig::ZERO {
        q += pl;
    }
    let q = if q > half { q - pl } else { q };
    if q == IBig::ZERO {
        return true;
    }
    (fc % &q) == IBig::ZERO
}

/// Next combination of `k` indices out of `n` (lexicographic); false when exhausted.
fn next_comb(c: &mut [usize], n: usize) -> bool {
    let k = c.len();
    let mut i = k;
    while i > 0 {
        i -= 1;
        if c[i] < n - k + i {
            c[i] += 1;
            for j in i + 1..k {
                c[j] = c[j - 1] + 1;
            }
            return true;
        }
    }
    false
}

// Port of SymPy polys.factortools.dup_zz_zassenhaus (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
/// Irreducible factors of a square-free primitive polynomial with positive leading coefficient.
fn zassenhaus(f: &Zx, ctx: &Context) -> R<Vec<Zx>> {
    let n = zdeg(f);
    if n <= 1 {
        return Ok(vec![f.clone()]);
    }
    let n = n as usize;
    if n > MAX_UNI_DEGREE {
        return Err(invalid(&format!(
            "Unable to factor: the polynomial degree exceeds {MAX_UNI_DEGREE}."
        )));
    }
    let a_norm = IBig::from(zmax_norm(f));
    let b0 = zlc(f);
    // B = sqrt(n + 1) * 2^n * A * |b| (rounded up)
    let mut sq = 1u64;
    while sq * sq < (n as u64 + 1) {
        sq += 1;
    }
    let bound = IBig::from(sq) * (IBig::ONE << n) * &a_norm * IBig::from((&b0).unsigned_abs());
    // choose a prime with f square-free mod p; among up to 5 candidates take the fewest factors
    let mut cands: Vec<(u64, Vec<Gx>)> = Vec::new();
    let mut px = 3u64;
    while px < 1 << 31 {
        ctx.check_cancel()?;
        if is_small_prime(px) && (&b0 % IBig::from(px)) != IBig::ZERO {
            let ff = gfrom(f, px);
            let sqf = ggcd(&ff, &gderiv(&ff, px), px).len() == 1;
            if sqf && ff.len() == f.len() {
                let fs = gfactor_sqf(&ff, px, ctx)?;
                let few = fs.len() <= 4;
                cands.push((px, fs));
                if few || cands.len() > 4 {
                    break;
                }
            }
        }
        px += 2;
    }
    let Some((p, fsqf)) = cands.into_iter().min_by_key(|c| c.1.len()) else {
        return Err(invalid("Unable to factor: no suitable prime."));
    };
    if fsqf.len() == 1 {
        return Ok(vec![f.clone()]);
    }
    let pb = IBig::from(p);
    let target = IBig::from(2) * &bound + IBig::ONE;
    let mut l = 1u32;
    let mut pl = pb.clone();
    while pl < target {
        pl = &pl * &pb;
        l += 1;
    }
    let g = hensel_lift(p, f, &fsqf, l, ctx)?;
    let mut sorted_t: Vec<usize> = (0..g.len()).collect();
    let mut factors = Vec::new();
    let mut f = f.clone();
    let mut b = zlc(&f);
    let mut s = 1usize;
    let mut tried: u64 = 0;
    let bound_u = bound.unsigned_abs();
    'outer: while 2 * s <= sorted_t.len() {
        let nt = sorted_t.len();
        let mut comb: Vec<usize> = (0..s).collect();
        loop {
            tried += 1;
            if tried > MAX_SUBSETS {
                return Err(invalid(
                    "Unable to factor: too many modular factors to recombine.",
                ));
            }
            if tried.is_multiple_of(256) {
                ctx.check_cancel()?;
            }
            let sel: Vec<usize> = comb.iter().map(|&k| sorted_t[k]).collect();
            let fc = f.first().cloned().unwrap_or(IBig::ZERO);
            let gpoly = if b == IBig::ONE {
                let mut q = IBig::ONE;
                for &i in &sel {
                    q = (q * g[i].first().cloned().unwrap_or(IBig::ZERO)) % &pl;
                }
                if !test_pl(&fc, &q, &pl) {
                    if !next_comb(&mut comb, nt) {
                        break;
                    }
                    continue;
                }
                let mut gg = vec![b.clone()];
                for &i in &sel {
                    gg = zmul(&gg, &g[i]);
                }
                ztrunc(&gg, &pl)
            } else {
                // cheap constant-term test first: b * prod g_i(0) (mod p^l) divides b * f(0)
                let mut q = b.clone();
                for &i in &sel {
                    q = (q * g[i].first().cloned().unwrap_or(IBig::ZERO)) % &pl;
                }
                if !test_pl(&(&b * &fc), &q, &pl) {
                    if !next_comb(&mut comb, nt) {
                        break;
                    }
                    continue;
                }
                let mut gg = vec![b.clone()];
                for &i in &sel {
                    gg = zmul(&gg, &g[i]);
                }
                let gg = zprimitive(&ztrunc(&gg, &pl));
                let q = gg.first().cloned().unwrap_or(IBig::ZERO);
                if q != IBig::ZERO && (&fc % &q) != IBig::ZERO {
                    if !next_comb(&mut comb, nt) {
                        break;
                    }
                    continue;
                }
                gg
            };
            let mut hh = vec![b.clone()];
            for (k, &i) in sorted_t.iter().enumerate() {
                if !comb.contains(&k) {
                    hh = zmul(&hh, &g[i]);
                }
            }
            let hh = ztrunc(&hh, &pl);
            if zl1_norm(&gpoly) * zl1_norm(&hh) <= bound_u {
                let keep: Vec<usize> = sorted_t
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| !comb.contains(k))
                    .map(|(_, &i)| i)
                    .collect();
                sorted_t = keep;
                factors.push(zprimitive(&gpoly));
                f = zprimitive(&hh);
                b = zlc(&f);
                continue 'outer;
            }
            if !next_comb(&mut comb, nt) {
                break;
            }
        }
        s += 1;
    }
    factors.push(f);
    Ok(factors)
}

fn is_small_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    let mut d = 2u64;
    while d * d <= n {
        if n.is_multiple_of(d) {
            return false;
        }
        d += 1;
    }
    true
}

/// Full factorization of a primitive univariate polynomial with positive leading coefficient:
/// irreducible factors with multiplicities.
fn zfactor(f: &Zx, ctx: &Context) -> R<Vec<(Zx, usize)>> {
    let mut out = Vec::new();
    // powers of x first (keeps the modular images square-free and nonzero at 0)
    let k = f.iter().take_while(|c| **c == IBig::ZERO).count();
    if k > 0 {
        out.push((vec![IBig::ZERO, IBig::ONE], k));
    }
    let f: Zx = f[k..].to_vec();
    if zdeg(&f) > MAX_UNI_DEGREE as isize {
        return Err(invalid(&format!(
            "Unable to factor: the polynomial degree exceeds {MAX_UNI_DEGREE}."
        )));
    }
    for (g, m) in zsqf(&f, ctx)? {
        for h in zassenhaus(&g, ctx)? {
            out.push((zprim_pos(&h), m));
        }
    }
    Ok(out)
}

// ====================================================================== Poly <-> dense, Kronecker

fn ibig_of(c: &Number) -> R<IBig> {
    c.to_ibig()
        .ok_or_else(|| invalid("Internal error in factor: non-integer coefficient."))
}

fn to_dense(p: &Poly, v: usize) -> R<Zx> {
    let mut out = vec![IBig::ZERO; p.degree_in(v) as usize + 1];
    for (m, c) in &p.terms {
        let e = m.get(v).copied().unwrap_or(0) as usize;
        out[e] = ibig_of(c)?;
    }
    Ok(ztrim(out))
}

fn from_dense(a: &Zx, v: usize) -> Poly {
    let mut p = Poly::zero();
    for (k, c) in a.iter().enumerate() {
        if *c != IBig::ZERO {
            let mut m = vec![0u32; v + 1];
            m[v] = k as u32;
            while m.last() == Some(&0) {
                m.pop();
            }
            p.terms.insert(m, Number::from_ibig(c.clone()));
        }
    }
    p
}

/// Kronecker image in mixed radix: exponent vector -> sum e_k * w_k with w_0 = 1 and
/// w_(k+1) = w_k * radix_k (radix_k = degree of f in variable k, plus 1).
fn kronecker(p: &Poly, vars: &[usize], radix: &[usize]) -> R<Zx> {
    let mut deg = 0usize;
    let mut w = 1usize;
    for (&v, &r) in vars.iter().zip(radix) {
        deg += p.degree_in(v) as usize * w;
        w *= r;
    }
    let mut out = vec![IBig::ZERO; deg + 1];
    for (m, c) in &p.terms {
        let mut e = 0usize;
        let mut w = 1usize;
        for (&v, &r) in vars.iter().zip(radix) {
            e += m.get(v).copied().unwrap_or(0) as usize * w;
            w *= r;
        }
        out[e] += ibig_of(c)?;
    }
    Ok(ztrim(out))
}

fn kronecker_inv(a: &Zx, vars: &[usize], radix: &[usize]) -> Poly {
    let nv = vars.iter().copied().max().map(|x| x + 1).unwrap_or(0);
    let mut p = Poly::zero();
    for (k, c) in a.iter().enumerate() {
        if *c == IBig::ZERO {
            continue;
        }
        let mut m = vec![0u32; nv];
        let mut e = k;
        for (&v, &r) in vars.iter().zip(radix) {
            m[v] = (e % r) as u32;
            e /= r;
        }
        while m.last() == Some(&0) {
            m.pop();
        }
        p.terms.insert(m, Number::from_ibig(c.clone()));
    }
    p
}

/// Primitive integer polynomial with positive leading coefficient (lex order).
fn poly_prim_pos(p: &Poly) -> Poly {
    let mut g = UBig::ZERO;
    for c in p.terms.values() {
        g = ugcd(&g, &c.re.numerator().unsigned_abs());
    }
    if g == UBig::ZERO {
        return p.clone();
    }
    let neg = p
        .terms
        .iter()
        .next_back()
        .is_some_and(|(_, c)| c.is_negative());
    let s = if neg { -IBig::from(g) } else { IBig::from(g) };
    let inv = Number::real(RBig::from_parts(IBig::ONE, UBig::ONE) / RBig::from(s));
    p.scale(&inv)
}

/// Multivariate factorization by Kronecker substitution and exact-division recombination.
fn kronecker_factor(f: &Poly, vars: &[usize], ctx: &Context) -> R<Vec<(Poly, usize)>> {
    let radix: Vec<usize> = vars.iter().map(|&v| f.degree_in(v) as usize + 1).collect();
    let mut deg = 0usize;
    let mut w = 1usize;
    for (&v, &r) in vars.iter().zip(&radix) {
        deg = deg.saturating_add((f.degree_in(v) as usize).saturating_mul(w));
        w = w.saturating_mul(r);
    }
    if deg > KRONECKER_MAX_DEGREE {
        return Err(invalid(&format!(
            "Unable to factor: the multivariate polynomial is too large (Kronecker degree {deg} exceeds {KRONECKER_MAX_DEGREE})."
        )));
    }
    let g = kronecker(f, vars, &radix)?;
    let uni = zfactor(&zprim_pos(&g), ctx)?;
    let mut mult: Vec<usize> = uni.iter().map(|x| x.1).collect();
    let space = mult
        .iter()
        .fold(1u64, |acc, &m| acc.saturating_mul(m as u64 + 1));
    if space > MAX_SUBSETS * 4 {
        return Err(invalid(
            "Unable to factor: too many factors to recombine after Kronecker substitution.",
        ));
    }
    let mut out = Vec::new();
    let mut cur = f.clone();
    let mut s = 1usize;
    let mut tried: u64 = 0;
    'outer: while 2 * s <= mult.iter().sum::<usize>() {
        // enumerate count vectors c (0 <= c_j <= mult_j) with sum s
        let k = mult.len();
        let mut c = vec![0usize; k];
        loop {
            // next vector with sum s (odometer over all vectors, filtered by sum)
            let mut j = 0;
            loop {
                if j == k {
                    break;
                }
                if c[j] < mult[j] {
                    c[j] += 1;
                    break;
                }
                c[j] = 0;
                j += 1;
            }
            if j == k {
                break;
            }
            if c.iter().sum::<usize>() != s {
                continue;
            }
            tried += 1;
            if tried > MAX_SUBSETS {
                return Err(invalid(
                    "Unable to factor: too many factors to recombine after Kronecker substitution.",
                ));
            }
            if tried.is_multiple_of(64) {
                ctx.check_cancel()?;
            }
            let mut prod = vec![IBig::ONE];
            for (idx, &cnt) in c.iter().enumerate() {
                for _ in 0..cnt {
                    prod = zmul(&prod, &uni[idx].0);
                }
            }
            let h = kronecker_inv(&prod, vars, &radix);
            if vars.iter().any(|&v| h.degree_in(v) > cur.degree_in(v)) {
                continue;
            }
            if let Some(q) = cur.div_exact(&h, ctx)? {
                out.push((poly_prim_pos(&h), 1));
                cur = q;
                for (idx, &cnt) in c.iter().enumerate() {
                    mult[idx] -= cnt;
                }
                continue 'outer;
            }
        }
        s += 1;
    }
    if !cur.is_constant() {
        out.push((poly_prim_pos(&cur), 1));
    }
    Ok(out)
}

/// Factors of a polynomial with integer coefficients (any number of variables); the constant is
/// recovered by the caller from the leading coefficients.
fn factor_int_poly(p: &Poly, ctx: &Context) -> R<Vec<(Poly, usize)>> {
    let mut out: Vec<(Poly, usize)> = Vec::new();
    // monomial content
    let nv = p.terms.keys().map(|m| m.len()).max().unwrap_or(0);
    let mut mins = vec![u32::MAX; nv];
    for m in p.terms.keys() {
        for (v, slot) in mins.iter_mut().enumerate() {
            *slot = (*slot).min(m.get(v).copied().unwrap_or(0));
        }
    }
    let mut q = Poly::zero();
    for (m, c) in &p.terms {
        let mut m2: Vec<u32> = (0..nv)
            .map(|v| m.get(v).copied().unwrap_or(0) - mins[v])
            .collect();
        while m2.last() == Some(&0) {
            m2.pop();
        }
        q.terms.insert(m2, c.clone());
    }
    for (v, &e) in mins.iter().enumerate() {
        if e > 0 && e != u32::MAX {
            out.push((Poly::generator(v, 1), e as usize));
        }
    }
    let vars: Vec<usize> = (0..nv).filter(|&v| q.degree_in(v) > 0).collect();
    match vars.len() {
        0 => {}
        1 => {
            let v = vars[0];
            let d = to_dense(&q, v)?;
            for (g, m) in zfactor(&zprim_pos(&d), ctx)? {
                out.push((from_dense(&g, v), m));
            }
        }
        _ if homogeneous_degree(&q, &vars).is_some() => {
            // homogeneous: factor q(.., 1) in one variable fewer, then homogenize each factor
            // (avoids the many cyclotomic Kronecker images of forms like x^20 - y^20)
            let last = vars[vars.len() - 1];
            let mut d = Poly::zero();
            for (m, c) in &q.terms {
                let mut m2 = m.clone();
                if last < m2.len() {
                    m2[last] = 0;
                }
                while m2.last() == Some(&0) {
                    m2.pop();
                }
                d.terms.insert(m2, c.clone());
            }
            let total = homogeneous_degree(&q, &vars).unwrap_or(0);
            let mut used = 0u64;
            for (g, m) in factor_int_poly(&d, ctx)? {
                let dg = homogeneous_top(&g, &vars);
                used += dg * m as u64;
                out.push((homogenize(&g, &vars, last, dg), m));
            }
            if total > used {
                out.push((Poly::generator(last, 1), (total - used) as usize));
            }
        }
        _ => {
            // square-free split by repeated gcd with derivatives is left to the recombination
            // (repeated factors are found again by exact division)
            let qp = poly_prim_pos(&q);
            out.extend(kronecker_factor(&qp, &vars, ctx)?);
        }
    }
    Ok(out)
}

fn mono_tdeg(m: &[u32], vars: &[usize]) -> u64 {
    vars.iter()
        .map(|&v| m.get(v).copied().unwrap_or(0) as u64)
        .sum()
}

/// Common total degree of all terms over `vars`, if `p` is homogeneous.
fn homogeneous_degree(p: &Poly, vars: &[usize]) -> Option<u64> {
    let mut it = p.terms.keys().map(|m| mono_tdeg(m, vars));
    let d = it.next()?;
    it.all(|e| e == d).then_some(d)
}

fn homogeneous_top(p: &Poly, vars: &[usize]) -> u64 {
    p.terms
        .keys()
        .map(|m| mono_tdeg(m, vars))
        .max()
        .unwrap_or(0)
}

/// Multiply each term by `last^(d - tdeg)`.
fn homogenize(p: &Poly, vars: &[usize], last: usize, d: u64) -> Poly {
    let mut out = Poly::zero();
    for (m, c) in &p.terms {
        let mut m2 = m.clone();
        if m2.len() <= last {
            m2.resize(last + 1, 0);
        }
        m2[last] += (d - mono_tdeg(m, vars)) as u32;
        while m2.last() == Some(&0) {
            m2.pop();
        }
        out.terms.insert(m2, c.clone());
    }
    poly_prim_pos(&out)
}

/// Lead coefficient in lex order.
fn lead(p: &Poly) -> Number {
    p.terms
        .iter()
        .next_back()
        .map(|(_, c)| c.clone())
        .unwrap_or_else(Number::zero)
}

/// constant * prod(f_i^m_i) = p, factors primitive with positive lead.
fn factor_poly(p: &Poly, ctx: &Context) -> R<(Number, Vec<(Poly, usize)>)> {
    if p.is_constant() {
        return Ok((p.constant_value().unwrap_or_else(Number::zero), Vec::new()));
    }
    // clear denominators: p = (1/l) * pz with integer pz
    let mut l = UBig::ONE;
    for c in p.terms.values() {
        let den = c.re.denominator().clone();
        let g = ugcd(&l, &den);
        l = &l * &den / g;
    }
    let pz = p.scale(&Number::real(RBig::from(IBig::from(l))));
    let factors = factor_int_poly(&pz, ctx)?;
    let mut lc = Number::one();
    for (f, m) in &factors {
        for _ in 0..*m {
            lc = lc.mul(&lead(f));
        }
    }
    let c = lead(p)
        .checked_div(&lc)
        .ok_or_else(|| invalid("Internal error in factor (constant)."))?;
    Ok((c, factors))
}

// ====================================================================== Expr level

fn free_symbol_names(e: &Expr, out: &mut Vec<String>) {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(s) => {
                if !out.iter().any(|o| o == s.as_ref()) {
                    out.push(s.to_string());
                }
            }
            Node::Add(v) | Node::Mul(v) | Node::Fn(_, v) | Node::Logic(_, v) => {
                stack.extend(v.iter().cloned());
            }
            Node::Pow(a, b) | Node::Rel(_, a, b) => {
                stack.push(a.clone());
                stack.push(b.clone());
            }
            _ => {}
        }
    }
}

fn number_factors(n: &Number, ctx: &Context) -> R<Vec<Expr>> {
    if !n.is_real() || n.is_zero() {
        return Ok(vec![Expr::num(n.clone())]);
    }
    let mut out = Vec::new();
    if n.is_negative() {
        out.push(Expr::int(-1));
    }
    let num = n.re.numerator().unsigned_abs();
    let den = n.re.denominator().clone();
    for p in factor_integer(&num, ctx)? {
        out.push(Expr::num(Number::from_ibig(IBig::from(p))));
    }
    for p in factor_integer(&den, ctx)? {
        out.push(Expr::num(Number::real(RBig::from_parts(IBig::ONE, p))));
    }
    if out.is_empty() {
        out.push(Expr::int(1));
    }
    Ok(out)
}

/// Factor order: total degree, then the coefficients of f(-x) from the lowest power of the main
/// variable up (x is the first generator present). This reproduces the doc page's orders
/// `[x - 1, x + 1, x^2 + x + 1, x^2 - x + 1]` and `[x - y, x + y, x^2 + x*y + y^2, x^2 - x*y + y^2]`.
/// Main variable of a factor list: the first generator present in any factor. One value per sort
/// keeps the order total.
fn factor_main(fs: &[(Poly, usize)]) -> usize {
    fs.iter()
        .flat_map(|(p, _)| p.terms.keys())
        .filter_map(|m| m.iter().position(|&e| e > 0))
        .min()
        .unwrap_or(0)
}

fn factor_cmp(a: &Poly, b: &Poly, v: usize) -> Ordering {
    let tdeg = |p: &Poly| {
        p.terms
            .keys()
            .map(|m| m.iter().map(|&e| e as u64).sum::<u64>())
            .max()
            .unwrap_or(0)
    };
    // bare generators (x, y, sin(x)) first, in generator order
    let gen_index = |p: &Poly| -> Option<usize> {
        if p.terms.len() != 1 {
            return None;
        }
        let (m, c) = p.terms.iter().next()?;
        let k = m.iter().position(|&e| e > 0)?;
        (c.is_one() && m[k] == 1 && m.iter().filter(|&&e| e > 0).count() == 1).then_some(k)
    };
    match (gen_index(a), gen_index(b)) {
        (Some(x), Some(y)) => return x.cmp(&y),
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        (None, None) => {}
    }
    let o = tdeg(a).cmp(&tdeg(b));
    if o != Ordering::Equal {
        return o;
    }
    let signed = |p: &Poly, m: &Vec<u32>| -> RBig {
        match p.terms.get(m) {
            Some(c) if m.get(v).copied().unwrap_or(0) % 2 == 1 => -c.re.clone(),
            Some(c) => c.re.clone(),
            None => RBig::ZERO,
        }
    };
    let mut monos: Vec<&Vec<u32>> = a.terms.keys().chain(b.terms.keys()).collect();
    monos.sort();
    monos.dedup();
    for m in monos {
        let o = signed(a, m).cmp(&signed(b, m));
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

fn has_any_var(e: &Expr, vars: &[String]) -> bool {
    let mut names = Vec::new();
    free_symbol_names(e, &mut names);
    names.iter().any(|n| vars.contains(n))
}

/// Factors of one scalar expression as a row of sym values (constant first).
pub fn factor_expr(e: &Expr, vars: Option<&[String]>, ctx: &Context) -> R<Vec<Expr>> {
    if let Some(n) = e.as_number() {
        return number_factors(n, ctx);
    }
    let mut names = Vec::new();
    free_symbol_names(e, &mut names);
    names.sort();
    let (ne, de) = poly::numden_expr(e, ctx)?;
    let mut gens = Gens::with(&names.iter().map(|n| Expr::sym(n)).collect::<Vec<_>>());
    let np = poly::to_poly(&ne, &mut gens, ctx)?;
    let dp = poly::to_poly(&de, &mut gens, ctx)?;
    let real = np
        .terms
        .values()
        .chain(dp.terms.values())
        .all(|c| c.is_real());
    if !real {
        // factoring over Q(i) is not supported: the expression is its own factor
        return Ok(vec![e.clone()]);
    }
    let (cn, mut fnum) = factor_poly(&np, ctx)?;
    let (cd, mut fden) = factor_poly(&dp, ctx)?;
    let c = cn
        .checked_div(&cd)
        .ok_or_else(|| invalid("Division by zero."))?;
    if c.is_zero() {
        return Ok(vec![Expr::int(0)]);
    }
    let vn = factor_main(&fnum);
    let vd = factor_main(&fden);
    fnum.sort_by(|a, b| factor_cmp(&a.0, &b.0, vn));
    fden.sort_by(|a, b| factor_cmp(&a.0, &b.0, vd));
    let lim = &ctx.limits;
    let mut rest: Vec<Expr> = Vec::new();
    let mut extra: Vec<Expr> = Vec::new();
    for (f, m) in &fnum {
        let fe = poly::from_poly(f, &gens, ctx)?;
        for _ in 0..*m {
            if vars.is_some_and(|v| !has_any_var(&fe, v)) {
                extra.push(fe.clone());
            } else {
                rest.push(fe.clone());
            }
        }
    }
    for (f, m) in &fden {
        let fe = try_pow(&poly::from_poly(f, &gens, ctx)?, &Expr::int(-1), lim)?;
        for _ in 0..*m {
            if vars.is_some_and(|v| !has_any_var(&fe, v)) {
                extra.push(fe.clone());
            } else {
                rest.push(fe.clone());
            }
        }
    }
    let mut out = Vec::new();
    if !extra.is_empty() {
        let mut all = vec![Expr::num(c)];
        all.extend(extra);
        out.push(try_mul_all(&all, lim)?);
    } else if !c.is_one() {
        out.push(Expr::num(c));
    }
    out.extend(rest);
    if out.is_empty() {
        out.push(Expr::int(1));
    }
    Ok(out)
}

fn arg_text(a: &Arg) -> Option<&str> {
    match a {
        Arg::Text(t) => Some(t.as_str()),
        _ => None,
    }
}

/// `F = factor(x)`, `factor(x, vars)`, `factor(..., 'FactorMode', 'rational')`.
pub fn factor_fn(args: &[Arg], nargout: usize, ctx: &Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if nargout > 1 {
        return Err(invalid("Too many output arguments."));
    }
    let mut rest: Vec<&Arg> = Vec::new();
    let mut k = 1;
    while k < args.len() {
        if let Some(t) = arg_text(&args[k]) {
            if t.eq_ignore_ascii_case("FactorMode") {
                let mode = args.get(k + 1).and_then(arg_text).ok_or_else(|| {
                    invalid("FactorMode must be 'rational', 'real', 'complex' or 'full'.")
                })?;
                if !mode.eq_ignore_ascii_case("rational") {
                    let known = ["real", "complex", "full"];
                    if known.iter().any(|m| mode.eq_ignore_ascii_case(m)) {
                        return Err(invalid("FactorMode is not supported yet."));
                    }
                    return Err(invalid(
                        "FactorMode must be 'rational', 'real', 'complex' or 'full'.",
                    ));
                }
                k += 2;
                continue;
            }
            return Err(invalid(&format!("Unknown option '{t}'.")));
        }
        rest.push(&args[k]);
        k += 1;
    }
    if rest.len() > 1 {
        return Err(invalid("Too many input arguments."));
    }
    let x = to_sym(&args[0], ctx)?;
    if !x.is_scalar() {
        return Err(invalid("Input must be a scalar."));
    }
    let vars = match rest.first() {
        Some(a) => {
            let v = to_sym(a, ctx)?;
            let mut names = Vec::new();
            for e in v.data.iter() {
                match e.node() {
                    Node::Sym(s) => names.push(s.to_string()),
                    _ => {
                        return Err(invalid(
                            "Second argument must be a vector of symbolic variables.",
                        ));
                    }
                }
            }
            Some(names)
        }
        None => None,
    };
    let e = x.data[0].clone();
    let fs = factor_expr(&e, vars.as_deref(), ctx)?;
    let n = fs.len();
    Ok(vec![Arg::Sym(SymArray::from_vec(fs, &[1, n])?)])
}

/// Product of a factor list (for tests and callers that need the round trip).
pub fn product(fs: &[Expr], ctx: &Context) -> R<Expr> {
    try_mul_all(fs, &ctx.limits)
}
