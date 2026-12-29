//! Exact profiled Gaussian marginal likelihood, optimized in log parameters
//! by deterministic BFGS with Armijo backtracking. Cholesky solves are used
//! throughout for all linear systems and prediction uncertainty.
use super::*;
use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::cholesky::llt::factor::{cholesky_in_place, cholesky_in_place_scratch};
use faer::linalg::matmul::matmul;
use faer::linalg::matmul::triangular::{BlockStructure, matmul as triangular_matmul};
use faer::linalg::triangular_solve::{
    solve_lower_triangular_in_place, solve_upper_triangular_in_place,
};
use faer::prelude::{Reborrow, ReborrowMut};
use faer::{Accum, MatMut, MatRef, Par};
use nalgebra::Dyn;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kernel {
    SquaredExponential,
    Exponential,
    Matern32,
    Matern52,
    RationalQuadratic,
}
impl Kernel {
    fn from_name(name: &str) -> Self {
        match name {
            "squaredexponential" => Self::SquaredExponential,
            "exponential" => Self::Exponential,
            "matern32" => Self::Matern32,
            "matern52" => Self::Matern52,
            _ => Self::RationalQuadratic,
        }
    }
    fn needs_distance_sqrt(self) -> bool {
        matches!(self, Self::Exponential | Self::Matern32 | Self::Matern52)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Gp {
    x: Matrix,
    kernel: String,
    basis: String,
    parameters: Vec<f64>,
    sigma: f64,
    beta: DVector<f64>,
    alpha: DVector<f64>,
    /// Lower-triangular Cholesky factor L of K = L L' in column-major order.
    l_factor: Vec<f64>,
    /// Whitened basis matrix U_H = L^-1 H in column-major order (n x bcols).
    u_h: Vec<f64>,
    basis_chol: Option<Cholesky<f64, Dyn>>,
    loglik: f64,
}

struct Eval {
    objective: f64,
    gradient: DVector<f64>,
    beta: DVector<f64>,
    alpha: DVector<f64>,
    l_factor: Vec<f64>,
    u_h: Vec<f64>,
    basis_chol: Option<Cholesky<f64, Dyn>>,
    parameters: Vec<f64>,
    sigma: f64,
}

/// Training data and the terms that do not depend on the hyperparameters.
struct Problem<'a> {
    x: &'a Matrix,
    opts: &'a GpOptions,
    kernel: Kernel,
    lower: f64,
    bcols: usize,
    /// Column-major `[H, y]` template (`n x (bcols + 1)`).
    hy_template: Vec<f64>,
    /// Squared distances of the lower triangle, packed by columns.
    distances: Vec<f64>,
    /// Euclidean distances of the lower triangle for kernels that need `sqrt(d2)`.
    dist_r: Vec<f64>,
    /// Maximum squared distance in `distances`.
    d2_max: f64,
}

/// Reusable scratch buffers across likelihood trials and gradient evaluations.
struct Workspace {
    l_buf: Vec<f64>,
    z_buf: Vec<f64>,
    w_buf: Vec<f64>,
    /// Packed lower-triangle signal covariance (or exponential base `b` for Matern32/52).
    k_sig: Vec<f64>,
    /// Packed `ln_1p(z)` for rational quadratic when `z_max >= 1e-3`.
    log_t: Vec<f64>,
    hy_buf: Vec<f64>,
    alpha_buf: Vec<f64>,
    chol_mem: MemBuffer,
}
impl Workspace {
    fn new(n: usize, bcols: usize, rq: bool) -> Self {
        let req = cholesky_in_place_scratch::<f64>(n, Par::Seq, Default::default());
        let tri = n * (n + 1) / 2;
        Self {
            l_buf: vec![0.0; n * n],
            z_buf: vec![0.0; n * n],
            w_buf: vec![0.0; n * n],
            k_sig: vec![0.0; tri],
            log_t: if rq { vec![0.0; tri] } else { Vec::new() },
            hy_buf: vec![0.0; n * (bcols + 1)],
            alpha_buf: vec![0.0; n],
            chol_mem: MemBuffer::new(req),
        }
    }
}

/// A factored point of the likelihood whose gradient is not evaluated yet, so
/// that a rejected line-search point costs one Cholesky factorization only.
struct Trial {
    objective: f64,
    w_norm2: f64,
    beta: DVector<f64>,
    basis_chol: Option<Cholesky<f64, Dyn>>,
    l: f64,
    a: f64,
    sf: f64,
    sigma: f64,
    small_z: bool,
}

fn basis(q: &[f64], name: &str) -> DVector<f64> {
    match name {
        "none" => DVector::zeros(0),
        "linear" => {
            DVector::from_iterator(q.len() + 1, std::iter::once(1.).chain(q.iter().copied()))
        }
        _ => DVector::from_element(1, 1.),
    }
}

#[inline(always)]
fn rq_shape_small(z: f64) -> f64 {
    z * z * (-0.5 + z * (2. / 3. + z * (-3. / 4. + z * (4. / 5. + z * (-5. / 6. + z * (6. / 7.))))))
}

// Return covariance and derivatives with respect to log(length), log(shape),
// log(signal). The shape component is zero outside rational quadratic.
#[cfg(test)]
fn covariance(d2: f64, kernel: &str, l: f64, a: f64, sf: f64) -> (f64, f64, f64) {
    let u = d2 / (l * l);
    let variance = sf * sf;
    match kernel {
        "squaredexponential" => {
            let k = variance * (-u / 2.).exp();
            (k, k * u, 0.)
        }
        "exponential" => {
            let r = u.sqrt();
            let k = variance * (-r).exp();
            (k, k * r, 0.)
        }
        "matern32" => {
            let z = 3f64.sqrt() * u.sqrt();
            let b = variance * (-z).exp();
            (b * (1. + z), b * z * z, 0.)
        }
        "matern52" => {
            let z = 5f64.sqrt() * u.sqrt();
            let b = variance * (-z).exp();
            (b * (1. + z + z * z / 3.), b * z * z * (1. + z) / 3., 0.)
        }
        _ => {
            let z = u / (2. * a);
            let log_t = z.ln_1p();
            let k = variance * (-a * log_t).exp();
            let inv_1pz = 1. / (1. + z);
            // d log(k) / d log(a) = a * (z/(1+z) - log1p(z)).
            // The difference starts at -z^2/2: evaluating it directly loses
            // relative accuracy as RQ approaches the squared exponential.
            let shape = if z < 1e-3 {
                rq_shape_small(z)
            } else {
                z * inv_1pz - log_t
            };
            (k, k * u * inv_1pz, k * a * shape)
        }
    }
}

const BLOCK_SMALL: usize = 16;
const BLOCK: usize = 32;
const LOG_LIMIT: f64 = 30.;

/// Overwrite the lower-triangular `b` with the solution Z of L Z = b by blocked
/// forward substitution. Z is lower triangular too, so only the columns up to
/// the current block take part: about n^3/3 operations, mostly in `matmul`.
fn solve_lower_half(e: &Engine, l: MatRef<'_, f64>, mut b: MatMut<'_, f64>) -> Result<()> {
    let n = l.nrows();
    let block = if n <= 96 { BLOCK_SMALL } else { BLOCK };
    let mut start = 0;
    while start < n {
        e.check_cancel()?;
        let end = (start + block).min(n);
        let l_diag = l.submatrix(start, start, end - start, end - start);
        let active = b.rb_mut().subcols_mut(0, end);
        let (_, rest) = active.split_at_row_mut(start);
        let (mut panel, mut below) = rest.split_at_row_mut(end - start);
        solve_lower_triangular_in_place(l_diag, panel.rb_mut(), Par::Seq);
        if end < n {
            let l_below = l.submatrix(end, start, n - end, end - start);
            matmul(
                below.rb_mut(),
                Accum::Add,
                l_below,
                panel.rb(),
                -1.0,
                Par::Seq,
            );
        }
        start = end;
    }
    Ok(())
}

impl<'a> Problem<'a> {
    fn new(e: &Engine, x: &'a Matrix, y: &[f64], opts: &'a GpOptions, lower: f64) -> Result<Self> {
        let n = y.len();
        let kernel = Kernel::from_name(&opts.kernel);
        let needs_r = kernel.needs_distance_sqrt();
        let tri = n * (n + 1) / 2;
        let mut distances = Vec::with_capacity(tri);
        let mut dist_r = if needs_r {
            Vec::with_capacity(tri)
        } else {
            Vec::new()
        };
        let mut d2_max = 0.0_f64;
        let cols = x.cols();
        let xdata = x.data();
        for j in 0..n {
            if j.is_multiple_of(32) {
                e.check_cancel()?;
            }
            for i in j..n {
                let mut d2 = 0.0;
                for c in 0..cols {
                    let diff = xdata[i + c * n] - xdata[j + c * n];
                    d2 += diff * diff;
                }
                if d2 > d2_max {
                    d2_max = d2;
                }
                distances.push(d2);
                if needs_r {
                    dist_r.push(d2.sqrt());
                }
            }
        }
        let bcols = basis(&row(x, 0), &opts.basis).len();
        let mut hy_template = vec![0.0; n * (bcols + 1)];
        for j in 0..bcols {
            let col = &mut hy_template[j * n..(j + 1) * n];
            if j == 0 {
                col.fill(1.0);
            } else {
                col.copy_from_slice(&xdata[(j - 1) * n..j * n]);
            }
        }
        hy_template[bcols * n..(bcols + 1) * n].copy_from_slice(y);
        Ok(Self {
            x,
            opts,
            kernel,
            lower,
            bcols,
            hy_template,
            distances,
            dist_r,
            d2_max,
        })
    }

    /// Factor the covariance and return the negative log likelihood.
    fn trial(&self, e: &Engine, theta: &DVector<f64>, ws: &mut Workspace) -> Result<Trial> {
        e.check_cancel()?;
        if theta.iter().any(|x| !x.is_finite() || x.abs() > LOG_LIMIT) {
            return Err("fitrgp: hyperparameter outside numerical range".into());
        }
        let rq = self.kernel == Kernel::RationalQuadratic;
        let l = theta[0].exp();
        let a = if rq { theta[1].exp() } else { 1. };
        let sf_index = if rq { 2 } else { 1 };
        let sf = theta[sf_index].exp();
        let sigma = self.lower + theta[sf_index + 1].exp();
        let n = ws.alpha_buf.len();
        let variance = sf * sf;
        let sigma2 = sigma * sigma;
        let inv_l2 = 1.0 / (l * l);
        let mut small_z = false;

        // Only the lower triangle of `ws.l_buf` is filled: the factorization
        // and triangular solves never read above the diagonal. Signal terms are
        // saved in `ws.k_sig` (and `ws.log_t` for RQ) so accepted trials compute
        // derivatives without redundant transcendental calls.
        let mut idx = 0usize;
        match self.kernel {
            Kernel::SquaredExponential => {
                let c = -0.5 * inv_l2;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let col = &mut ws.l_buf[j * n..(j + 1) * n];
                    ws.k_sig[idx] = variance;
                    col[j] = variance + sigma2;
                    idx += 1;
                    let len = n - j - 1;
                    let ds = &self.distances[idx..idx + len];
                    let ks = &mut ws.k_sig[idx..idx + len];
                    let cs = &mut col[j + 1..n];
                    for t in 0..len {
                        let v = variance * (ds[t] * c).exp();
                        ks[t] = v;
                        cs[t] = v;
                    }
                    idx += len;
                }
            }
            Kernel::RationalQuadratic => {
                let inv_2a_l2 = inv_l2 / (2.0 * a);
                // When every entry has z < 1e-3, the degree-6 Horner series for
                // ln_1p(z)/z is accurate to full f64 precision (< 0.5 ulp) and
                // eliminates both ln_1p calls and branches in the gradient.
                small_z = self.d2_max * inv_2a_l2 < 1e-3;
                if small_z {
                    let neg_half_inv_l2 = -0.5 * inv_l2;
                    for j in 0..n {
                        if j.is_multiple_of(32) {
                            e.check_cancel()?;
                        }
                        let col = &mut ws.l_buf[j * n..(j + 1) * n];
                        ws.k_sig[idx] = variance;
                        col[j] = variance + sigma2;
                        idx += 1;
                        let len = n - j - 1;
                        let ds = &self.distances[idx..idx + len];
                        let ks = &mut ws.k_sig[idx..idx + len];
                        let cs = &mut col[j + 1..n];
                        for t in 0..len {
                            let d2 = ds[t];
                            let z = d2 * inv_2a_l2;
                            let poly = 1.0
                                + z * (-0.5 + z * (1. / 3. + z * (-0.25 + z * (0.2 - z / 6.0))));
                            let v = variance * (d2 * neg_half_inv_l2 * poly).exp();
                            ks[t] = v;
                            cs[t] = v;
                        }
                        idx += len;
                    }
                } else {
                    for j in 0..n {
                        if j.is_multiple_of(32) {
                            e.check_cancel()?;
                        }
                        let col = &mut ws.l_buf[j * n..(j + 1) * n];
                        ws.k_sig[idx] = variance;
                        ws.log_t[idx] = 0.0;
                        col[j] = variance + sigma2;
                        idx += 1;
                        let len = n - j - 1;
                        let ds = &self.distances[idx..idx + len];
                        let ks = &mut ws.k_sig[idx..idx + len];
                        let lts = &mut ws.log_t[idx..idx + len];
                        let cs = &mut col[j + 1..n];
                        for t in 0..len {
                            let z = ds[t] * inv_2a_l2;
                            let lt = z.ln_1p();
                            let v = variance * (-a * lt).exp();
                            lts[t] = lt;
                            ks[t] = v;
                            cs[t] = v;
                        }
                        idx += len;
                    }
                }
            }
            Kernel::Exponential => {
                let neg_inv_l = -1.0 / l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let col = &mut ws.l_buf[j * n..(j + 1) * n];
                    ws.k_sig[idx] = variance;
                    col[j] = variance + sigma2;
                    idx += 1;
                    let len = n - j - 1;
                    let rs = &self.dist_r[idx..idx + len];
                    let ks = &mut ws.k_sig[idx..idx + len];
                    let cs = &mut col[j + 1..n];
                    for t in 0..len {
                        let v = variance * (rs[t] * neg_inv_l).exp();
                        ks[t] = v;
                        cs[t] = v;
                    }
                    idx += len;
                }
            }
            Kernel::Matern32 => {
                let scale = 3f64.sqrt() / l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let col = &mut ws.l_buf[j * n..(j + 1) * n];
                    ws.k_sig[idx] = variance;
                    col[j] = variance + sigma2;
                    idx += 1;
                    let len = n - j - 1;
                    let rs = &self.dist_r[idx..idx + len];
                    let bs = &mut ws.k_sig[idx..idx + len];
                    let cs = &mut col[j + 1..n];
                    for t in 0..len {
                        let z = rs[t] * scale;
                        let b = variance * (-z).exp();
                        bs[t] = b;
                        cs[t] = b * (1.0 + z);
                    }
                    idx += len;
                }
            }
            Kernel::Matern52 => {
                let scale = 5f64.sqrt() / l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let col = &mut ws.l_buf[j * n..(j + 1) * n];
                    ws.k_sig[idx] = variance;
                    col[j] = variance + sigma2;
                    idx += 1;
                    let len = n - j - 1;
                    let rs = &self.dist_r[idx..idx + len];
                    let bs = &mut ws.k_sig[idx..idx + len];
                    let cs = &mut col[j + 1..n];
                    for t in 0..len {
                        let z = rs[t] * scale;
                        let b = variance * (-z).exp();
                        bs[t] = b;
                        cs[t] = b * (1.0 + z + z * z / 3.0);
                    }
                    idx += len;
                }
            }
        }

        cholesky_in_place(
            MatMut::from_column_major_slice_mut(&mut ws.l_buf, n, n),
            Default::default(),
            Par::Seq,
            MemStack::new(&mut ws.chol_mem),
            Default::default(),
        )
        .map_err(|_| "fitrgp: covariance is not positive definite")?;

        // Solve L [U_H, u_y] = [H, y] with a single forward substitution.
        // Then H' K^-1 H = U_H' U_H, H' K^-1 y = U_H' u_y, and
        // (y - H beta)' K^-1 (y - H beta) = ||u_y - U_H beta||^2.
        ws.hy_buf.copy_from_slice(&self.hy_template);
        let lref = MatRef::from_column_major_slice(&ws.l_buf, n, n);
        solve_lower_triangular_in_place(
            lref,
            MatMut::from_column_major_slice_mut(&mut ws.hy_buf, n, self.bcols + 1),
            Par::Seq,
        );
        let (u_h, u_y) = ws.hy_buf.split_at(self.bcols * n);
        ws.alpha_buf.copy_from_slice(u_y);
        let (beta, basis_chol) = if self.bcols > 0 {
            let mut gram = DMatrix::zeros(self.bcols, self.bcols);
            let mut rhs = DVector::zeros(self.bcols);
            for c1 in 0..self.bcols {
                let col1 = &u_h[c1 * n..(c1 + 1) * n];
                rhs[c1] = col1.iter().zip(u_y).map(|(a, b)| a * b).sum();
                for c2 in c1..self.bcols {
                    let col2 = &u_h[c2 * n..(c2 + 1) * n];
                    let dot: f64 = col1.iter().zip(col2).map(|(a, b)| a * b).sum();
                    gram[(c2, c1)] = dot;
                    gram[(c1, c2)] = dot;
                }
            }
            let bc = gram
                .cholesky()
                .ok_or("fitrgp: basis matrix is rank deficient")?;
            let beta = bc.solve(&rhs);
            for c in 0..self.bcols {
                let bv = beta[c];
                let col = &u_h[c * n..(c + 1) * n];
                for (v, &x) in ws.alpha_buf.iter_mut().zip(col) {
                    *v -= x * bv;
                }
            }
            (beta, Some(bc))
        } else {
            (DVector::zeros(0), None)
        };
        let w_norm2: f64 = ws.alpha_buf.iter().map(|v| v * v).sum();
        let mut log_det = 0.0;
        for i in 0..n {
            log_det += ws.l_buf[i + i * n].ln();
        }
        let objective = 0.5 * w_norm2 + log_det + 0.5 * n as f64 * (2. * std::f64::consts::PI).ln();
        if !objective.is_finite() {
            return Err("fitrgp: nonfinite marginal likelihood".into());
        }
        Ok(Trial {
            objective,
            w_norm2,
            beta,
            basis_chol,
            l,
            a,
            sf,
            sigma,
            small_z,
        })
    }

    /// Evaluate the marginal-likelihood gradient at the most recently factored
    /// `trial` stored in `ws`.
    ///
    /// d/dp = (tr(K^-1 dK) - alpha' dK alpha) / 2.
    /// Linear systems (`alpha`, `U_H`, `beta`) are solved strictly via Cholesky
    /// triangular solves. For the gradient trace terms across all kernel
    /// parameters, we compute the lower triangle Z = L^-1 (n^3/3) and
    /// W = Z' Z (n^3/3, lower triangle only), so every parameter's trace inner
    /// product <W - alpha alpha', dK_p> / 2 costs O(n^2) with zero matrix
    /// allocations.
    ///
    /// For the signal parameter log(sf), dK = 2 (K - sigma^2 I). When sf >= sigma,
    /// the exact identity (n - sigma^2 tr(W)) - (||w||^2 - sigma^2 ||alpha||^2)
    /// avoids O(sf^2 / sigma^2) cancellation; when sf < sigma, the direct inner
    /// product <W - alpha alpha', 2 K_sig> / 2 avoids O(sigma^2 / sf^2)
    /// cancellation.
    fn with_gradient(
        &self,
        e: &Engine,
        trial: Trial,
        ws: &mut Workspace,
        reuse_l: Vec<f64>,
        reuse_u_h: Vec<f64>,
    ) -> Result<Eval> {
        e.check_cancel()?;
        let n = ws.alpha_buf.len();
        let lref = MatRef::from_column_major_slice(&ws.l_buf, n, n);
        // Back-solve L' alpha = w (ws.alpha_buf currently holds w = u_y - U_H beta).
        solve_upper_triangular_in_place(
            lref.transpose(),
            MatMut::from_column_major_slice_mut(&mut ws.alpha_buf, n, 1),
            Par::Seq,
        );
        let alpha_norm2: f64 = ws.alpha_buf.iter().map(|v| v * v).sum();

        ws.z_buf.fill(0.0);
        for i in 0..n {
            ws.z_buf[i + i * n] = 1.0;
        }
        solve_lower_half(
            e,
            lref,
            MatMut::from_column_major_slice_mut(&mut ws.z_buf, n, n),
        )?;
        let zref = MatRef::from_column_major_slice(&ws.z_buf, n, n);
        triangular_matmul(
            MatMut::from_column_major_slice_mut(&mut ws.w_buf, n, n),
            BlockStructure::TriangularLower,
            Accum::Replace,
            zref.transpose(),
            BlockStructure::TriangularUpper,
            zref,
            BlockStructure::TriangularLower,
            1.0,
            Par::Seq,
        );

        let mut tr_kinv = 0.0;
        for i in 0..n {
            tr_kinv += ws.w_buf[i + i * n];
        }
        let rq = self.kernel == Kernel::RationalQuadratic;
        let sf_index = if rq { 2 } else { 1 };
        let mut gradient = DVector::zeros(sf_index + 2);
        let sigma2 = trial.sigma * trial.sigma;
        let noise_scale = 2.0 * trial.sigma * (trial.sigma - self.lower);
        gradient[sf_index + 1] = 0.5 * noise_scale * (tr_kinv - alpha_norm2);

        let use_sf_identity = trial.sf >= trial.sigma;
        if use_sf_identity {
            gradient[sf_index] =
                (n as f64 - sigma2 * tr_kinv) - (trial.w_norm2 - sigma2 * alpha_norm2);
        }

        let mut g_l = 0.0;
        let mut g_a = 0.0;
        let mut g_sf = 0.0;
        let mut idx = 0usize;
        match self.kernel {
            Kernel::SquaredExponential => {
                let inv_l2 = 1.0 / (trial.l * trial.l);
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let aj = ws.alpha_buf[j];
                    if !use_sf_identity {
                        g_sf += (ws.w_buf[j + j * n] - aj * aj) * ws.k_sig[idx];
                    }
                    idx += 1;
                    let len = n - j - 1;
                    let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                    let als = &ws.alpha_buf[j + 1..n];
                    let ks = &ws.k_sig[idx..idx + len];
                    let ds = &self.distances[idx..idx + len];
                    if use_sf_identity {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * ks[t];
                            g_l += q * ds[t];
                        }
                    } else {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * ks[t];
                            g_l += q * ds[t];
                            g_sf += 2.0 * q;
                        }
                    }
                    idx += len;
                }
                g_l *= inv_l2;
            }
            Kernel::RationalQuadratic => {
                let inv_l2 = 1.0 / (trial.l * trial.l);
                let a = trial.a;
                let inv_2a = 1.0 / (2.0 * a);
                let inv_2a_l2 = inv_l2 * inv_2a;
                if trial.small_z && use_sf_identity {
                    for j in 0..n {
                        if j.is_multiple_of(32) {
                            e.check_cancel()?;
                        }
                        let aj = ws.alpha_buf[j];
                        idx += 1;
                        let len = n - j - 1;
                        let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                        let als = &ws.alpha_buf[j + 1..n];
                        let ks = &ws.k_sig[idx..idx + len];
                        let ds = &self.distances[idx..idx + len];
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * ks[t];
                            let d2 = ds[t];
                            let z = d2 * inv_2a_l2;
                            g_l += q * (d2 / (1.0 + z));
                            g_a += q * rq_shape_small(z);
                        }
                        idx += len;
                    }
                    g_l *= inv_l2;
                    g_a *= a;
                } else {
                    for j in 0..n {
                        if j.is_multiple_of(32) {
                            e.check_cancel()?;
                        }
                        let aj = ws.alpha_buf[j];
                        if !use_sf_identity {
                            g_sf += (ws.w_buf[j + j * n] - aj * aj) * ws.k_sig[idx];
                        }
                        idx += 1;
                        let len = n - j - 1;
                        let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                        let als = &ws.alpha_buf[j + 1..n];
                        let ks = &ws.k_sig[idx..idx + len];
                        let ds = &self.distances[idx..idx + len];
                        if trial.small_z {
                            for t in 0..len {
                                let q = (wcol[t] - als[t] * aj) * ks[t];
                                let d2 = ds[t];
                                let z = d2 * inv_2a_l2;
                                g_l += q * (d2 * inv_l2 / (1.0 + z));
                                g_a += q * rq_shape_small(z);
                                if !use_sf_identity {
                                    g_sf += 2.0 * q;
                                }
                            }
                        } else {
                            let lts = &ws.log_t[idx..idx + len];
                            for t in 0..len {
                                let q = (wcol[t] - als[t] * aj) * ks[t];
                                let u = ds[t] * inv_l2;
                                let z = u * inv_2a;
                                let inv_1pz = 1.0 / (1.0 + z);
                                let shape = if z < 1e-3 {
                                    rq_shape_small(z)
                                } else {
                                    z * inv_1pz - lts[t]
                                };
                                g_l += q * (u * inv_1pz);
                                g_a += q * shape;
                                if !use_sf_identity {
                                    g_sf += 2.0 * q;
                                }
                            }
                        }
                        idx += len;
                    }
                    g_a *= a;
                }
            }
            Kernel::Exponential => {
                let inv_l = 1.0 / trial.l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let aj = ws.alpha_buf[j];
                    if !use_sf_identity {
                        g_sf += (ws.w_buf[j + j * n] - aj * aj) * ws.k_sig[idx];
                    }
                    idx += 1;
                    let len = n - j - 1;
                    let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                    let als = &ws.alpha_buf[j + 1..n];
                    let ks = &ws.k_sig[idx..idx + len];
                    let rs = &self.dist_r[idx..idx + len];
                    if use_sf_identity {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * ks[t];
                            g_l += q * rs[t];
                        }
                    } else {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * ks[t];
                            g_l += q * rs[t];
                            g_sf += 2.0 * q;
                        }
                    }
                    idx += len;
                }
                g_l *= inv_l;
            }
            Kernel::Matern32 => {
                let scale = 3f64.sqrt() / trial.l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let aj = ws.alpha_buf[j];
                    if !use_sf_identity {
                        g_sf += (ws.w_buf[j + j * n] - aj * aj) * ws.k_sig[idx];
                    }
                    idx += 1;
                    let len = n - j - 1;
                    let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                    let als = &ws.alpha_buf[j + 1..n];
                    let bs = &ws.k_sig[idx..idx + len];
                    let rs = &self.dist_r[idx..idx + len];
                    if use_sf_identity {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * bs[t];
                            let z = rs[t] * scale;
                            g_l += q * (z * z);
                        }
                    } else {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * bs[t];
                            let z = rs[t] * scale;
                            g_l += q * (z * z);
                            g_sf += 2.0 * q * (1.0 + z);
                        }
                    }
                    idx += len;
                }
            }
            Kernel::Matern52 => {
                let scale = 5f64.sqrt() / trial.l;
                for j in 0..n {
                    if j.is_multiple_of(32) {
                        e.check_cancel()?;
                    }
                    let aj = ws.alpha_buf[j];
                    if !use_sf_identity {
                        g_sf += (ws.w_buf[j + j * n] - aj * aj) * ws.k_sig[idx];
                    }
                    idx += 1;
                    let len = n - j - 1;
                    let wcol = &ws.w_buf[j * n + j + 1..j * n + n];
                    let als = &ws.alpha_buf[j + 1..n];
                    let bs = &ws.k_sig[idx..idx + len];
                    let rs = &self.dist_r[idx..idx + len];
                    if use_sf_identity {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * bs[t];
                            let z = rs[t] * scale;
                            g_l += q * (z * z * (1.0 + z) / 3.0);
                        }
                    } else {
                        for t in 0..len {
                            let q = (wcol[t] - als[t] * aj) * bs[t];
                            let z = rs[t] * scale;
                            let z2 = z * z;
                            g_l += q * (z2 * (1.0 + z) / 3.0);
                            g_sf += 2.0 * q * (1.0 + z + z2 / 3.0);
                        }
                    }
                    idx += len;
                }
            }
        }
        gradient[0] = g_l;
        if rq {
            gradient[1] = g_a;
        }
        if !use_sf_identity {
            gradient[sf_index] = g_sf;
        }

        if gradient.iter().any(|x| !x.is_finite()) {
            return Err("fitrgp: nonfinite marginal likelihood".into());
        }

        // Swap the factored L out of `ws.l_buf` into `Eval` to avoid copying.
        let mut l_factor = reuse_l;
        if l_factor.len() != ws.l_buf.len() {
            l_factor.resize(ws.l_buf.len(), 0.0);
        }
        std::mem::swap(&mut l_factor, &mut ws.l_buf);
        let mut u_h = reuse_u_h;
        u_h.clear();
        u_h.extend_from_slice(&ws.hy_buf[..self.bcols * n]);

        Ok(Eval {
            objective: trial.objective,
            gradient,
            beta: trial.beta,
            alpha: DVector::from_column_slice(&ws.alpha_buf),
            l_factor,
            u_h,
            basis_chol: trial.basis_chol,
            parameters: if rq {
                vec![trial.l, trial.a, trial.sf]
            } else {
                vec![trial.l, trial.sf]
            },
            sigma: trial.sigma,
        })
    }

    fn into_gp(self, eval: Eval) -> Gp {
        Gp {
            x: self.x.clone(),
            kernel: self.opts.kernel.clone(),
            basis: self.opts.basis.clone(),
            parameters: eval.parameters,
            sigma: eval.sigma,
            beta: eval.beta,
            alpha: eval.alpha,
            l_factor: eval.l_factor,
            u_h: eval.u_h,
            basis_chol: eval.basis_chol,
            loglik: -eval.objective,
        }
    }

    #[cfg(test)]
    fn evaluate(&self, e: &Engine, theta: &DVector<f64>) -> Result<Eval> {
        let n = self.x.rows();
        let mut ws = Workspace::new(n, self.bcols, self.kernel == Kernel::RationalQuadratic);
        let trial = self.trial(e, theta, &mut ws)?;
        self.with_gradient(e, trial, &mut ws, Vec::new(), Vec::new())
    }
}

pub(super) fn train(e: &Engine, x: &Matrix, y: &[f64], opts: &GpOptions) -> Result<Gp> {
    let n = x.rows();
    if n > 512 {
        return Err("fitrgp: exact training is limited to 512 observations".into());
    }
    size(e, "fitrgp", n, n.saturating_mul(12) + x.cols() + 10)?;
    let (_, scales) = means_scales(x);
    let ym = y.iter().sum::<f64>() / n as f64;
    let sd = (y.iter().map(|v| (v - ym).powi(2)).sum::<f64>() / n.saturating_sub(1).max(1) as f64)
        .sqrt();
    let lower = (0.01 * sd).max(1e-12);
    let rq = opts.kernel == "rationalquadratic";
    let default_l = scales.iter().sum::<f64>() / scales.len() as f64;
    let default_sf = (sd / 2f64.sqrt()).max(1e-6);
    let parameters = opts.parameters.clone().unwrap_or_else(|| {
        if rq {
            vec![default_l, 1., default_sf]
        } else {
            vec![default_l, default_sf]
        }
    });
    if parameters.len() != if rq { 3 } else { 2 } {
        return Err("fitrgp: wrong number of KernelParameters".into());
    }
    let initial_sigma = opts.sigma.unwrap_or(default_sf).max(lower + 1e-3);
    let mut theta = DVector::from_iterator(
        parameters.len() + 1,
        parameters
            .iter()
            .map(|x| x.ln())
            .chain(std::iter::once((initial_sigma - lower).ln())),
    );
    let problem = Problem::new(e, x, y, opts, lower)?;
    let mut ws = Workspace::new(n, problem.bcols, rq);
    let initial = problem.trial(e, &theta, &mut ws)?;
    let mut current = problem.with_gradient(e, initial, &mut ws, vec![0.0; n * n], Vec::new())?;
    let mut spare_l = vec![0.0; n * n];
    let mut spare_u_h = Vec::with_capacity(problem.bcols * n);
    let d = theta.len();
    let mut hessian = DMatrix::identity(d, d);
    let mut evaluations = 1usize;
    // Scale the first search by the gradient norm; subsequent initial steps
    // use the previous objective decrease. This prevents a unit first step
    // from jumping into the flat zero-length-scale likelihood basin.
    let mut previous_objective = current.objective + current.gradient.norm() / 2.;
    // `hessian` holds a BFGS inverse-Hessian estimate once a curvature update
    // was accepted; it is the identity after a start or a reset.
    let mut quasi_newton = false;
    for _ in 0..500 {
        e.check_cancel()?;
        if current.gradient.amax() < 2e-8 {
            return Ok(problem.into_gp(current));
        }
        let mut direction = -&hessian * &current.gradient;
        // At the lower noise bound, only the other components can descend
        // further. A single outward component used to stall the entire fit.
        let noise = d - 1;
        if theta[noise] == -LOG_LIMIT && direction[noise] < 0. {
            direction[noise] = 0.;
        }
        if direction.dot(&current.gradient) >= 0. {
            hessian = DMatrix::identity(d, d);
            quasi_newton = false;
            direction = -&current.gradient;
        }
        let slope = direction.dot(&current.gradient);
        let mut step = (1.01 * 2. * (current.objective - previous_objective) / slope).min(1.);
        if step <= 0. || !step.is_finite() {
            step = 1.;
        }
        // A decrease smaller than `floor` (about 450 ulps of the objective)
        // cannot be told apart from rounding in the Cholesky log-determinant
        // and quadratic form, so the line search stops there instead of
        // halving until the trial point equals the current one.
        let floor = 1e-13 * current.objective.abs().max(1.);
        let mut accepted = None;
        for _ in 0..48 {
            let mut next_theta = &theta + step * &direction;
            let mut decrease = -step * slope;
            // Use the projected step for both Armijo and the BFGS update.
            if next_theta[noise] < -LOG_LIMIT {
                next_theta[noise] = -LOG_LIMIT;
                decrease = current.gradient.dot(&(&theta - &next_theta));
            }
            if decrease < floor || next_theta == theta {
                break;
            }
            evaluations += 1;
            if evaluations > 3000
                || (evaluations as u64)
                    .saturating_mul(n as u64)
                    .saturating_mul(n as u64)
                    .saturating_mul(n as u64)
                    .saturating_mul(d as u64)
                    > 40_000_000_000
            {
                return Err("fitrgp: exact likelihood optimization work limit exceeded".into());
            }
            if let Ok(trial) = problem.trial(e, &next_theta, &mut ws)
                && trial.objective <= current.objective - 1e-4 * decrease
                && let Ok(next) = problem.with_gradient(
                    e,
                    trial,
                    &mut ws,
                    std::mem::take(&mut spare_l),
                    std::mem::take(&mut spare_u_h),
                )
            {
                accepted = Some((next_theta, next));
                break;
            }
            // A failed point is a rejected step unless the user cancelled.
            e.check_cancel()?;
            step *= 0.5;
        }
        let Some((next_theta, next)) = accepted else {
            // No step gives a measurable decrease. Converged to working
            // precision when the gradient is small, or when the full step
            // predicts a decrease -slope = g'Hg (H is the BFGS estimate, or
            // the identity after a reset) below 2.2e-9 relative to the
            // objective: the function-decrease test of L-BFGS-B at its default
            // factr = 1e7, which scikit-learn's GP fit also stops on. With
            // Sigma at its lower bound and a long length scale the covariance
            // is ill-conditioned, the objective is only known to about 1e-10
            // relative, and the gradient cannot fall below roughly 1e-4.
            if current.gradient.amax() < 2e-6 || -slope <= 2.2e-9 * current.objective.abs().max(1.)
            {
                return Ok(problem.into_gp(current));
            }
            if quasi_newton {
                hessian = DMatrix::identity(d, d);
                quasi_newton = false;
                previous_objective = current.objective;
                continue;
            }
            return Err("fitrgp: likelihood line search did not converge".into());
        };
        let s = &next_theta - &theta;
        let change = &next.gradient - &current.gradient;
        let sy = s.dot(&change);
        if sy > 1e-12 * s.norm() * change.norm() {
            let rho = 1. / sy;
            let identity = DMatrix::identity(d, d);
            let factor = &identity - rho * &s * change.transpose();
            hessian = &factor * hessian * factor.transpose() + rho * &s * s.transpose();
            quasi_newton = true;
        } else {
            hessian = DMatrix::identity(d, d);
            quasi_newton = false;
        }
        let objective_change = (next.objective - current.objective).abs();
        previous_objective = current.objective;
        theta = next_theta;
        spare_l = current.l_factor;
        spare_u_h = current.u_h;
        current = next;
        if objective_change < 1e-13 && current.gradient.amax() < 2e-6 {
            return Ok(problem.into_gp(current));
        }
    }
    Err("fitrgp: marginal likelihood optimization did not converge".into())
}

impl Gp {
    pub(super) fn bytes(&self) -> usize {
        let n = self.x.rows();
        (self.x.len()
            + n * n
            + self.u_h.len()
            + self.beta.len()
            + self.alpha.len()
            + self.beta.len().pow(2))
            * 8
            + 256
    }
    pub(super) fn mean(&self, q: &[f64]) -> f64 {
        self.prediction(q, false).0
    }
    pub(super) fn predict(&self, q: &[f64]) -> (f64, f64) {
        self.prediction(q, true)
    }
    fn prediction(&self, q: &[f64], uncertainty: bool) -> (f64, f64) {
        let kernel = Kernel::from_name(&self.kernel);
        let rq = kernel == Kernel::RationalQuadratic;
        let l = self.parameters[0];
        let a = if rq { self.parameters[1] } else { 1. };
        let sf = *self.parameters.last().unwrap();
        let variance = sf * sf;
        let inv_l2 = 1.0 / (l * l);
        let inv_l = 1.0 / l;
        let inv_2a_l2 = inv_l2 / (2.0 * a);
        let n = self.x.rows();
        let xdata = self.x.data();
        let alpha = self.alpha.as_slice();

        let eval_k = |i: usize| -> f64 {
            let mut d2 = 0.0;
            for (j, &qv) in q.iter().enumerate() {
                let diff = qv - xdata[i + j * n];
                d2 += diff * diff;
            }
            match kernel {
                Kernel::SquaredExponential => variance * (-0.5 * d2 * inv_l2).exp(),
                Kernel::Exponential => variance * (-(d2.sqrt()) * inv_l).exp(),
                Kernel::Matern32 => {
                    let z = 3f64.sqrt() * d2.sqrt() * inv_l;
                    variance * (-z).exp() * (1.0 + z)
                }
                Kernel::Matern52 => {
                    let z = 5f64.sqrt() * d2.sqrt() * inv_l;
                    variance * (-z).exp() * (1.0 + z + z * z / 3.0)
                }
                Kernel::RationalQuadratic => variance * (-a * (d2 * inv_2a_l2).ln_1p()).exp(),
            }
        };

        let basis_mean = match self.basis.as_str() {
            "none" => 0.0,
            "linear" => {
                let b = self.beta.as_slice();
                let mut m = b[0];
                for (j, &qv) in q.iter().enumerate() {
                    m += qv * b[j + 1];
                }
                m
            }
            _ => self.beta[0],
        };

        if !uncertainty {
            let mut k_dot_alpha = 0.0;
            for (i, &weight) in alpha.iter().enumerate() {
                k_dot_alpha += eval_k(i) * weight;
            }
            return (basis_mean + k_dot_alpha, 0.);
        }

        let mut kv = Vec::with_capacity(n);
        let mut k_dot_alpha = 0.0;
        for (i, &weight) in alpha.iter().enumerate() {
            let ki = eval_k(i);
            k_dot_alpha += ki * weight;
            kv.push(ki);
        }
        let mean = basis_mean + k_dot_alpha;

        // Solve L v = k; then k' K^-1 k = ||v||^2 and (K^-1 H)' k = U_H' v.
        let lref = MatRef::from_column_major_slice(&self.l_factor, n, n);
        solve_lower_triangular_in_place(
            lref,
            MatMut::from_column_major_slice_mut(&mut kv, n, 1),
            Par::Seq,
        );
        let v_norm2: f64 = kv.iter().map(|v| v * v).sum();
        let mut variance = variance + self.sigma * self.sigma - v_norm2;
        if let Some(c) = &self.basis_chol {
            let mut residual_basis = basis(q, &self.basis);
            for col in 0..residual_basis.len() {
                let uh_col = &self.u_h[col * n..(col + 1) * n];
                let dot: f64 = uh_col.iter().zip(&kv).map(|(a, b)| a * b).sum();
                residual_basis[col] -= dot;
            }
            variance += residual_basis.dot(&c.solve(&residual_basis));
        }
        (mean, variance.max(0.).sqrt())
    }
    pub(super) fn property(&self, e: &Engine, name: &str) -> Result<Value> {
        match name {
            "Beta" => value(self.beta.len(), 1, self.beta.as_slice().to_vec()),
            "Sigma" => value(1, 1, vec![self.sigma]),
            "LogLikelihood" => value(1, 1, vec![self.loglik]),
            "KernelInformation" => {
                let names = if self.kernel == "rationalquadratic" {
                    vec!["LengthScale".into(), "Alpha".into(), "SigmaF".into()]
                } else {
                    vec!["LengthScale".into(), "SigmaF".into()]
                };
                structure(
                    e,
                    vec![
                        (
                            "Name",
                            Value::Text(
                                match self.kernel.as_str() {
                                    "squaredexponential" => "SquaredExponential",
                                    "exponential" => "Exponential",
                                    "matern32" => "Matern32",
                                    "matern52" => "Matern52",
                                    _ => "RationalQuadratic",
                                }
                                .into(),
                            ),
                        ),
                        (
                            "KernelParameters",
                            value(self.parameters.len(), 1, self.parameters.clone())?,
                        ),
                        ("KernelParameterNames", strings(e, &names)?),
                    ],
                )
            }
            _ => Err(format!("RegressionGP: unknown property '{name}'")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitrgp_rational_quadratic_gradient_matches_differences() {
        // The 60 observations of docs/tasks/2026-11-12-fitrgp-rq.m.
        let mut state = 1121u32;
        let mut uniform = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (f64::from(state) / 4294967296. - 0.5) * 4.
        };
        let mut data = vec![0.; 120];
        let mut y = Vec::new();
        for i in 0..60 {
            let a = uniform();
            let b = uniform();
            let noise = uniform() * 0.0125;
            data[i] = a;
            data[i + 60] = b;
            y.push(3. * a - 2. * b + 0.5 * a * b + noise);
        }
        let x = Matrix::from_column_vec(60, 2, data).unwrap();
        let mean = y.iter().sum::<f64>() / 60.;
        let lower = 0.01 * (y.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 59.).sqrt();
        let e = Engine::default();
        let opts = GpOptions {
            kernel: "rationalquadratic".into(),
            basis: "constant".into(),
            sigma: None,
            parameters: None,
        };
        // Independent mpmath values resolve the small alpha derivative too:
        // central differences cannot resolve its relative error as alpha -> infinity.
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/ml_regression.json"
        )))
        .unwrap();
        let reference = fixtures
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "rq_kernel_high_precision")
            .unwrap();
        let values = &reference["values"];
        let tolerance = reference["tolerance"].as_f64().unwrap();
        for i in 0..values["d2"].as_array().unwrap().len() {
            let input = |key: &str| values[key][i].as_f64().unwrap();
            let (k, dl, da) = covariance(
                input("d2"),
                "rationalquadratic",
                input("length"),
                input("shape"),
                input("signal"),
            );
            for (name, actual) in [("k", k), ("dl", dl), ("da", da)] {
                let expected = input(name);
                assert!(
                    (actual - expected).abs() <= tolerance * expected.abs(),
                    "mpmath case {i} {name}: {actual:e} vs {expected:e}"
                );
            }
        }
        // Unit length and signal keep the covariance well conditioned enough
        // to resolve central differences at h=1e-5, including large alpha.
        let problem = Problem::new(&e, &x, &y, &opts, lower).unwrap();
        let mut ws = Workspace::new(60, problem.bcols, true);
        for alpha in [1_f64, 1e3, 1e6, 1e8] {
            let theta = DVector::from_vec(vec![0., alpha.ln(), 0., (0.1 - lower).ln()]);
            let analytic = problem.evaluate(&e, &theta).unwrap().gradient;
            let mut differences = DVector::zeros(4);
            for j in 0..4 {
                let mut plus = theta.clone();
                let mut minus = theta.clone();
                plus[j] += 1e-5;
                minus[j] -= 1e-5;
                let obj_plus = problem.trial(&e, &plus, &mut ws).unwrap().objective;
                let obj_minus = problem.trial(&e, &minus, &mut ws).unwrap().objective;
                differences[j] = (obj_plus - obj_minus) / 2e-5;
            }
            let relative =
                (&analytic - &differences).amax() / analytic.amax().max(differences.amax()).max(1.);
            eprintln!(
                "alpha={alpha:e} gradient relative error={relative:e}; analytic={analytic:?}; differences={differences:?}"
            );
            assert!(
                relative < 1e-6,
                "alpha={alpha:e}: relative gradient error {relative:e}"
            );
            for j in 0..4 {
                let scale = analytic[j].abs().max(differences[j].abs()).max(1.);
                assert!(
                    (analytic[j] - differences[j]).abs() < 1e-6 * scale,
                    "alpha={alpha:e}, component {j}: analytic {} vs differences {}",
                    analytic[j],
                    differences[j]
                );
            }
        }
    }

    #[test]
    fn fitrgp_gradient_matches_full_solves_across_blocks() {
        // The structured gradient must equal tr(K^-1 dK) from full Cholesky
        // solves for every kernel, below, at and above the block sizes, and on
        // both sides of the signal/noise crossover (sf >= sigma and sf < sigma).
        let e = Engine::default();
        for n in [
            2,
            BLOCK_SMALL - 1,
            BLOCK_SMALL,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            2 * BLOCK + 5,
        ] {
            let data: Vec<f64> = (0..n).map(|i| 6. * i as f64 / n as f64 - 3.).collect();
            let y: Vec<f64> = data
                .iter()
                .map(|v| v.sin() + 0.1 * (9. * v).cos())
                .collect();
            let x = Matrix::from_column_vec(n, 1, data).unwrap();
            for kernel in [
                "squaredexponential",
                "exponential",
                "matern32",
                "matern52",
                "rationalquadratic",
            ] {
                let opts = GpOptions {
                    kernel: kernel.into(),
                    basis: "constant".into(),
                    sigma: None,
                    parameters: None,
                };
                for (sf, extra) in [(1.2_f64, 0.2_f64), (0.05_f64, 0.8_f64)] {
                    let (l, a, lower) = (0.8_f64, 1.5_f64, 0.01_f64);
                    let mut theta = vec![l.ln(), sf.ln(), extra.ln()];
                    let rq = kernel == "rationalquadratic";
                    if rq {
                        theta.insert(1, a.ln());
                    }
                    let problem = Problem::new(&e, &x, &y, &opts, lower).unwrap();
                    let eval = problem.evaluate(&e, &DVector::from_vec(theta)).unwrap();
                    let entry = |i: usize, j: usize| {
                        let d2 = (x.data()[i] - x.data()[j]).powi(2);
                        covariance(d2, kernel, l, if rq { a } else { 1. }, sf)
                    };
                    let mut k_full = DMatrix::from_fn(n, n, |i, j| entry(i, j).0);
                    let sigma = lower + extra;
                    for i in 0..n {
                        k_full[(i, i)] += sigma * sigma;
                    }
                    let chol = k_full.cholesky().unwrap();
                    let mut full = vec![DMatrix::from_fn(n, n, |i, j| entry(i, j).1)];
                    if rq {
                        full.push(DMatrix::from_fn(n, n, |i, j| entry(i, j).2));
                    }
                    full.push(DMatrix::from_fn(n, n, |i, j| 2. * entry(i, j).0));
                    full.push(DMatrix::identity(n, n) * (2. * sigma * extra));
                    assert_eq!(eval.gradient.len(), full.len());
                    for (j, dk) in full.iter().enumerate() {
                        let trace = chol.solve(dk).trace();
                        let quadratic = eval.alpha.dot(&(dk * &eval.alpha));
                        let expected = 0.5 * (trace - quadratic);
                        let scale = trace.abs().max(quadratic.abs()).max(1.);
                        assert!(
                            (eval.gradient[j] - expected).abs() <= 1e-11 * scale,
                            "{kernel} n={n} sf={sf} component {j}: {} vs {expected}",
                            eval.gradient[j]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn fitrgp_cancellation_stops_every_stage() {
        let e = Engine::default();
        let x = Matrix::from_column_vec(3, 1, vec![0., 1., 2.]).unwrap();
        let y = [0., 1., 0.5];
        let opts = GpOptions {
            kernel: "squaredexponential".into(),
            basis: "constant".into(),
            sigma: None,
            parameters: None,
        };
        let theta = DVector::from_vec(vec![0., 0., -1.]);
        let problem = Problem::new(&e, &x, &y, &opts, 0.01).unwrap();
        let mut ws = Workspace::new(3, problem.bcols, false);
        let trial = problem.trial(&e, &theta, &mut ws).unwrap();
        e.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            problem
                .with_gradient(&e, trial, &mut ws, Vec::new(), Vec::new())
                .is_err()
        );
        assert!(problem.trial(&e, &theta, &mut ws).is_err());
        assert!(Problem::new(&e, &x, &y, &opts, 0.01).is_err());
        assert!(train(&e, &x, &y, &opts).is_err());
    }
}
