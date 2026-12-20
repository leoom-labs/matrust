//! Implicitly restarted Lanczos in the B inner product. Shifted QR filters
//! the unwanted Ritz values without discarding the Lanczos recurrence.
//! Two-pass reorthogonalization protects clustered/repeated eigenvalues;
//! only n*p storage and a p*p tridiagonal problem are dense.
use super::eigs::{Sigma, parse_sigma, scalar_of, struct_flag};
use super::{Mat, sym, text_arg};
use crate::engine::{Engine, Execution, Value, sparse_solve::EigsFactor};
use crate::sparse::{SparseMatrix, SparseValues};
use crate::{Array, Matrix, Result};

fn real_sparse(v: &Value) -> Option<&SparseMatrix> {
    match v {
        Value::Container(Array::Sparse(s)) if !s.is_logical() => Some(s),
        _ => None,
    }
}

// FEM assembly can differ in its last few bits across the diagonal. Each pair a(r,c), a(c,r) may
// differ by 32 eps times the larger max |entry| of columns r and c (entries that cancel to near 0
// keep their row's rounding, varpoissoneigen); one large entry elsewhere does not loosen the test.
// Then the symmetric part is used consistently for products/solves.
fn symmetric(engine: &Engine, a: &SparseMatrix) -> Result<Option<SparseMatrix>> {
    engine.check_cancel()?;
    // Bound transpose and (for near symmetry) averaging scratch
    // before building any CSC temporaries, including their index storage.
    engine.preflight_elements(
        a.nnz()
            .saturating_mul(12)
            .saturating_add(a.cols().saturating_mul(6)),
    )?;
    if (0..a.nnz()).any(|i| !a.value(i).is_finite()) {
        return Ok(None);
    }
    let t = a.transpose()?;
    let colmax: Vec<f64> = (0..a.cols())
        .map(|c| a.column(c).map(|i| a.value(i).abs()).fold(0., f64::max))
        .collect();
    let mut exact = true;
    for c in 0..a.cols() {
        let (mut i, ie) = (a.column(c).start, a.column(c).end);
        let (mut j, je) = (t.column(c).start, t.column(c).end);
        while i < ie || j < je {
            let ri = if i < ie { a.rowidx()[i] } else { usize::MAX };
            let rj = if j < je { t.rowidx()[j] } else { usize::MAX };
            let (v, w) = if ri < rj {
                i += 1;
                (a.value(i - 1), 0.)
            } else if rj < ri {
                j += 1;
                (0., t.value(j - 1))
            } else {
                i += 1;
                j += 1;
                (a.value(i - 1), t.value(j - 1))
            };
            if v != w {
                exact = false;
                let r = ri.min(rj);
                if (v - w).abs() > 32. * f64::EPSILON * colmax[r].max(colmax[c]) {
                    return Ok(None);
                }
            }
        }
    }
    if exact {
        Ok(Some(a.clone()))
    } else {
        Ok(Some(
            a.map(|x| x * 0.5, false)
                .add(&t.map(|x| x * 0.5, false), 1.)?,
        ))
    }
}

pub(super) fn dispatch(
    engine: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    let Some(a) = args.first().and_then(real_sparse) else {
        return Ok(None);
    };
    let n = a.rows();
    // Dense QZ is O(n^3) and slow past a few hundred rows (n=961: 26 s, varpoissoneigen); only tiny inputs stay dense.
    if n != a.cols() || n <= 500 {
        return Ok(None);
    }
    let mut rest = &args[1..];
    let mut b = None;
    if let Some(first) = rest.first() {
        if let Some(s) = real_sparse(first) {
            if s.rows() != n || s.cols() != n {
                return Ok(None);
            }
            b = Some(s);
            rest = &rest[1..];
        } else if matches!(first, Value::Matrix(m) if m.rows() == 0 && m.cols() == 0) {
            rest = &rest[1..];
        } else if matches!(first, Value::Matrix(m) if m.len() != 1) {
            return Ok(None);
        }
    }
    let k = rest
        .first()
        .map_or(Some(n.min(6) as f64), scalar_of)
        .unwrap_or(-1.);
    if !(k >= 1. && k.fract() == 0. && k < n as f64) {
        return Ok(None);
    }
    let k = k as usize;
    // Long algebraic aliases belong to this path only; dense behavior is unchanged.
    let sigma = match rest.get(1) {
        Some(v) => match text_arg(v).as_deref() {
            Some(t) if t.eq_ignore_ascii_case("largestalgebraic") => Sigma::La,
            Some(t) if t.eq_ignore_ascii_case("smallestalgebraic") => Sigma::Sa,
            _ => parse_sigma(v)?,
        },
        None => Sigma::Lm,
    };
    if !matches!(
        sigma,
        Sigma::Lm | Sigma::Sm | Sigma::La | Sigma::Sa | Sigma::Lr | Sigma::Sr | Sigma::Shift(_)
    ) {
        return Ok(None);
    }
    if rest.len() > 3 {
        return Err("Too many input arguments.".into());
    }
    let orig_a = a;
    let Some(a) = symmetric(engine, orig_a)? else {
        return Ok(None);
    };
    let orig_b = b;
    let b = match orig_b {
        Some(b) => match symmetric(engine, b)? {
            Some(b) => Some(b),
            None => return Ok(None),
        },
        None => None,
    };
    let mut bf = match &b {
        Some(b) => match EigsFactor::new(engine, b, true)? {
            Some(f) => Some(f),
            None => return Ok(None),
        },
        None => None,
    };
    let opts = rest.get(2);
    let option = |long, short, default| {
        opts.and_then(|o| struct_flag(o, long).or_else(|| struct_flag(o, short)))
            .unwrap_or(default)
    };
    // MATLAB documents opts.Tolerance (older name opts.tol); "Tol" is kept for scripts that used it here.
    let tol = opts
        .and_then(|o| {
            ["Tolerance", "Tol", "tol"]
                .iter()
                .find_map(|f| struct_flag(o, f))
        })
        .unwrap_or(1e-14);
    let maxit = option("MaxIterations", "maxit", 300.);
    if !tol.is_finite() || tol <= 0. {
        return Err("eigs: Tol must be finite and positive".into());
    }
    if !maxit.is_finite() || maxit < 1. || maxit.fract() != 0. || maxit > usize::MAX as f64 {
        return Err("eigs: MaxIterations must be a positive integer".into());
    }
    let p = (2 * k).max(20).min(n);
    // Include the basis, B*basis, and QR restart/output temporaries.
    let workspace = n
        .saturating_mul(p)
        .saturating_mul(10)
        .saturating_add(p.saturating_mul(p).saturating_mul(4));
    engine.preflight_elements(workspace)?;
    engine.charge(workspace)?;
    let shift = match sigma {
        Sigma::Sm => Some(0.),
        Sigma::Shift(s) => Some(s),
        _ => None,
    };
    if shift.is_some_and(|s| !s.is_finite()) {
        return Err("eigs: shift must be finite".into());
    }
    let mut inverse = match shift {
        Some(s) => {
            let shifted = if s == 0. {
                a.clone()
            } else {
                let identity;
                let mass = if let Some(b) = &b {
                    b
                } else {
                    identity = SparseMatrix::identity(n, n)?;
                    &identity
                };
                a.add(mass, -s)?
            };
            Some(EigsFactor::new(engine, &shifted, false)?.ok_or("eigs: factorization failed")?)
        }
        None => None,
    };
    let (d, vectors, converged, conv_count) = lanczos(
        engine,
        orig_a,
        &a,
        orig_b,
        b.as_ref(),
        &mut bf,
        &mut inverse,
        k,
        p,
        sigma,
        shift,
        tol,
        maxit as usize,
    )?;
    if !converged && count < 3 {
        let warn_args = [
            Value::Text("MATLAB:eigs:NotAllEigsConverged".into()),
            Value::Text("%s".into()),
            Value::Text(format!(
                "Only {conv_count} of the {k} requested eigenvalues converged."
            )),
        ];
        engine.lang_utils_call("warning", &warn_args, out)?;
    }
    if count < 2 {
        return Ok(Some(vec![Value::Matrix(Matrix::from_column_vec(k, 1, d)?)]));
    }
    let mut diagonal = vec![0.; k * k];
    for j in 0..k {
        diagonal[j * k + j] = d[j];
    }
    let mut output = vec![
        Value::Matrix(Matrix::from_column_vec(n, k, vectors)?),
        Value::Matrix(Matrix::from_column_vec(k, k, diagonal)?),
    ];
    if count >= 3 {
        output.push(Value::Matrix(Matrix::scalar(if converged {
            0.
        } else {
            1.
        })));
    }
    Ok(Some(output))
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn axpy(y: &mut [f64], alpha: f64, x: &[f64]) {
    for (y, x) in y.iter_mut().zip(x) {
        *y += alpha * x;
    }
}
fn product(a: &SparseMatrix, x: &[f64]) -> Vec<f64> {
    let mut y = vec![0.; a.rows()];
    let SparseValues::Double(values) = a.values() else {
        unreachable!()
    };
    for (j, &v) in x.iter().enumerate() {
        for z in a.column(j) {
            y[a.rowidx()[z]] += values[z] * v;
        }
    }
    y
}
fn mass_product(b: Option<&SparseMatrix>, x: &[f64]) -> Vec<f64> {
    b.map_or_else(|| x.to_vec(), |b| product(b, x))
}
fn random(n: usize, seed: &mut u64) -> Vec<f64> {
    (0..n)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed >> 11) as f64 / ((1u64 << 53) as f64) - 0.5
        })
        .collect()
}
fn orthogonalize_with_norm(
    mut x: Vec<f64>,
    b: Option<&SparseMatrix>,
    q: &[Vec<f64>],
    bq: &[Vec<f64>],
) -> Option<(Vec<f64>, Vec<f64>, f64)> {
    let mut bx = mass_product(b, &x);
    let before = dot(&x, &bx).max(0.).sqrt();
    for _ in 0..2 {
        for (v, bv) in q.iter().zip(bq) {
            let c = dot(v, &bx);
            axpy(&mut x, -c, v);
            axpy(&mut bx, -c, bv);
        }
    }
    // Refresh B*x after cancellation in Gram-Schmidt.
    bx = mass_product(b, &x);
    let norm = dot(&x, &bx).max(0.).sqrt();
    if !norm.is_finite() || norm <= 4. * f64::EPSILON * before {
        return None;
    }
    for v in &mut x {
        *v /= norm;
    }
    for v in &mut bx {
        *v /= norm;
    }
    Some((x, bx, norm))
}
fn orthogonalize(
    x: Vec<f64>,
    b: Option<&SparseMatrix>,
    q: &[Vec<f64>],
    bq: &[Vec<f64>],
) -> Option<(Vec<f64>, Vec<f64>)> {
    orthogonalize_with_norm(x, b, q, bq).map(|(x, bx, _)| (x, bx))
}
fn combine(basis: &[Vec<f64>], z: &Mat, col: usize) -> Vec<f64> {
    let mut x = vec![0.; basis[0].len()];
    for (i, v) in basis.iter().enumerate() {
        axpy(&mut x, z.at(i, col), v);
    }
    x
}
fn order(values: &[f64], sigma: Sigma) -> Vec<usize> {
    let key = |x: f64| match sigma {
        Sigma::Sm => x.abs(),
        Sigma::Shift(s) => (x - s).abs(),
        Sigma::Lm => -x.abs(),
        Sigma::La | Sigma::Lr => -x,
        Sigma::Sa | Sigma::Sr => x,
        _ => unreachable!(),
    };
    let mut indices: Vec<_> = (0..values.len()).collect();
    indices.sort_by(|&i, &j| {
        key(values[i])
            .total_cmp(&key(values[j]))
            .then(values[i].total_cmp(&values[j]))
    });
    indices
}

/// One implicit QR shift. Givens rotations preserve the tridiagonal
/// structure and cost O(p^2), including the accumulated basis rotation;
/// a full dense QR/product for every unwanted Ritz value would cost O(p^4)
/// per restart. Use the existing scaled LAPACK rotation kernel.
fn shifted_qr(t: &mut Mat, rotation: &mut Mat, shift: f64) {
    let p = t.rows;
    for i in 0..p {
        t.set(i, i, t.at(i, i) - shift);
    }
    let mut givens = Vec::with_capacity(p - 1);
    for j in 0..p - 1 {
        let (c, s, _) = super::dense::lartg(t.at(j, j), t.at(j + 1, j));
        givens.push((c, s));
        for col in 0..p {
            let (x, y) = (t.at(j, col), t.at(j + 1, col));
            t.set(j, col, c * x + s * y);
            t.set(j + 1, col, -s * x + c * y);
        }
    }
    for (j, (c, s)) in givens.into_iter().enumerate() {
        for row in 0..p {
            let (x, y) = (t.at(row, j), t.at(row, j + 1));
            t.set(row, j, c * x + s * y);
            t.set(row, j + 1, -s * x + c * y);
            let (x, y) = (rotation.at(row, j), rotation.at(row, j + 1));
            rotation.set(row, j, c * x + s * y);
            rotation.set(row, j + 1, -s * x + c * y);
        }
    }
    for i in 0..p {
        t.set(i, i, t.at(i, i) + shift);
    }
    for c in 0..p {
        for r in 0..c {
            let value = if c == r + 1 {
                0.5 * (t.at(r, c) + t.at(c, r))
            } else {
                0.
            };
            t.set(r, c, value);
            t.set(c, r, value);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn lanczos(
    engine: &mut Engine,
    orig_a: &SparseMatrix,
    a: &SparseMatrix,
    orig_b: Option<&SparseMatrix>,
    b: Option<&SparseMatrix>,
    bf: &mut Option<EigsFactor>,
    inverse: &mut Option<EigsFactor>,
    k: usize,
    p: usize,
    sigma: Sigma,
    shift: Option<f64>,
    tol: f64,
    maxit: usize,
) -> Result<(Vec<f64>, Vec<f64>, bool, usize)> {
    let n = a.rows();
    let a_norm = (0..n)
        .map(|j| orig_a.column(j).map(|z| orig_a.value(z).abs()).sum::<f64>())
        .fold(0., f64::max);
    let mut seed = 0x6a09e667f3bcc909;
    let (v, bv) =
        orthogonalize(random(n, &mut seed), b, &[], &[]).ok_or("eigs: initial basis breakdown")?;
    let mut q = vec![v];
    let mut bq = vec![bv];
    let mut h = Mat::zeros(p, p);
    let mut start = 0;
    for iteration in 0..maxit {
        let mut beta = 0.;
        for j in start..p {
            engine.check_cancel()?;
            let mut y = if inverse.is_some() {
                bq[j].clone()
            } else {
                product(a, &q[j])
            };
            if let Some(f) = inverse {
                f.solve(engine, &mut y)?;
            } else if let Some(f) = bf {
                f.solve(engine, &mut y)?;
            }
            h.set(j, j, dot(&bq[j], &y));
            let next = orthogonalize_with_norm(y, b, &q, &bq);
            let (v, bv) = if let Some((v, bv, norm)) = next {
                beta = norm;
                (v, bv)
            } else {
                // An invariant subspace may be only part of a repeated
                // eigenspace. Continue with an independent starting vector.
                beta = 0.;
                if j + 1 == n {
                    (vec![0.; n], vec![0.; n])
                } else {
                    orthogonalize(random(n, &mut seed), b, &q, &bq)
                        .ok_or("eigs: Lanczos basis breakdown")?
                }
            };
            if j + 1 < p {
                h.set(j, j + 1, beta);
                h.set(j + 1, j, beta);
            }
            q.push(v);
            bq.push(bv);
        }
        let (mu, z) = sym::syev(&h, true, false, &engine.lx3_cancelled())
            .map_err(|_| "eigs: projected eigensolve failed")?;
        let z = z.ok_or("eigs: projected vectors missing")?;
        let values: Vec<_> = mu
            .iter()
            .map(|&m| shift.map_or(m, |s| s + 1. / m))
            .collect();
        let selected = order(&values, sigma);
        // The Lanczos relation gives ||OP*v - mu*v||_B directly. As in
        // ARPACK, convergence is relative in the transformed problem.
        let nconv = selected[..k]
            .iter()
            .filter(|&&j| (beta * z.at(p - 1, j)).abs() <= tol * mu[j].abs().max(f64::MIN_POSITIVE))
            .count();
        if nconv == k || iteration + 1 == maxit {
            let mut d = Vec::with_capacity(k);
            let mut vectors = Vec::with_capacity(k);
            let mut bvectors = Vec::with_capacity(k);
            let mut converged = nconv == k;
            let mut conv_count = 0usize;
            for &j in &selected[..k] {
                engine.check_cancel()?;
                let v = combine(&q[..p], &z, j);
                let (mut v, mut bv) =
                    orthogonalize(v, b, &vectors, &bvectors).ok_or("eigs: Ritz basis breakdown")?;
                let av = product(orig_a, &v);
                let bv_orig = mass_product(orig_b, &v);
                let lambda = dot(&v, &av);
                let residual = av
                    .iter()
                    .zip(&bv_orig)
                    .map(|(a, b)| (a - lambda * b).powi(2))
                    .sum::<f64>()
                    .sqrt();
                let scale = dot(&av, &av).sqrt() + lambda.abs() * dot(&bv_orig, &bv_orig).sqrt();
                // A*v cannot resolve tol*lambda when lambda is tiny relative
                // to ||A||. Bound its rounding error separately from convergence.
                let roundoff = 128. * f64::EPSILON * a_norm * dot(&v, &v).sqrt();
                let ok = residual <= (tol * scale).max(roundoff);
                if ok {
                    conv_count += 1;
                }
                converged &= ok;
                let pivot = v
                    .iter()
                    .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .copied()
                    .unwrap_or(0.);
                if pivot < 0. {
                    for x in &mut v {
                        *x = -*x;
                    }
                    for x in &mut bv {
                        *x = -*x;
                    }
                }
                d.push(lambda);
                vectors.push(v);
                bvectors.push(bv);
            }
            if converged || iteration + 1 == maxit {
                let mut sorted: Vec<usize> = (0..d.len()).collect();
                super::eigs::sort_selected_real(&mut sorted, &d, sigma);
                let mut output = Vec::with_capacity(n * k);
                for &j in &sorted {
                    output.extend_from_slice(&vectors[j]);
                }
                return Ok((
                    sorted.iter().map(|&j| d[j]).collect(),
                    output,
                    converged,
                    conv_count.min(nconv),
                ));
            }
        }
        // ARPACK's adaptive retention: retain more Ritz values as wanted
        // pairs converge, leaving at least one expansion column.
        let keep = (k + nconv.min((p - k) / 2)).min(p - 1);
        let mut t = h.clone();
        let mut rotation = Mat::identity(p);
        for &j in &selected[keep..] {
            engine.check_cancel()?;
            shifted_qr(&mut t, &mut rotation, mu[j]);
        }
        let mut residual = combine(&q[..p], &rotation, keep);
        for x in &mut residual {
            *x *= t.at(keep, keep - 1);
        }
        axpy(&mut residual, beta * rotation.at(p - 1, keep - 1), &q[p]);
        let mut retained = Vec::with_capacity(p + 1);
        let mut bretained = Vec::with_capacity(p + 1);
        for j in 0..keep {
            engine.check_cancel()?;
            let v = combine(&q[..p], &rotation, j);
            bretained.push(mass_product(b, &v));
            retained.push(v);
        }
        let (v, bv, beta) = match orthogonalize_with_norm(residual, b, &retained, &bretained) {
            Some(next) => next,
            None => {
                let (v, bv) = orthogonalize(random(n, &mut seed), b, &retained, &bretained)
                    .ok_or("eigs: restart basis breakdown")?;
                (v, bv, 0.)
            }
        };
        retained.push(v);
        bretained.push(bv);
        h = Mat::zeros(p, p);
        for c in 0..keep {
            for r in c.saturating_sub(1)..(c + 2).min(keep) {
                h.set(r, c, t.at(r, c));
            }
        }
        h.set(keep, keep - 1, beta);
        h.set(keep - 1, keep, beta);
        q = retained;
        bq = bretained;
        start = keep;
    }
    unreachable!("positive MaxIterations validated by dispatch")
}
