//! Multivariate normal probability density (`mvnpdf`) and cumulative
//! distribution (`mvncdf`) functions.
//!
//! Algorithms (published mathematics only):
//! * `mvnpdf`: Cholesky factorization `Sigma = L L'` with forward substitution
//!   (never inverting `Sigma`) and diagonal-variance fast path.
//! * `mvncdf` `d = 1`: univariate normal CDF (`norm_cdf`), tail-safe difference.
//! * `mvncdf` `d = 2`: Drezner & Wesolowsky (1990) / Genz (2004), "Numerical
//!   computation of rectangular bivariate and trivariate normal and t
//!   probabilities", *Statistics and Computing* 14:251-260, Section 2.
//! * `mvncdf` `d = 3`: Genz (2004) Plackett identity for orthants and
//!   adaptive Gauss-Kronrod 1D conditioning over BVN for general rectangles.
//! * `mvncdf` `d = 4..=25`: Genz (1992) separation-of-variables (SV) with
//!   Genz & Bretz (2002) variable reordering and randomized Richtmyer lattice
//!   quasi-Monte-Carlo (tent-transformed, antithetic) with a fixed seed.
use std::f64::consts::TAU;

use super::families::{norm_cdf, norm_quantile};
use crate::{
    Array, Matrix, Result,
    engine::{Engine, Value},
};

const LN_2PI: f64 = 1.837_877_066_409_345_5;
const SQRT_2PI: f64 = 2.506_628_274_631_000_7;
const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;
const NON_SPD_ERR: &str = "SIGMA must be a square, symmetric, positive definite matrix.";
const NON_PSD_ERR: &str = "SIGMA must be a square, symmetric, positive semi-definite matrix.";
const MAX_MVNCDF_DIM: usize = 25;
const DEFAULT_ABSEPS: f64 = 1e-4;
const DEFAULT_MAX_EVALS: usize = 10_000_000;

/// 10 positive nodes and weights of 20-point Gauss-Legendre quadrature on [-1, 1].
const GL20_X: [f64; 10] = [
    0.076_526_521_133_497_33,
    0.227_785_851_141_645_08,
    0.373_706_088_715_419_56,
    0.510_867_001_950_827_1,
    0.636_053_680_726_515,
    0.746_331_906_460_150_8,
    0.839_116_971_822_218_8,
    0.912_234_428_251_326,
    0.963_971_927_277_913_8,
    0.993_128_599_185_094_9,
];
const GL20_W: [f64; 10] = [
    0.152_753_387_130_725_85,
    0.149_172_986_472_603_75,
    0.142_096_109_318_382_05,
    0.131_688_638_449_176_63,
    0.118_194_531_961_518_42,
    0.101_930_119_817_240_44,
    0.083_276_741_576_704_75,
    0.062_672_048_334_109_06,
    0.040_601_429_800_386_94,
    0.017_614_007_139_152_12,
];

/// 15-point Gauss-Kronrod (G7/K15) positive nodes (including 0) and weights on [-1, 1].
const GK15_X: [f64; 8] = [
    0.0,
    0.207_784_955_007_898_47,
    0.405_845_151_377_397_2,
    0.586_087_235_467_691_1,
    0.741_531_185_599_394_4,
    0.864_864_423_359_769_1,
    0.949_107_912_342_758_5,
    0.991_455_371_120_812_6,
];
const GK15_WK: [f64; 8] = [
    0.209_482_141_084_727_83,
    0.204_432_940_075_298_9,
    0.190_350_578_064_785_4,
    0.169_004_726_639_267_9,
    0.140_653_259_715_525_92,
    0.104_790_010_322_250_18,
    0.063_092_092_629_978_55,
    0.022_935_322_010_529_22,
];
const GK15_WG: [f64; 4] = [
    0.417_959_183_673_469_4,
    0.381_830_050_505_118_9,
    0.279_705_391_489_276_7,
    0.129_484_966_168_869_7,
];

/// First 25 primes for Richtmyer lattice generator `q_j = sqrt(p_j)`.
const PRIMES: [u32; 25] = [
    2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79, 83, 89, 97,
];

/// Prime lattice sizes for progressive QMC refinement.
const LATTICE_PRIMES: [usize; 22] = [
    31, 47, 73, 113, 173, 263, 397, 593, 907, 1361, 2053, 3079, 4621, 6947, 10_427, 15_641, 23_473,
    35_221, 52_837, 79_259, 118_891, 178_349,
];

/// Covariance representation after validation.
enum Covariance {
    /// Identity covariance (default).
    Identity,
    /// Diagonal variances `v_j > 0` of length `d`.
    Diagonal(Vec<f64>),
    /// Full `d x d` SPD covariance stored as lower-triangular Cholesky factor `L`
    /// (row-major `d x d`) and original symmetric covariance `sigma` (row-major `d x d`).
    Full {
        d: usize,
        chol: Vec<f64>,
        sigma: Vec<f64>,
    },
}

/// Read element `(r, c)` from a column-major `Matrix`.
#[inline]
fn mat_at(m: &Matrix, r: usize, c: usize) -> f64 {
    m.data()[r + c * m.rows()]
}

/// Extract row `r` (or row `0` if `m` has 1 row, or scalar broadcast if `1 x 1`) into `out`.
fn copy_row(m: &Matrix, r: usize, d: usize, out: &mut [f64]) {
    if m.rows() == 1 && m.cols() == 1 {
        let v = m.data()[0];
        out.fill(v);
    } else {
        let row = if m.rows() == 1 { 0 } else { r };
        for (c, slot) in out.iter_mut().enumerate().take(d) {
            *slot = mat_at(m, row, c);
        }
    }
}

/// Parse and validate `mu` against `(n, d)`. Returns `Option<Matrix>` (`None` means zero mean)
/// and the broadcast row count `n_out`.
fn parse_mu(
    engine: &Engine,
    who: &str,
    arg: Option<&Value>,
    n: usize,
    d: usize,
) -> Result<(Option<Matrix>, usize)> {
    let Some(val) = arg else {
        return Ok((None, n));
    };
    let m = engine.real_arg(who, val)?;
    if m.is_empty() {
        return Ok((None, n));
    }
    if m.is_nd() {
        return Err(format!("{who}: MU must be a 2-D matrix"));
    }
    if m.rows() == 1 && m.cols() == 1 {
        return Ok((Some(m), n));
    }
    if m.cols() != d {
        return Err(format!(
            "{who}: MU must have the same number of columns as X ({d})"
        ));
    }
    let n_out = if m.rows() == n || m.rows() == 1 {
        n
    } else if n == 1 {
        m.rows()
    } else {
        return Err(format!(
            "{who}: MU must be a 1-by-{d} vector or an {n}-by-{d} matrix"
        ));
    };
    Ok((Some(m), n_out))
}

fn parse_mu_point(
    engine: &Engine,
    who: &str,
    arg: Option<&Value>,
    n: usize,
    d: usize,
    column_point: bool,
) -> Result<(Option<Matrix>, usize)> {
    if column_point && let Some(value) = arg {
        let m = engine.real_arg(who, value)?;
        if !m.is_nd() && m.rows() == d && m.cols() == 1 {
            return Ok((Some(Matrix::from_column_vec(1, d, m.data().to_vec())?), n));
        }
    }
    parse_mu(engine, who, arg, n, d)
}

/// Lower-triangular Cholesky decomposition of row-major symmetric `a` (`d x d`).
/// Returns `None` if not strictly positive definite.
fn cholesky_lower(a: &[f64], d: usize) -> Option<Vec<f64>> {
    let mut max_diag = 0.0_f64;
    for i in 0..d {
        let v = a[i * d + i];
        if !v.is_finite() || v <= 0.0 {
            return None;
        }
        if v > max_diag {
            max_diag = v;
        }
    }
    let tol = (d as f64) * f64::EPSILON * max_diag;
    let mut l = vec![0.0; d * d];
    for i in 0..d {
        for j in 0..i {
            let mut sum = a[i * d + j];
            for k in 0..j {
                sum -= l[i * d + k] * l[j * d + k];
            }
            l[i * d + j] = sum / l[j * d + j];
        }
        let mut diag = a[i * d + i];
        for k in 0..i {
            diag -= l[i * d + k] * l[i * d + k];
        }
        if !diag.is_finite() || diag <= tol {
            return None;
        }
        l[i * d + i] = diag.sqrt();
    }
    Some(l)
}

/// Parse and validate `Sigma` for dimension `d`.
fn parse_sigma(engine: &Engine, who: &str, arg: Option<&Value>, d: usize) -> Result<Covariance> {
    let Some(val) = arg else {
        return Ok(Covariance::Identity);
    };
    let s = engine.real_arg(who, val)?;
    if s.is_empty() {
        return Ok(Covariance::Identity);
    }
    if s.is_nd() {
        return Err(format!("{who}: {NON_SPD_ERR}"));
    }
    // 1 x 1 scalar variance -> isotropic s * I_d
    if s.rows() == 1 && s.cols() == 1 {
        let v = s.data()[0];
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("{who}: {NON_SPD_ERR}"));
        }
        return Ok(Covariance::Diagonal(vec![v; d]));
    }
    // 1 x d row vector of diagonal variances
    if s.rows() == 1 && s.cols() == d {
        let mut diag = Vec::with_capacity(d);
        for c in 0..d {
            let v = mat_at(&s, 0, c);
            if !v.is_finite() || v <= 0.0 {
                return Err(format!("{who}: {NON_SPD_ERR}"));
            }
            diag.push(v);
        }
        return Ok(Covariance::Diagonal(diag));
    }
    // Must be d x d symmetric positive definite
    if s.rows() != d || s.cols() != d {
        return Err(format!("{who}: {NON_SPD_ERR}"));
    }
    let mut max_diag = 0.0_f64;
    for i in 0..d {
        let v = mat_at(&s, i, i);
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("{who}: {NON_SPD_ERR}"));
        }
        if v > max_diag {
            max_diag = v;
        }
    }
    let sym_tol = 100.0 * f64::EPSILON * max_diag.max(1.0);
    let mut sigma = vec![0.0; d * d];
    let mut all_off_zero = true;
    for i in 0..d {
        sigma[i * d + i] = mat_at(&s, i, i);
        for j in (i + 1)..d {
            let sij = mat_at(&s, i, j);
            let sji = mat_at(&s, j, i);
            if !sij.is_finite() || !sji.is_finite() || (sij - sji).abs() > sym_tol {
                return Err(format!("{who}: {NON_SPD_ERR}"));
            }
            let avg = 0.5 * (sij + sji);
            if avg != 0.0 {
                all_off_zero = false;
            }
            sigma[i * d + j] = avg;
            sigma[j * d + i] = avg;
        }
    }
    if all_off_zero {
        let diag = (0..d).map(|i| sigma[i * d + i]).collect();
        return Ok(Covariance::Diagonal(diag));
    }
    let Some(chol) = cholesky_lower(&sigma, d) else {
        return Err(format!("{who}: {NON_SPD_ERR}"));
    };
    Ok(Covariance::Full { d, chol, sigma })
}

// Treat a column as one point when covariance indicates its dimension (or defaults).
fn point_row(
    engine: &Engine,
    who: &str,
    x: Matrix,
    sigma: Option<&Value>,
) -> Result<(Matrix, bool)> {
    let n = x.rows();
    if n <= 1 || x.cols() != 1 {
        return Ok((x, false));
    }
    let transpose = match sigma {
        None => true,
        Some(v) => {
            let s = engine.real_arg(who, v)?;
            s.is_empty() || (s.rows() == n && s.cols() == n) || (s.rows() == 1 && s.cols() == n)
        }
    };
    if transpose {
        Ok((Matrix::from_column_vec(1, n, x.data().to_vec())?, true))
    } else {
        Ok((x, false))
    }
}

// ---------- mvnpdf ----------

/// `y = mvnpdf(X [, mu [, Sigma]])`
pub(super) fn mvnpdf(engine: &Engine, args: &[Value]) -> Result<Matrix> {
    let who = "mvnpdf";
    if args.is_empty() || args.len() > 3 {
        return Err(format!("{who}: expected 1 to 3 input arguments"));
    }
    let x = engine.real_arg(who, &args[0])?;
    if x.is_nd() {
        return Err(format!("{who}: X must be a 2-D matrix"));
    }
    let (x, column_point) = point_row(engine, who, x, args.get(2))?;
    let (n_x, d) = (x.rows(), x.cols());
    if d == 0 {
        return Matrix::from_column_vec(n_x, 1, vec![f64::NAN; n_x]);
    }
    let (mu, n_out) = parse_mu_point(engine, who, args.get(1), n_x, d, column_point)?;
    let cov = parse_sigma(engine, who, args.get(2), d)?;
    if n_out == 0 {
        return Matrix::from_column_vec(0, 1, Vec::new());
    }
    engine.preflight_elements(n_out)?;

    let log_norm = -0.5 * (d as f64) * LN_2PI
        - match &cov {
            Covariance::Identity => 0.0,
            Covariance::Diagonal(v) => 0.5 * v.iter().map(|&x| libm::log(x)).sum::<f64>(),
            Covariance::Full { d, chol, .. } => {
                (0..*d).map(|i| libm::log(chol[i * *d + i])).sum::<f64>()
            }
        };

    let mut x_row = vec![0.0; d];
    let mut mu_row = vec![0.0; d];
    let mut u = vec![0.0; d];
    let mut out = Vec::with_capacity(n_out);

    for r in 0..n_out {
        if r % 1024 == 0 {
            engine.check_cancel()?;
        }
        copy_row(&x, r, d, &mut x_row);
        if let Some(m) = &mu {
            copy_row(m, r, d, &mut mu_row);
            for j in 0..d {
                x_row[j] -= mu_row[j];
            }
        }
        if x_row.iter().any(|v| v.is_nan()) {
            out.push(f64::NAN);
            continue;
        }
        if x_row.iter().any(|v| v.is_infinite()) {
            out.push(0.0);
            continue;
        }
        let quad = match &cov {
            Covariance::Identity => x_row.iter().map(|&v| v * v).sum::<f64>(),
            Covariance::Diagonal(v) => x_row
                .iter()
                .zip(v.iter())
                .map(|(&z, &var)| (z * z) / var)
                .sum::<f64>(),
            Covariance::Full { d, chol, .. } => {
                let d = *d;
                // Forward substitution: L * u = x_row
                for i in 0..d {
                    let mut sum = x_row[i];
                    let row_off = i * d;
                    for k in 0..i {
                        sum -= chol[row_off + k] * u[k];
                    }
                    u[i] = sum / chol[row_off + i];
                }
                u.iter().map(|&v| v * v).sum::<f64>()
            }
        };
        out.push(libm::exp(-0.5 * quad + log_norm));
    }
    Matrix::from_column_vec(n_out, 1, out)
}

// ---------- mvncdf ----------

struct MvnCdfOptions {
    abseps: f64,
    max_evals: usize,
}

impl Default for MvnCdfOptions {
    fn default() -> Self {
        Self {
            abseps: DEFAULT_ABSEPS,
            max_evals: DEFAULT_MAX_EVALS,
        }
    }
}

fn is_struct_value(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Struct(_)))
}

fn parse_options(engine: &Engine, who: &str, v: Option<&Value>) -> Result<MvnCdfOptions> {
    let mut opts = MvnCdfOptions::default();
    let Some(v) = v else {
        return Ok(opts);
    };
    if let Value::Matrix(m) = v
        && m.is_empty()
    {
        return Ok(opts);
    }
    let Value::Container(Array::Struct(s)) = v else {
        return Err(format!("{who}: OPTIONS must be a structure"));
    };
    if s.len() != 1 {
        return Err(format!("{who}: OPTIONS must be a scalar structure"));
    }
    for (i, name) in s.field_names().iter().enumerate() {
        let field_val = Value::from(s.get(i, 0)?.as_ref().clone());
        let lower = name.to_ascii_lowercase();
        if lower != "tolfun" && lower != "maxfunevals" {
            continue;
        }
        if field_val.is_character() {
            continue;
        }
        let m = engine.real_arg(who, &field_val)?;
        if m.is_empty() {
            continue;
        }
        let x = m
            .as_scalar()
            .map_err(|_| format!("{who}: option {name} must be a positive scalar"))?;
        if !x.is_finite() || x <= 0.0 {
            return Err(format!("{who}: option {name} must be a positive scalar"));
        }
        if lower == "tolfun" {
            opts.abseps = x;
        } else {
            opts.max_evals = x.min(1e9) as usize;
        }
    }
    Ok(opts)
}

/// `p = mvncdf(X [, mu, Sigma [, options]])` or `p = mvncdf(XL, XU, mu, Sigma [, options])`
/// `[p, err] = mvncdf(...)`
pub(super) fn mvncdf(engine: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let who = "mvncdf";
    if count > 2 {
        return Err(format!("{who} does not support {count} outputs"));
    }
    if args.is_empty() || args.len() > 5 {
        return Err(format!("{who}: expected 1 to 5 input arguments"));
    }

    let (args, opt_arg) = if args.len() == 5 || args.last().is_some_and(is_struct_value) {
        (&args[..args.len() - 1], args.last())
    } else {
        (args, None)
    };
    let (xl_arg, xu_arg, mu_arg, sigma_arg) = match args.len() {
        1 => (None, &args[0], None, None),
        2 => (None, &args[0], Some(&args[1]), None),
        3 => (None, &args[0], Some(&args[1]), Some(&args[2])),
        4 => (Some(&args[0]), &args[1], Some(&args[2]), Some(&args[3])),
        _ => return Err(format!("{who}: invalid input arguments")),
    };

    let xu = engine.real_arg(who, xu_arg)?;
    if xu.is_nd() {
        return Err(format!("{who}: X must be a 2-D matrix"));
    }
    let xl = match xl_arg {
        Some(v) => {
            let m = engine.real_arg(who, v)?;
            if m.is_nd() {
                return Err(format!("{who}: XL must be a 2-D matrix"));
            }
            if m.cols() != xu.cols()
                || (m.rows() != xu.rows()
                    && (m.rows() == 0 || xu.rows() == 0 || (m.rows() != 1 && xu.rows() != 1)))
            {
                return Err(format!("{who}: XL and XU must have compatible sizes"));
            }
            Some(m)
        }
        None => None,
    };
    let (xu, column_point) = point_row(engine, who, xu, sigma_arg)?;
    let xl = if column_point {
        xl.map(|m| m.reshape(1, m.len())).transpose()?
    } else {
        xl
    };

    let d = xu.cols();
    if d > MAX_MVNCDF_DIM {
        return Err(format!("{who}: dimension must be at most {MAX_MVNCDF_DIM}"));
    }
    let n_x = match &xl {
        Some(l) => l.rows().max(xu.rows()),
        None => xu.rows(),
    };
    if d == 0 {
        let p = Matrix::from_column_vec(n_x, 1, vec![f64::NAN; n_x])?;
        let e = Matrix::from_column_vec(n_x, 1, vec![f64::NAN; n_x])?;
        return Ok(if count <= 1 {
            vec![Value::Matrix(p)]
        } else {
            vec![Value::Matrix(p), Value::Matrix(e)]
        });
    }

    let (mu, n_out) = parse_mu_point(engine, who, mu_arg, n_x, d, column_point)?;
    let cov = parse_sigma(engine, who, sigma_arg, d)?;
    let opts = parse_options(engine, who, opt_arg)?;

    if n_out == 0 {
        let empty = Matrix::from_column_vec(0, 1, Vec::new())?;
        return Ok(if count <= 1 {
            vec![Value::Matrix(empty)]
        } else {
            vec![Value::Matrix(empty.clone()), Value::Matrix(empty)]
        });
    }
    engine.preflight_elements(n_out)?;

    // Precompute standard deviations and correlation matrix for Full covariance.
    let (stds, corr_full) = match &cov {
        Covariance::Identity => (vec![1.0; d], None),
        Covariance::Diagonal(v) => (v.iter().map(|&x| x.sqrt()).collect(), None),
        Covariance::Full { d, sigma, .. } => {
            let d = *d;
            let stds: Vec<f64> = (0..d).map(|i| sigma[i * d + i].sqrt()).collect();
            let mut r = vec![0.0; d * d];
            for i in 0..d {
                r[i * d + i] = 1.0;
                for j in (i + 1)..d {
                    let rij = (sigma[i * d + j] / (stds[i] * stds[j])).clamp(-1.0, 1.0);
                    r[i * d + j] = rij;
                    r[j * d + i] = rij;
                }
            }
            (stds, Some(r))
        }
    };

    let mut a_buf = vec![0.0; d];
    let mut b_buf = vec![0.0; d];
    let mut mu_buf = vec![0.0; d];
    let mut probs = Vec::with_capacity(n_out);
    let mut errs = Vec::with_capacity(n_out);

    for row in 0..n_out {
        engine.check_cancel()?;
        copy_row(&xu, row, d, &mut b_buf);
        if let Some(l) = &xl {
            copy_row(l, row, d, &mut a_buf);
        } else {
            a_buf.fill(f64::NEG_INFINITY);
        }
        if let Some(m) = &mu {
            copy_row(m, row, d, &mut mu_buf);
            for j in 0..d {
                a_buf[j] -= mu_buf[j];
                b_buf[j] -= mu_buf[j];
            }
        }
        for j in 0..d {
            a_buf[j] /= stds[j];
            b_buf[j] /= stds[j];
            // Beyond 40 standard deviations the omitted mass is below f64 range.
            if a_buf[j].abs() > 40.0 {
                a_buf[j] = a_buf[j].signum() * f64::INFINITY;
            }
            if b_buf[j].abs() > 40.0 {
                b_buf[j] = b_buf[j].signum() * f64::INFINITY;
            }
        }

        let (p, err) = eval_standardized_cdf(engine, &a_buf, &b_buf, corr_full.as_deref(), &opts)?;
        probs.push(p);
        errs.push(err);
    }

    let p_mat = Matrix::from_column_vec(n_out, 1, probs)?;
    if count <= 1 {
        Ok(vec![Value::Matrix(p_mat)])
    } else {
        let e_mat = Matrix::from_column_vec(n_out, 1, errs)?;
        Ok(vec![Value::Matrix(p_mat), Value::Matrix(e_mat)])
    }
}

/// Evaluate standardized `P(a <= Z <= b)` where `Z ~ N(0, R)` (`corr = None` means `R = I`).
fn eval_standardized_cdf(
    engine: &Engine,
    a: &[f64],
    b: &[f64],
    corr: Option<&[f64]>,
    opts: &MvnCdfOptions,
) -> Result<(f64, f64)> {
    let d = a.len();
    if a.iter().any(|v| v.is_nan()) || b.iter().any(|v| v.is_nan()) {
        return Ok((f64::NAN, f64::NAN));
    }
    for j in 0..d {
        if a[j] >= b[j] {
            return Ok((0.0, 0.0));
        }
    }

    // Independent coordinates (identity or diagonal Sigma): exact product of 1D CDF diffs.
    let Some(r_full) = corr else {
        let mut prod = 1.0;
        for j in 0..d {
            prod *= norm_cdf_diff(a[j], b[j]);
        }
        return Ok((prod, f64::EPSILON));
    };

    // Drop unconstrained coordinates (-Inf, +Inf) to reduce dimension cleanly.
    let active: Vec<usize> = (0..d)
        .filter(|&j| a[j].is_finite() || b[j].is_finite())
        .collect();
    let k = active.len();
    if k == 0 {
        return Ok((1.0, 0.0));
    }
    if k == 1 {
        let j = active[0];
        return Ok((norm_cdf_diff(a[j], b[j]), f64::EPSILON));
    }

    let a_sub: Vec<f64> = active.iter().map(|&j| a[j]).collect();
    let b_sub: Vec<f64> = active.iter().map(|&j| b[j]).collect();
    let mut r_sub = vec![0.0; k * k];
    for (ii, &i) in active.iter().enumerate() {
        for (jj, &j) in active.iter().enumerate() {
            r_sub[ii * k + jj] = r_full[i * d + j];
        }
    }

    match k {
        2 => {
            let p = bvn_rect(a_sub[0], b_sub[0], a_sub[1], b_sub[1], r_sub[1]);
            Ok((p.clamp(0.0, 1.0), 1e-14))
        }
        3 => {
            let p = tvn_rect(
                [a_sub[0], a_sub[1], a_sub[2]],
                [b_sub[0], b_sub[1], b_sub[2]],
                r_sub[1],
                r_sub[2],
                r_sub[5],
            );
            Ok((p.clamp(0.0, 1.0), 1e-12))
        }
        _ => mvn_qmc_sv(engine, &a_sub, &b_sub, &r_sub, opts),
    }
}

/// Tail-safe `Phi(b) - Phi(a)` for `a <= b`.
#[inline]
fn norm_cdf_diff(a: f64, b: f64) -> f64 {
    if a >= b {
        return 0.0;
    }
    if a == f64::NEG_INFINITY && b == f64::INFINITY {
        return 1.0;
    }
    if a == f64::NEG_INFINITY {
        return norm_cdf(b, false);
    }
    if b == f64::INFINITY {
        return norm_cdf(a, true);
    }
    if a > 0.0 {
        (norm_cdf(a, true) - norm_cdf(b, true)).max(0.0)
    } else {
        (norm_cdf(b, false) - norm_cdf(a, false)).max(0.0)
    }
}

// ---------- Bivariate normal (Genz 2004, Section 2) ----------

/// Upper-tail bivariate normal probability `P(X >= dh, Y >= dk)` with correlation `r`.
fn bvn_upper(dh: f64, dk: f64, r: f64) -> f64 {
    if dh == f64::INFINITY || dk == f64::INFINITY {
        return 0.0;
    }
    if dh == f64::NEG_INFINITY && dk == f64::NEG_INFINITY {
        return 1.0;
    }
    if dh == f64::NEG_INFINITY {
        return norm_cdf(dk, true);
    }
    if dk == f64::NEG_INFINITY {
        return norm_cdf(dh, true);
    }
    if r == 0.0 {
        return norm_cdf(dh, true) * norm_cdf(dk, true);
    }
    if r >= 1.0 {
        return norm_cdf(dh.max(dk), true);
    }
    if r <= -1.0 {
        return if dh + dk < 0.0 {
            norm_cdf_diff(dh, -dk)
        } else {
            0.0
        };
    }

    let h = dh;
    let mut k = dk;
    let mut hk = h * k;
    let mut bvn = 0.0;

    if r.abs() < 0.925 {
        if r != 0.0 {
            let hs = (h * h + k * k) * 0.5;
            let asr = r.asin();
            for i in 0..10 {
                for &sign in &[-1.0, 1.0] {
                    let sn = (asr * (sign * GL20_X[i] + 1.0) * 0.5).sin();
                    let arg = (sn * hk - hs) / (1.0 - sn * sn);
                    bvn += GL20_W[i] * libm::exp(arg);
                }
            }
            bvn *= asr / (2.0 * TAU);
        }
        bvn += norm_cdf(h, true) * norm_cdf(k, true);
    } else {
        if r < 0.0 {
            k = -k;
            hk = -hk;
        }
        let ass = (1.0 - r) * (1.0 + r);
        let mut a = ass.sqrt();
        let bs = (h - k) * (h - k);
        let c = (4.0 - hk) / 8.0;
        let d = (12.0 - hk) / 16.0;
        let asr = -(bs / ass + hk) * 0.5;
        if asr > -100.0 {
            bvn = a
                * libm::exp(asr)
                * (1.0 - c * (bs - ass) * (1.0 - d * bs / 5.0) / 3.0 + c * d * ass * ass / 5.0);
        }
        if -hk < 100.0 {
            let b = bs.sqrt();
            bvn -= libm::exp(-hk * 0.5)
                * SQRT_2PI
                * norm_cdf(-b / a, false)
                * b
                * (1.0 - c * bs * (1.0 - d * bs / 5.0) / 3.0);
        }
        a *= 0.5;
        for i in 0..10 {
            for &sign in &[-1.0, 1.0] {
                let t = a * (sign * GL20_X[i] + 1.0);
                let xs = t * t;
                let rs = (1.0 - xs).sqrt();
                let asr = -(bs / xs + hk) * 0.5;
                if asr > -100.0 {
                    bvn += a
                        * GL20_W[i]
                        * libm::exp(asr)
                        * (libm::exp(-hk * (1.0 - rs) / (2.0 * (1.0 + rs))) / rs
                            - (1.0 + c * xs * (1.0 + d * xs)));
                }
            }
        }
        bvn = -bvn / TAU;
        if r > 0.0 {
            bvn += norm_cdf(h.max(k), true);
        } else {
            bvn = -bvn;
            if k > h {
                bvn += norm_cdf_diff(h, k);
            }
        }
    }
    bvn.clamp(0.0, 1.0)
}

/// Bivariate normal rectangle probability `P(a1 <= X <= b1, a2 <= Y <= b2)`.
fn bvn_rect(a1: f64, b1: f64, a2: f64, b2: f64, r: f64) -> f64 {
    if a1 >= b1 || a2 >= b2 {
        return 0.0;
    }
    // Lower orthant: P(X <= b1, Y <= b2) = P(-X >= -b1, -Y >= -b2)
    if a1 == f64::NEG_INFINITY && a2 == f64::NEG_INFINITY {
        return bvn_upper(-b1, -b2, r);
    }
    // Upper orthant: P(X >= a1, Y >= a2)
    if b1 == f64::INFINITY && b2 == f64::INFINITY {
        return bvn_upper(a1, a2, r);
    }
    // Mixed one-sided orthants (no cancellation!)
    if a1 == f64::NEG_INFINITY && b2 == f64::INFINITY {
        // P(X <= b1, Y >= a2) = P(-X >= -b1, Y >= a2) with corr -r
        return bvn_upper(-b1, a2, -r);
    }
    if b1 == f64::INFINITY && a2 == f64::NEG_INFINITY {
        // P(X >= a1, Y <= b2) = P(X >= a1, -Y >= -b2) with corr -r
        return bvn_upper(a1, -b2, -r);
    }
    // If both intervals are in the negative half-line, reflect (X, Y) -> (-X, -Y)
    // so upper-tail inclusion-exclusion operates on the small tail.
    let (a1, b1, a2, b2) = if b1 < 0.0 && b2 < 0.0 {
        (-b1, -a1, -b2, -a2)
    } else {
        (a1, b1, a2, b2)
    };
    let p =
        bvn_upper(a1, a2, r) - bvn_upper(b1, a2, r) - bvn_upper(a1, b2, r) + bvn_upper(b1, b2, r);
    p.clamp(0.0, 1.0)
}

// ---------- Trivariate normal (Genz 2004, Section 3 + GK15 conditioning) ----------

/// Adaptive 15-point Gauss-Kronrod quadrature on `[lo, hi]`.
fn quad_gk15(f: impl Fn(f64) -> f64, lo: f64, hi: f64, tol: f64, max_depth: usize) -> f64 {
    fn eval_panel(f: &impl Fn(f64) -> f64, lo: f64, hi: f64) -> (f64, f64) {
        let mid = 0.5 * (lo + hi);
        let half = 0.5 * (hi - lo);
        let f0 = f(mid);
        let mut ik = GK15_WK[0] * f0;
        let mut ig = GK15_WG[0] * f0;
        for i in 1..8 {
            let dx = half * GK15_X[i];
            let s = f(mid - dx) + f(mid + dx);
            ik += GK15_WK[i] * s;
            if i % 2 == 0 {
                ig += GK15_WG[i / 2] * s;
            }
        }
        (ik * half, (ik - ig).abs() * half)
    }

    fn recurse(
        f: &impl Fn(f64) -> f64,
        lo: f64,
        hi: f64,
        tol: f64,
        depth: usize,
        max_depth: usize,
    ) -> f64 {
        let (val, err) = eval_panel(f, lo, hi);
        if err <= tol || depth >= max_depth || (hi - lo).abs() <= 1e-14 {
            return val;
        }
        let mid = 0.5 * (lo + hi);
        recurse(f, lo, mid, tol * 0.5, depth + 1, max_depth)
            + recurse(f, mid, hi, tol * 0.5, depth + 1, max_depth)
    }

    recurse(&f, lo, hi, tol, 0, max_depth)
}

/// Trivariate normal lower orthant `P(X1 <= h1, X2 <= h2, X3 <= h3)` via
/// Plackett's identity (Genz 2004, Section 3) with adaptive GK15.
fn tvn_orthant(h: [f64; 3], r12: f64, r13: f64, r23: f64) -> f64 {
    // Permute so |r23| is the largest correlation (so X1 has smallest correlations).
    let (h1, h2, h3, r12, r13, r23) = if r12.abs() >= r13.abs() && r12.abs() >= r23.abs() {
        // swap 1 and 3
        (h[2], h[1], h[0], r23, r13, r12)
    } else if r13.abs() >= r12.abs() && r13.abs() >= r23.abs() {
        // swap 1 and 2
        (h[1], h[0], h[2], r12, r23, r13)
    } else {
        (h[0], h[1], h[2], r12, r13, r23)
    };

    let base = norm_cdf(h1, false) * bvn_upper(-h2, -h3, r23);
    if r12 == 0.0 && r13 == 0.0 {
        return base;
    }

    let integrand = |t: f64| -> f64 {
        let a = t * r12;
        let b = t * r13;
        let det = 1.0 - a * a - b * b - r23 * r23 + 2.0 * a * b * r23;
        if det <= 0.0 {
            return 0.0;
        }
        let mut sum = 0.0;
        if r12 != 0.0 {
            let d12 = 1.0 - a * a;
            if d12 > 0.0 {
                let s12 = d12.sqrt();
                let exp_arg = -(h1 * h1 - 2.0 * a * h1 * h2 + h2 * h2) / (2.0 * d12);
                if exp_arg > -700.0 {
                    let phi2 = libm::exp(exp_arg) / (TAU * s12);
                    let u3 =
                        (h3 * d12 - (b - a * r23) * h1 - (r23 - a * b) * h2) / (d12 * det).sqrt();
                    sum += r12 * phi2 * norm_cdf(u3, false);
                }
            }
        }
        if r13 != 0.0 {
            let d13 = 1.0 - b * b;
            if d13 > 0.0 {
                let s13 = d13.sqrt();
                let exp_arg = -(h1 * h1 - 2.0 * b * h1 * h3 + h3 * h3) / (2.0 * d13);
                if exp_arg > -700.0 {
                    let phi2 = libm::exp(exp_arg) / (TAU * s13);
                    let u2 =
                        (h2 * d13 - (a - b * r23) * h1 - (r23 - a * b) * h3) / (d13 * det).sqrt();
                    sum += r13 * phi2 * norm_cdf(u2, false);
                }
            }
        }
        sum
    };

    let integral = quad_gk15(integrand, 0.0, 1.0, 1e-13, 12);
    (base + integral).clamp(0.0, 1.0)
}

/// Trivariate normal rectangle probability `P(a <= Z <= b)`.
fn tvn_rect(a: [f64; 3], b: [f64; 3], r12: f64, r13: f64, r23: f64) -> f64 {
    if a[0] == f64::NEG_INFINITY && a[1] == f64::NEG_INFINITY && a[2] == f64::NEG_INFINITY {
        return tvn_orthant(b, r12, r13, r23);
    }
    if b[0] == f64::INFINITY && b[1] == f64::INFINITY && b[2] == f64::INFINITY {
        return tvn_orthant([-a[0], -a[1], -a[2]], r12, r13, r23);
    }

    // Condition on the variable with smallest max correlation to the other two,
    // integrating phi(z) * BVN_rect(...) with adaptive GK15 (no inclusion-exclusion cancellation).
    let (a1, b1, a2, b2, a3, b3, r12, r13, r23) =
        if r12.abs() >= r13.abs() && r12.abs() >= r23.abs() {
            (a[2], b[2], a[1], b[1], a[0], b[0], r23, r13, r12)
        } else if r13.abs() >= r12.abs() && r13.abs() >= r23.abs() {
            (a[1], b[1], a[0], b[0], a[2], b[2], r12, r23, r13)
        } else {
            (a[0], b[0], a[1], b[1], a[2], b[2], r12, r13, r23)
        };

    let s2 = (1.0 - r12 * r12).max(0.0).sqrt();
    let s3 = (1.0 - r13 * r13).max(0.0).sqrt();
    let r23_1 = if s2 > 0.0 && s3 > 0.0 {
        ((r23 - r12 * r13) / (s2 * s3)).clamp(-1.0, 1.0)
    } else {
        0.0
    };

    // phi(z) < 1e-32 for |z| > 12; clamp infinite endpoints to a compact window.
    let lo = a1.max(-12.0);
    let hi = b1.min(12.0);
    if lo >= hi {
        return 0.0;
    }

    let shift_bound = |bound: f64, shift: f64, scale: f64| -> f64 {
        if bound.is_infinite() {
            bound
        } else {
            (bound - shift) / scale
        }
    };

    let integrand = |z: f64| -> f64 {
        let pz = INV_SQRT_2PI * libm::exp(-0.5 * z * z);
        let lo2 = shift_bound(a2, r12 * z, s2);
        let hi2 = shift_bound(b2, r12 * z, s2);
        let lo3 = shift_bound(a3, r13 * z, s3);
        let hi3 = shift_bound(b3, r13 * z, s3);
        pz * bvn_rect(lo2, hi2, lo3, hi3, r23_1)
    };

    quad_gk15(integrand, lo, hi, 1e-12, 12).clamp(0.0, 1.0)
}

// ---------- High-dimensional normal (d >= 4): Genz QMC-SV with fixed seed ----------

/// Deterministic SplitMix64 PRNG for fixed-seed QMC random shifts.
struct FixedRng {
    state: u64,
}

impl FixedRng {
    fn new() -> Self {
        Self {
            state: 0x9E37_79B9_7F4A_7C15,
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform double in `(0, 1)`.
    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) * (1.0 / ((1u64 << 53) as f64))
    }
}

/// Genz & Bretz (2002) variable reordering + Cholesky factorization.
/// Returns `(a_ord, b_ord, chol_ord)` where `chol_ord` is row-major `d x d` lower triangular.
fn reorder_cholesky(a_in: &[f64], b_in: &[f64], r_in: &[f64]) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let d = a_in.len();
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();
    let mut r = r_in.to_vec();
    let mut c = vec![0.0; d * d];
    let mut y = vec![0.0; d];

    for i in 0..d {
        let mut best_j = i;
        let mut best_prob = f64::INFINITY;
        for j in i..d {
            let mut var = r[j * d + j];
            let mut mean = 0.0;
            for k in 0..i {
                let cjk = c[j * d + k];
                var -= cjk * cjk;
                mean += cjk * y[k];
            }
            let sd = var.max(1e-30).sqrt();
            let aj = if a[j].is_finite() {
                (a[j] - mean) / sd
            } else {
                a[j]
            };
            let bj = if b[j].is_finite() {
                (b[j] - mean) / sd
            } else {
                b[j]
            };
            let prob = norm_cdf_diff(aj, bj);
            if prob < best_prob {
                best_prob = prob;
                best_j = j;
            }
        }

        if best_j != i {
            a.swap(i, best_j);
            b.swap(i, best_j);
            // Swap rows i and best_j of R, then columns i and best_j of R.
            for k in 0..d {
                r.swap(i * d + k, best_j * d + k);
            }
            for k in 0..d {
                r.swap(k * d + i, k * d + best_j);
            }
            // Swap already-computed columns 0..i in rows i and best_j of C.
            for k in 0..i {
                c.swap(i * d + k, best_j * d + k);
            }
        }

        // Compute column i of Cholesky factor C.
        let mut diag = r[i * d + i];
        for k in 0..i {
            diag -= c[i * d + k] * c[i * d + k];
        }
        let cii = diag.max(1e-30).sqrt();
        c[i * d + i] = cii;
        for j in (i + 1)..d {
            let mut sum = r[j * d + i];
            for k in 0..i {
                sum -= c[j * d + k] * c[i * d + k];
            }
            c[j * d + i] = sum / cii;
        }

        // Expected value of truncated standard normal for variable i.
        let mut mean = 0.0;
        for k in 0..i {
            mean += c[i * d + k] * y[k];
        }
        let ai = if a[i].is_finite() {
            (a[i] - mean) / cii
        } else {
            a[i]
        };
        let bi = if b[i].is_finite() {
            (b[i] - mean) / cii
        } else {
            b[i]
        };
        let prob = norm_cdf_diff(ai, bi);
        if prob > 1e-15 {
            let pa = if ai.is_finite() {
                INV_SQRT_2PI * libm::exp(-0.5 * ai * ai)
            } else {
                0.0
            };
            let pb = if bi.is_finite() {
                INV_SQRT_2PI * libm::exp(-0.5 * bi * bi)
            } else {
                0.0
            };
            y[i] = (pa - pb) / prob;
        } else if ai.is_finite() && bi.is_finite() {
            y[i] = 0.5 * (ai + bi);
        } else if ai.is_finite() {
            y[i] = ai;
        } else if bi.is_finite() {
            y[i] = bi;
        } else {
            y[i] = 0.0;
        }
    }

    (a, b, c)
}

/// Evaluate Genz separation-of-variables integrand at `w in (0, 1)^{d-1}`.
#[inline]
fn sv_integrand(a: &[f64], b: &[f64], chol: &[f64], w: &[f64], y: &mut [f64]) -> f64 {
    let d = a.len();
    let mut ai = a[0] / chol[0];
    let mut bi = b[0] / chol[0];
    let mut f = norm_cdf_diff(ai, bi);
    if f == 0.0 {
        return 0.0;
    }

    for i in 1..d {
        // Sample y_{i-1} from truncated N(0, 1) on [ai, bi] using w[i-1],
        // keeping tail precision when ai > 0.
        let wi = w[i - 1];
        let yi = if ai > 0.0 {
            let d_up = norm_cdf(ai, true);
            let e_up = norm_cdf(bi, true);
            let u_up = (e_up + (1.0 - wi) * (d_up - e_up)).clamp(1e-300, 1.0 - 1e-16);
            -norm_quantile(u_up)
        } else {
            let d_lo = norm_cdf(ai, false);
            let e_lo = norm_cdf(bi, false);
            let u = (d_lo + wi * (e_lo - d_lo)).clamp(1e-300, 1.0 - 1e-16);
            norm_quantile(u)
        };
        y[i - 1] = yi;

        let mut s = 0.0;
        let row_off = i * d;
        for k in 0..i {
            s += chol[row_off + k] * y[k];
        }
        let cii = chol[row_off + i];
        ai = if a[i].is_finite() {
            (a[i] - s) / cii
        } else {
            a[i]
        };
        bi = if b[i].is_finite() {
            (b[i] - s) / cii
        } else {
            b[i]
        };
        let diff = norm_cdf_diff(ai, bi);
        f *= diff;
        if f == 0.0 {
            return 0.0;
        }
    }
    f
}

/// Randomized QMC separation-of-variables algorithm (Genz 1992 / Genz & Bretz 2002)
/// with fixed seed for deterministic results.
fn mvn_qmc_sv(
    engine: &Engine,
    a: &[f64],
    b: &[f64],
    r: &[f64],
    opts: &MvnCdfOptions,
) -> Result<(f64, f64)> {
    let d = a.len();
    let m = d - 1;
    let (a_ord, b_ord, chol) = reorder_cholesky(a, b, r);

    let q: Vec<f64> = (0..m).map(|j| (PRIMES[j] as f64).sqrt()).collect();
    let mut rng = FixedRng::new();

    const N_SHIFTS: usize = 12;
    let mut shifts = vec![0.0; N_SHIFTS * m];
    let mut w = vec![0.0; m];
    let mut w_anti = vec![0.0; m];
    let mut y_buf = vec![0.0; d];

    let mut intsum = 0.0;
    let mut varsum = 0.0;
    let mut total_evals = 0usize;
    let mut p_est = 0.0;
    let mut err_est = 1.0;

    for &n_pts in &LATTICE_PRIMES {
        engine.check_cancel()?;
        let level_evals = 2 * N_SHIFTS * n_pts;
        if total_evals > 0 && total_evals + level_evals > opts.max_evals {
            break;
        }

        for s in &mut shifts {
            *s = rng.next_f64();
        }

        let mut shift_vals = [0.0; N_SHIFTS];
        for (s_idx, slot) in shift_vals.iter_mut().enumerate() {
            let delta = &shifts[s_idx * m..(s_idx + 1) * m];
            let mut acc = 0.0;
            for k in 1..=n_pts {
                let kf = k as f64;
                for j in 0..m {
                    let x = (kf * q[j] + delta[j]).fract();
                    // Baker's tent transform maps [0, 1) -> [0, 1] and periodizes the integrand.
                    let t = (2.0 * x - 1.0).abs().clamp(1e-15, 1.0 - 1e-15);
                    w[j] = t;
                    w_anti[j] = 1.0 - t;
                }
                let f1 = sv_integrand(&a_ord, &b_ord, &chol, &w, &mut y_buf);
                let f2 = sv_integrand(&a_ord, &b_ord, &chol, &w_anti, &mut y_buf);
                acc += 0.5 * (f1 + f2);
            }
            *slot = acc / (n_pts as f64);
        }
        total_evals += level_evals;

        let mean = shift_vals.iter().sum::<f64>() / (N_SHIFTS as f64);
        let var = shift_vals
            .iter()
            .map(|&v| (v - mean) * (v - mean))
            .sum::<f64>()
            / ((N_SHIFTS * (N_SHIFTS - 1)) as f64);

        if var <= 1e-30 {
            p_est = mean;
            err_est = 0.0;
            break;
        }
        let inv_var = 1.0 / var;
        intsum += mean * inv_var;
        varsum += inv_var;
        p_est = intsum / varsum;
        // 3.5 standard errors (~99.95% confidence bound, matching Genz's error scaling).
        err_est = 3.5 / varsum.sqrt();

        if err_est <= opts.abseps {
            break;
        }
    }

    Ok((p_est.clamp(0.0, 1.0), err_est))
}

// ---------- mvnrnd ----------

/// Factor a symmetric positive semi-definite `d x d` matrix (given in column-major
/// slice `slice`) into a row-major `d x d` matrix `T` satisfying `T' * T = SIGMA`.
///
/// Factor choice (matching MATLAB's `cholcov` / `mvnrnd`):
/// * Strictly positive definite `SIGMA`: upper-triangular Cholesky factor `T = R`
///   where `R' * R = SIGMA` (transpose of a lower Cholesky factor), so `R = MU + Z * T`
///   with `Z = randn(n, d)` reproduces the reference's upper-triangular factor.
/// * Positive semi-definite fallback: symmetric eigendecomposition `SIGMA = V D V'`,
///   setting `T = diag(sqrt(max(D, 0))) * V'`, which also satisfies `T' * T = SIGMA`
///   and keeps `R = MU + randn(n, d) * T` exact for any rank-deficient PSD covariance.
fn mvnrnd_cholesky_lower(a: &[f64], d: usize, engine: &Engine) -> Result<Option<Vec<f64>>> {
    let mut l = vec![0.0; d * d];
    let mut flops = 0usize;
    for i in 0..d {
        if flops >= 1_000_000 {
            engine.check_cancel()?;
            flops = 0;
        }
        for j in 0..i {
            let mut sum = a[i * d + j];
            for k in 0..j {
                sum -= l[i * d + k] * l[j * d + k];
            }
            l[i * d + j] = sum / l[j * d + j];
        }
        let mut diag = a[i * d + i];
        for k in 0..i {
            diag -= l[i * d + k] * l[i * d + k];
        }
        if !diag.is_finite() || diag <= 0.0 {
            return Ok(None);
        }
        l[i * d + i] = diag.sqrt();
        flops = flops.saturating_add(i.saturating_mul(i + 1) / 2 + i);
    }
    Ok(Some(l))
}

fn cholcov_factor(slice: &[f64], d: usize, who: &str, engine: &Engine) -> Result<Vec<f64>> {
    let mut max_abs = 0.0_f64;
    for &v in slice {
        if !v.is_finite() {
            return Err(format!("{who}: {NON_PSD_ERR}"));
        }
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }
    let sym_tol = 100.0 * f64::EPSILON * max_abs.max(1.0);
    let mut sym = vec![0.0; d * d];
    let row_step = (1_000_000 / d.max(1)).max(1);
    for i in 0..d {
        if i % row_step == 0 {
            engine.check_cancel()?;
        }
        sym[i * d + i] = slice[i + i * d];
        for j in (i + 1)..d {
            let sij = slice[i + j * d];
            let sji = slice[j + i * d];
            if (sij - sji).abs() > sym_tol {
                return Err(format!("{who}: {NON_PSD_ERR}"));
            }
            let avg = 0.5 * (sij + sji);
            sym[i * d + j] = avg;
            sym[j * d + i] = avg;
        }
    }
    // Fast path: strictly positive definite Cholesky (`T = L'`, upper triangular).
    if let Some(l) = mvnrnd_cholesky_lower(&sym, d, engine)? {
        let mut t = vec![0.0; d * d];
        for i in 0..d {
            if i % row_step == 0 {
                engine.check_cancel()?;
            }
            for j in i..d {
                t[i * d + j] = l[j * d + i];
            }
        }
        return Ok(t);
    }
    // PSD fallback via symmetric eigendecomposition.
    let mat = nalgebra::DMatrix::from_row_slice(d, d, &sym);
    let eig = nalgebra::SymmetricEigen::new(mat);
    let max_eig = eig
        .eigenvalues
        .iter()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    let tol = (d as f64) * f64::EPSILON * max_eig;
    let mut t = vec![0.0; d * d];
    for k in 0..d {
        let lam = eig.eigenvalues[k];
        if !lam.is_finite() || lam < -tol {
            return Err(format!("{who}: {NON_PSD_ERR}"));
        }
        let s = if lam > tol { lam.sqrt() } else { 0.0 };
        for j in 0..d {
            t[k * d + j] = s * eig.eigenvectors[(j, k)];
        }
    }
    Ok(t)
}

/// `[R, T] = mvnrnd(MU, SIGMA [, N])`
///
/// Draws `n` rows of `d`-dimensional multivariate normal variates using the session's
/// `randn` stream (`Z = randn(n, d)` in column-major order) and computes
/// `R = MU + Z * T`, where `T` is the upper-triangular Cholesky factor (`T' * T = SIGMA`)
/// for SPD `SIGMA` or `diag(sqrt(max(D, 0))) * V'` for PSD `SIGMA`.
pub(super) fn mvnrnd(engine: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let who = "mvnrnd";
    if args.len() < 2 || args.len() > 3 {
        return Err(format!("{who}: expected 2 or 3 input arguments"));
    }
    if count > 2 {
        return Err(format!("{who} does not support {count} outputs"));
    }
    let mu = engine.real_arg(who, &args[0])?;
    if mu.is_nd() {
        return Err(format!("{who}: MU must be a 2-D matrix"));
    }
    let sigma = engine.real_arg(who, &args[1])?;
    let s_dims = sigma.dims().into_owned();
    let (d, n_sigma, is_diag, is_3d) = match s_dims.len() {
        2 => {
            if s_dims[0] == s_dims[1] {
                (s_dims[0], 1usize, false, false)
            } else if s_dims[0] == 1 {
                (s_dims[1], 1usize, true, false)
            } else {
                return Err(format!("{who}: {NON_PSD_ERR}"));
            }
        }
        3 => {
            if s_dims[0] != s_dims[1] {
                return Err(format!("{who}: {NON_PSD_ERR}"));
            }
            (s_dims[0], s_dims[2], false, true)
        }
        _ => return Err(format!("{who}: {NON_PSD_ERR}")),
    };

    // Determine n_mu and whether MU is a d-by-1 column vector representing one 1-by-d mean.
    let (n_mu, mu_is_col) = if d == 0 || mu.cols() == d {
        (mu.rows(), false)
    } else if mu.rows() == d && mu.cols() == 1 && d > 1 && (n_sigma == 1 || n_sigma != d) {
        (1usize, true)
    } else {
        return Err(format!(
            "{who}: MU must have {d} columns (or be a {d}-element vector)"
        ));
    };

    let n = if let Some(n_arg) = args.get(2) {
        let nm = engine.real_arg(who, n_arg)?;
        if nm.len() != 1 {
            return Err(format!("{who}: N must be a nonnegative integer scalar"));
        }
        let nf = nm.data()[0];
        if !nf.is_finite() || nf < 0.0 || nf.fract() != 0.0 || nf > (usize::MAX as f64) {
            return Err(format!("{who}: N must be a nonnegative integer scalar"));
        }
        let n_req = nf as usize;
        if n_mu != 1 && n_mu != n_req {
            return Err(format!(
                "{who}: MU must have 1 or {n_req} rows when N = {n_req}"
            ));
        }
        if n_sigma != 1 && n_sigma != n_req {
            return Err(format!(
                "{who}: SIGMA must have 1 or {n_req} pages when N = {n_req}"
            ));
        }
        n_req
    } else if n_mu == n_sigma {
        n_mu
    } else if n_mu == 1 {
        n_sigma
    } else if n_sigma == 1 {
        n_mu
    } else {
        return Err(format!(
            "{who}: MU ({n_mu} rows) and SIGMA ({n_sigma} pages) must match"
        ));
    };

    // Account for output and factor sizes before allocating or factoring.
    let total = n
        .checked_mul(d)
        .ok_or_else(|| format!("{who}: output size overflow"))?;
    crate::Matrix::checked_len(n, d)?;
    engine.preflight_elements(total)?;
    let factor_elements = d
        .checked_mul(d)
        .and_then(|size| size.checked_mul(n_sigma))
        .ok_or_else(|| format!("{who}: factor size overflow"))?;
    engine.preflight_elements(factor_elements)?;

    // Factorize SIGMA (even when n == 0 so invalid SIGMA still errors).
    let mut factors: Vec<Vec<f64>> = Vec::with_capacity(if d == 0 { 0 } else { n_sigma });
    if d > 0 {
        if is_diag {
            let mut t = vec![0.0; d * d];
            for j in 0..d {
                let v = mat_at(&sigma, 0, j);
                if !v.is_finite() || v < 0.0 {
                    return Err(format!("{who}: {NON_PSD_ERR}"));
                }
                t[j * d + j] = v.sqrt();
            }
            factors.push(t);
        } else if is_3d {
            let stride = d * d;
            for k in 0..n_sigma {
                if k % 256 == 0 {
                    engine.check_cancel()?;
                }
                let slice = &sigma.data()[k * stride..(k + 1) * stride];
                factors.push(cholcov_factor(slice, d, who, engine)?);
            }
        } else {
            factors.push(cholcov_factor(sigma.data(), d, who, engine)?);
        }
    }

    // Draw Z = randn(n, d) in column-major order from the session stream.
    let mut z = Vec::with_capacity(total);
    for idx in 0..total {
        if idx % 4096 == 0 {
            engine.check_cancel()?;
        }
        z.push(engine.random.next_normal());
    }

    // Compute R = MU + Z * T (column-major n x d).
    let mut out = vec![0.0; total];
    let row_flops = d.saturating_mul(d);
    let row_step = (1_000_000 / row_flops.max(1)).clamp(1, 1024);
    let col_step = (1_000_000 / d.max(1)).max(1);
    for r in 0..if d == 0 { 0 } else { n } {
        if r % row_step == 0 {
            engine.check_cancel()?;
        }
        let t = &factors[if n_sigma == 1 { 0 } else { r }];
        let mu_row = if n_mu == 1 { 0 } else { r };
        for c in 0..d {
            if row_flops > 1_000_000 && c % col_step == 0 {
                engine.check_cancel()?;
            }
            let mu_rc = if mu_is_col {
                mu.data()[c]
            } else {
                mat_at(&mu, mu_row, c)
            };
            let mut acc = 0.0;
            for k in 0..d {
                acc += z[k * n + r] * t[k * d + c];
            }
            out[c * n + r] = mu_rc + acc;
        }
    }

    let r_mat = Matrix::from_column_vec(n, d, out)?;
    if count == 1 {
        return Ok(vec![Value::Matrix(r_mat)]);
    }
    let t_mat = if is_3d {
        let mut t_data = Vec::with_capacity(d * d * n_sigma);
        for t in &factors {
            for c in 0..d {
                for r in 0..d {
                    t_data.push(t[r * d + c]);
                }
            }
        }
        Matrix::from_column_vec(d, d * n_sigma, t_data)?.with_dims(&[d, d, n_sigma])?
    } else if d == 0 {
        Matrix::from_column_vec(0, 0, Vec::new())?
    } else {
        let t = &factors[0];
        let mut t_data = Vec::with_capacity(d * d);
        for c in 0..d {
            for r in 0..d {
                t_data.push(t[r * d + c]);
            }
        }
        Matrix::from_column_vec(d, d, t_data)?
    };
    Ok(vec![Value::Matrix(r_mat), Value::Matrix(t_mat)])
}
