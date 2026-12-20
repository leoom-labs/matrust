//! `grabcut`: iterative GMM graph-cut foreground/background segmentation.
//!
//! Clean room: documented behaviour of `grabcut` (signatures, ROI mask,
//! optional foreground/background masks or linear indices, Connectivity and
//! MaximumIterations name-values, logical output) and published method:
//! - Rother, Kolmogorov & Blake, "GrabCut: Interactive Foreground Extraction
//!   using Iterated Graph Cuts", ACM SIGGRAPH 2004.
//!
//! Graph nodes are the positive labels of `L` (label 0 is never foreground).
//! Each node carries its mean colour on [0, 1].  Foreground and background
//! colour models are K = 5 full-covariance GMMs (regularised with 1e-4 * I,
//! solved via Cholesky without inverting covariances), initialised by
//! deterministic k-means on the initial foreground (in ROI) and background
//! (outside ROI / background seeds) node colours.  Smoothness weights between
//! adjacent labels under `Connectivity` are `gamma * exp(-beta * |Ci - Cj|^2)`
//! with `gamma = 10` and `beta = 1 / (2 * mean(|Ci - Cj|^2))`.  Each iteration
//! assigns components, re-learns the GMMs, and solves an exact s-t minimum cut
//! via `FlowGraph` until convergence or `MaximumIterations`.
use super::graphcut::{FlowGraph, forward_offsets};
use super::{Cx, Img, Kind, check_elements, image, numbers, scalar, text_of, value};
use crate::Result;
use crate::engine::Value;

/// Number of Gaussian mixture components per side (Rother et al. 2004).
const GMM_K: usize = 5;
/// Smoothness weight multiplier on the label graph.
const GAMMA: f64 = 10.0;
/// Diagonal covariance regulariser on [0, 1] colour coordinates.
const COV_REG: f64 = 1e-4;

/// `BW = grabcut(A, L, ROI, ...)` and `grabcut(A, L, ROI, fore, back, ...)`.
// index drives roi, node(i) and channel offsets into a.data
#[allow(clippy::needless_range_loop)]
pub(super) fn grabcut(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() < 3 || !(args.len() - 3).is_multiple_of(2) {
        return cx.err(
            "expected grabcut(A, L, ROI) or grabcut(A, L, ROI, foremask, backmask) with Name, Value pairs",
        );
    }
    let a: Img = image(cx, &args[0])?;
    let l: Img = image(cx, &args[1])?;
    let volume = l.dims.len() == 3;
    if l.dims.len() > 3 {
        return cx.err("L must be a 2-D label matrix or a 3-D label volume");
    }
    let channels = if a.dims == l.dims {
        1
    } else if !volume && a.dims.len() == 3 && a.dims[..2] == l.dims[..] && a.dims[2] == 3 {
        3
    } else {
        return cx.err(format!(
            "L must be the same size as the first {} dimensions of A",
            l.dims.len()
        ));
    };
    if a.data.iter().any(|v| !v.is_finite()) {
        return cx.err("A must contain finite values");
    }
    let n = l.len();
    if n == 0 {
        return cx.err("A and L must not be empty");
    }
    if l.data
        .iter()
        .any(|&v| !v.is_finite() || v < 0. || v.fract() != 0.)
    {
        return cx.err("L must contain nonnegative integer labels");
    }
    // ROI mask.
    let roi_img = image(cx, &args[2]).map_err(|_| {
        format!(
            "{}: ROI must be a logical mask of the same size as L",
            cx.name
        )
    })?;
    if roi_img.dims != l.dims {
        return cx.err("ROI must be the same size as L");
    }
    let roi: Vec<bool> = roi_img.data.iter().map(|&v| v != 0.).collect();
    if !roi.iter().any(|&b| b) {
        return cx.err("ROI must not be empty");
    }
    // Optional foreground/background seeds followed by Name, Value pairs.
    let (fore_arg, back_arg, nv_start) = if args.len() >= 5 && text_of(&args[3]).is_none() {
        (Some(&args[3]), Some(&args[4]), 5)
    } else {
        (None, None, 3)
    };
    let mut conn = if volume { 26 } else { 8 };
    let mut max_iter: usize = 5;
    for pair in args[nv_start..].as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "connectivity" => {
                let c = scalar(cx, &pair[1], "Connectivity")?;
                let ok = if volume {
                    [6., 18., 26.].contains(&c)
                } else {
                    [4., 8.].contains(&c)
                };
                if !ok {
                    return cx.err(if volume {
                        "Connectivity must be 6, 18 or 26 for a volume"
                    } else {
                        "Connectivity must be 4 or 8 for a 2-D image"
                    });
                }
                conn = c as usize;
            }
            "maximumiterations" => {
                let m = scalar(cx, &pair[1], "MaximumIterations")?;
                if !m.is_finite() || m < 1. || m.fract() != 0. || m > 1e6 {
                    return cx.err("MaximumIterations must be a positive integer scalar");
                }
                max_iter = m as usize;
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    // Labels -> graph nodes (label 0 is not a node and stays background).
    let max_label = l.data.iter().copied().fold(0., f64::max);
    if max_label > cx.max_elements as f64 {
        return cx.err(format!(
            "label values above {} are not supported",
            cx.max_elements
        ));
    }
    check_elements(cx, max_label as usize + 1)?;
    let mut node_of = vec![usize::MAX; max_label as usize + 1];
    let mut nodes = 0usize;
    for &v in &l.data {
        let k = v as usize;
        if k > 0 && node_of[k] == usize::MAX {
            node_of[k] = nodes;
            nodes += 1;
        }
    }
    let node = |i: usize| -> Option<usize> {
        let k = l.data[i] as usize;
        (k > 0).then(|| node_of[k])
    };
    if nodes == 0 {
        return value(cx, l.with(vec![0.; n], Kind::Logical));
    }
    // Mean colour of each node, scaled to [0, 1] by the class range.
    let (low, width) = a.kind.range();
    let mut colour = vec![0f64; nodes * channels];
    let mut size = vec![0usize; nodes];
    let mut in_roi = vec![false; nodes];
    for i in 0..n {
        cx.poll(i)?;
        if let Some(k) = node(i) {
            size[k] += 1;
            if roi[i] {
                in_roi[k] = true;
            }
            for c in 0..channels {
                colour[k * channels + c] += (a.data[i + c * n] - low) / width;
            }
        }
    }
    for k in 0..nodes {
        for c in 0..channels {
            colour[k * channels + c] /= size[k] as f64;
        }
    }
    // Trimap roles: 0 = unknown (T_U), 1 = hard foreground (T_F), 2 = hard background (T_B).
    let mut role = vec![0u8; nodes];
    for k in 0..nodes {
        if !in_roi[k] {
            role[k] = 2;
        }
    }
    let mut seed_role = vec![0u8; nodes];
    let mut fore_pixel = vec![false; n];
    if let Some(fv) = fore_arg {
        let fore = optional_seeds(cx, fv, &l, "foreground")?;
        for &i in &fore {
            fore_pixel[i] = true;
            if let Some(k) = node(i) {
                seed_role[k] |= 1;
            }
        }
    }
    if let Some(bv) = back_arg {
        let back = optional_seeds(cx, bv, &l, "background")?;
        for &i in &back {
            if let Some(k) = node(i) {
                seed_role[k] |= 2;
            }
        }
    }
    if let Some(k) = seed_role.iter().position(|&r| r == 3) {
        let label = node_of.iter().position(|&m| m == k).unwrap_or(0);
        return cx.err(format!(
            "foreground and background seeds overlap in label {label}"
        ));
    }
    for k in 0..nodes {
        if seed_role[k] == 1 {
            role[k] = 1;
        } else if seed_role[k] == 2 {
            role[k] = 2;
        }
    }
    // Initial labelling: everything not hard-background starts as foreground.
    let mut alpha: Vec<bool> = role.iter().map(|&r| r != 2).collect();
    let has_fg = alpha.iter().any(|&b| b);
    let has_bg = alpha.iter().any(|&b| !b);
    if !has_fg || !has_bg {
        let bw = build_output(n, &node, &alpha, &roi, &seed_role, &fore_pixel);
        return value(cx, l.with(bw, Kind::Logical));
    }
    // Adjacent node pairs under the pixel connectivity.
    let dims = [l.rows(), l.cols(), l.planes()];
    let offsets = forward_offsets(conn);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for z in 0..dims[2] {
        for x in 0..dims[1] {
            for y in 0..dims[0] {
                let i = y + dims[0] * (x + dims[1] * z);
                cx.poll(i)?;
                let Some(ki) = node(i) else { continue };
                for &(dy, dx, dz) in &offsets {
                    let (yy, xx, zz) = (y as isize + dy, x as isize + dx, z as isize + dz);
                    if yy < 0
                        || xx < 0
                        || zz < 0
                        || yy as usize >= dims[0]
                        || xx as usize >= dims[1]
                        || zz as usize >= dims[2]
                    {
                        continue;
                    }
                    let j = yy as usize + dims[0] * (xx as usize + dims[1] * zz as usize);
                    if let Some(kj) = node(j)
                        && kj != ki
                    {
                        pairs.push((ki.min(kj), ki.max(kj)));
                        check_elements(cx, 2 * pairs.len())?;
                    }
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let d2: Vec<f64> = pairs
        .iter()
        .map(|&(p, q)| {
            (0..channels)
                .map(|c| (colour[p * channels + c] - colour[q * channels + c]).powi(2))
                .sum()
        })
        .collect();
    let mean_d2 = if d2.is_empty() {
        0.0
    } else {
        d2.iter().sum::<f64>() / d2.len() as f64
    };
    let beta = if mean_d2 > 0.0 {
        1.0 / (2.0 * mean_d2)
    } else {
        0.0
    };
    let weights: Vec<f64> = d2.iter().map(|&d| GAMMA * (-beta * d).exp()).collect();
    let hard = 1.0 + 2.0 * weights.iter().sum::<f64>();

    // Initialise foreground and background GMMs via deterministic k-means.
    let fg_idx: Vec<usize> = (0..nodes).filter(|&k| alpha[k]).collect();
    let bg_idx: Vec<usize> = (0..nodes).filter(|&k| !alpha[k]).collect();
    let fg_init = kmeans_assign(cx, &colour, channels, &fg_idx, GMM_K)?;
    let bg_init = kmeans_assign(cx, &colour, channels, &bg_idx, GMM_K)?;
    let mut fg_gmm = fit_gmm(&colour, channels, &fg_idx, &fg_init, GMM_K);
    let mut bg_gmm = fit_gmm(&colour, channels, &bg_idx, &bg_init, GMM_K);

    // Iterative GrabCut: assign components -> learn GMMs -> exact s-t min-cut.
    for iter in 0..max_iter {
        cx.check()?;
        let fg_idx: Vec<usize> = (0..nodes).filter(|&k| alpha[k]).collect();
        let bg_idx: Vec<usize> = (0..nodes).filter(|&k| !alpha[k]).collect();
        if fg_idx.is_empty() || bg_idx.is_empty() {
            break;
        }
        if iter > 0 {
            let fg_comp = assign_components(&colour, channels, &fg_idx, &fg_gmm);
            let bg_comp = assign_components(&colour, channels, &bg_idx, &bg_gmm);
            fg_gmm = fit_gmm(&colour, channels, &fg_idx, &fg_comp, fg_gmm.len());
            bg_gmm = fit_gmm(&colour, channels, &bg_idx, &bg_comp, bg_gmm.len());
        }
        let mut g = FlowGraph::new(nodes);
        for k in 0..nodes {
            cx.poll(k)?;
            match role[k] {
                1 => g.add_terminal(k, hard, 0.),
                2 => g.add_terminal(k, 0., hard),
                _ => {
                    let z = &colour[k * channels..(k + 1) * channels];
                    let e_fg = gmm_nll(z, &fg_gmm);
                    let e_bg = gmm_nll(z, &bg_gmm);
                    g.add_terminal(k, (e_bg - e_fg).max(0.), (e_fg - e_bg).max(0.));
                }
            }
        }
        for (&(p, q), &w) in pairs.iter().zip(&weights) {
            g.add_edge(p, q, w);
        }
        let cut = g.solve(&mut |i| cx.poll(i))?;
        if cut.source_side == alpha {
            break;
        }
        alpha = cut.source_side;
    }

    let bw = build_output(n, &node, &alpha, &roi, &seed_role, &fore_pixel);
    value(cx, l.with(bw, Kind::Logical))
}

fn build_output(
    n: usize,
    node: &impl Fn(usize) -> Option<usize>,
    alpha: &[bool],
    roi: &[bool],
    seed_role: &[u8],
    fore_pixel: &[bool],
) -> Vec<f64> {
    (0..n)
        .map(|i| {
            let fg =
                node(i).is_some_and(|k| alpha[k] && (roi[i] || seed_role[k] == 1 || fore_pixel[i]));
            f64::from(u8::from(fg))
        })
        .collect()
}

/// Optional seed pixels (0-based linear indices into L) from a mask the size of
/// L or a vector of 1-based linear indices; empty masks/indices are allowed.
fn optional_seeds(cx: &Cx, v: &Value, l: &Img, what: &str) -> Result<Vec<usize>> {
    let n = l.len();
    let is_logical = matches!(v, Value::Logical(_));
    let s = image(cx, v).map_err(|_| {
        format!(
            "{}: {what} seeds must be a logical mask or numeric linear indices",
            cx.name
        )
    })?;
    if s.dims == l.dims {
        Ok(s.data
            .iter()
            .enumerate()
            .filter(|&(_, &x)| x != 0.)
            .map(|(i, _)| i)
            .collect())
    } else if is_logical {
        cx.err(format!("the {what} mask must be the same size as L"))
    } else {
        let idx = numbers(cx, v, what)?;
        let mut out = Vec::with_capacity(idx.len());
        for x in idx {
            if !x.is_finite() || x.fract() != 0. || x < 1. || x > n as f64 {
                return cx.err(format!(
                    "{what} seed indices must be integers from 1 to {n} (numel(L))"
                ));
            }
            out.push(x as usize - 1);
        }
        Ok(out)
    }
}

/// One full-covariance Gaussian component (1-D or 3-D), stored as its lower
/// Cholesky factor so Mahalanobis distances use forward substitution.
#[derive(Clone, Debug)]
struct GmmComp {
    dim: usize,
    pi: f64,
    mu: [f64; 3],
    /// Lower-triangular Cholesky factor L of Sigma (row-major 3x3).
    chol: [[f64; 3]; 3],
    log_det: f64,
}

impl GmmComp {
    fn nll(&self, z: &[f64]) -> f64 {
        let maha2 = if self.dim == 1 {
            let y0 = (z[0] - self.mu[0]) / self.chol[0][0];
            y0 * y0
        } else {
            let d0 = z[0] - self.mu[0];
            let d1 = z[1] - self.mu[1];
            let d2 = z[2] - self.mu[2];
            let y0 = d0 / self.chol[0][0];
            let y1 = (d1 - self.chol[1][0] * y0) / self.chol[1][1];
            let y2 = (d2 - self.chol[2][0] * y0 - self.chol[2][1] * y1) / self.chol[2][2];
            y0 * y0 + y1 * y1 + y2 * y2
        };
        -self.pi.ln() + 0.5 * self.log_det + 0.5 * maha2
    }
}

fn gmm_nll(z: &[f64], comps: &[GmmComp]) -> f64 {
    if comps.is_empty() {
        return 1e6;
    }
    let mut nlls = [0.0f64; GMM_K];
    let count = comps.len().min(GMM_K);
    let mut min_nll = f64::INFINITY;
    for (i, c) in comps.iter().take(count).enumerate() {
        let v = c.nll(z);
        nlls[i] = v;
        if v < min_nll {
            min_nll = v;
        }
    }
    let sum_exp: f64 = nlls[..count].iter().map(|&v| (-(v - min_nll)).exp()).sum();
    min_nll - sum_exp.ln()
}

fn assign_components(colour: &[f64], dim: usize, indices: &[usize], gmm: &[GmmComp]) -> Vec<usize> {
    indices
        .iter()
        .map(|&k| {
            let z = &colour[k * dim..(k + 1) * dim];
            gmm.iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.nll(z).total_cmp(&b.nll(z)))
                .map(|(j, _)| j)
                .unwrap_or(0)
        })
        .collect()
}

// index drives cov[r][c] and diagonal cov[r][r]
#[allow(clippy::needless_range_loop)]
fn fit_gmm(
    colour: &[f64],
    dim: usize,
    indices: &[usize],
    comp: &[usize],
    k: usize,
) -> Vec<GmmComp> {
    let m = indices.len();
    if m == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(k);
    for j in 0..k {
        let mut count = 0usize;
        let mut mu = [0.0f64; 3];
        for (&node_idx, &c_idx) in indices.iter().zip(comp) {
            if c_idx == j {
                count += 1;
                for c in 0..dim {
                    mu[c] += colour[node_idx * dim + c];
                }
            }
        }
        if count == 0 {
            continue;
        }
        let inv_n = 1.0 / count as f64;
        for m in mu.iter_mut().take(dim) {
            *m *= inv_n;
        }
        let mut cov = [[0.0f64; 3]; 3];
        for (&node_idx, &c_idx) in indices.iter().zip(comp) {
            if c_idx == j {
                let mut d = [0.0f64; 3];
                for c in 0..dim {
                    d[c] = colour[node_idx * dim + c] - mu[c];
                }
                for r in 0..dim {
                    for c in 0..=r {
                        cov[r][c] += d[r] * d[c];
                    }
                }
            }
        }
        for r in 0..dim {
            for c in 0..=r {
                cov[r][c] *= inv_n;
            }
            cov[r][r] += COV_REG;
        }
        let mut chol = [[0.0f64; 3]; 3];
        let log_det = if dim == 1 {
            let l00 = cov[0][0].max(COV_REG).sqrt();
            chol[0][0] = l00;
            2.0 * l00.ln()
        } else {
            let l00 = cov[0][0].max(COV_REG).sqrt();
            let l10 = cov[1][0] / l00;
            let l11 = (cov[1][1] - l10 * l10).max(COV_REG).sqrt();
            let l20 = cov[2][0] / l00;
            let l21 = (cov[2][1] - l20 * l10) / l11;
            let l22 = (cov[2][2] - l20 * l20 - l21 * l21).max(COV_REG).sqrt();
            chol[0][0] = l00;
            chol[1][0] = l10;
            chol[1][1] = l11;
            chol[2][0] = l20;
            chol[2][1] = l21;
            chol[2][2] = l22;
            2.0 * (l00.ln() + l11.ln() + l22.ln())
        };
        out.push(GmmComp {
            dim,
            pi: count as f64 / m as f64,
            mu,
            chol,
            log_det,
        });
    }
    out
}

/// Deterministic Lloyd k-means (20 iterations) started from up to `k` evenly
/// spaced unique sorted colours; returns the cluster index of each node in `indices`.
fn kmeans_assign(
    cx: &Cx,
    colour: &[f64],
    dim: usize,
    indices: &[usize],
    k: usize,
) -> Result<Vec<usize>> {
    let m = indices.len();
    if m == 0 {
        return Ok(Vec::new());
    }
    let mut rows: Vec<&[f64]> = indices
        .iter()
        .map(|&idx| &colour[idx * dim..(idx + 1) * dim])
        .collect();
    rows.sort_by(|a, b| {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| x.total_cmp(y))
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.dedup();
    let u = rows.len();
    let kc = u.min(k);
    let mut centres: Vec<f64> = if u <= k {
        rows.iter().flat_map(|r| r.iter().copied()).collect()
    } else {
        (0..k)
            .flat_map(|c| rows[c * (u - 1) / (k - 1)].iter().copied())
            .collect()
    };
    let d2 = |p: &[f64], c: &[f64]| -> f64 { p.iter().zip(c).map(|(a, b)| (a - b).powi(2)).sum() };
    let mut assign = vec![0usize; m];
    for _ in 0..20 {
        cx.check()?;
        for (r, &idx) in indices.iter().enumerate() {
            let p = &colour[idx * dim..(idx + 1) * dim];
            assign[r] = (0..kc)
                .min_by(|&x, &y| {
                    d2(p, &centres[x * dim..(x + 1) * dim])
                        .total_cmp(&d2(p, &centres[y * dim..(y + 1) * dim]))
                })
                .unwrap_or(0);
        }
        let mut sum = vec![0f64; kc * dim];
        let mut count = vec![0usize; kc];
        for (r, &idx) in indices.iter().enumerate() {
            let j = assign[r];
            count[j] += 1;
            for c in 0..dim {
                sum[j * dim + c] += colour[idx * dim + c];
            }
        }
        for j in 0..kc {
            if count[j] > 0 {
                for c in 0..dim {
                    centres[j * dim + c] = sum[j * dim + c] / count[j] as f64;
                }
            }
        }
    }
    Ok(assign)
}
