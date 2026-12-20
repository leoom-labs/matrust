//! `imseggeodesic`: colour segmentation by geodesic distance from scribbles.
//!
//! Clean room: documented behaviour (signatures with two or three scribble
//! masks, AdaptiveChannelWeighting and Threshold name-values, label and
//! probability outputs) and the published method: Bai & Sapiro, "Geodesic
//! matting: a framework for fast interactive image and video segmentation and
//! matting", IJCV 82(2), 2009.
//!
//! Model used here (our choice where the doc gives no formula):
//! - The RGB image is converted to L*a*b*.  Each channel is quantised into 64
//!   equal bins over its image range; per region a channel histogram of the
//!   scribble pixels is smoothed with a Gaussian of sigma 1 bin and normalised
//!   (a kernel density estimate).
//! - Likelihood of region l at pixel x: prod_c (h_lc(x_c) + 1e-6)^w_c with
//!   w_c = 1, or with AdaptiveChannelWeighting w_c proportional to the mean
//!   pairwise histogram separation 1 - sum sqrt(h_lc h_jc) of channel c
//!   (weights sum to 3).  Pl(x) = likelihood_l / sum_j likelihood_j.
//! - D_l(x) = shortest 8-neighbour path from the scribbles of l with step cost
//!   |Pl(p) - Pl(q)| + 1e-6 * step length (the path integral of |grad Pl|;
//!   the tiny length term breaks ties toward the nearer scribble).
//! - L = argmin_l D_l; output P_l = (1 / D_l) / sum_j (1 / D_j) (1 at the
//!   scribbles of l); pixels whose largest P is below Threshold get L = 0.
use super::superpixels::flag;
use super::{Cx, Img, Kind, check_elements, double, image, scalar, text_of, value};
use crate::Result;
use crate::engine::Value;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

const BINS: usize = 64;
const FLOOR: f64 = 1e-6;
const STEP: f64 = 1e-6;

/// True when the first argument is M-by-N-by-3 (convert it to L*a*b*).
pub(super) fn is_rgb(args: &[Value]) -> bool {
    args.first().is_some_and(|v| {
        let d = v.dims();
        d.len() == 3 && d[2] == 3
    })
}

#[derive(PartialEq)]
struct Item(f64, usize);
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Item {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

/// `[L, P] = imseggeodesic(RGB, BW1, BW2[, BW3], Name, Value, ...)`; `lab` is
/// RGB converted by rgb2lab.
pub(super) fn imseggeodesic(cx: &Cx, args: &[Value], lab: Option<Value>) -> Result<Vec<Value>> {
    let masks = args
        .iter()
        .skip(1)
        .take_while(|v| text_of(v).is_none())
        .count();
    if !(masks == 2 || masks == 3) {
        return cx
            .err("expected imseggeodesic(RGB, BW1, BW2) or imseggeodesic(RGB, BW1, BW2, BW3)");
    }
    let rgb = image(cx, &args[0])?;
    if !(rgb.dims.len() == 3 && rgb.dims[2] == 3) {
        return cx.err("RGB must be an M-by-N-by-3 truecolor image");
    }
    let (rows, cols) = (rgb.rows(), rgb.cols());
    let n = rows * cols;
    if n == 0 {
        return cx.err("RGB must not be empty");
    }
    let mut adaptive = false;
    let mut threshold = 0.;
    let rest = &args[1 + masks..];
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.chunks(2) {
        let key = text_of(&pair[0]).unwrap_or_default();
        match key.to_ascii_lowercase().as_str() {
            "adaptivechannelweighting" => {
                adaptive = flag(cx, &pair[1], "AdaptiveChannelWeighting")?;
            }
            "threshold" => {
                threshold = scalar(cx, &pair[1], "Threshold")?;
                if !(0. ..=1.).contains(&threshold) {
                    return cx.err("Threshold must be a scalar in [0, 1]");
                }
            }
            _ => return cx.err(format!("unknown option '{key}'")),
        }
    }
    check_elements(cx, (2 * masks + 4) * n)?;
    let mut owner = vec![usize::MAX; n];
    let mut seeds: Vec<Vec<usize>> = Vec::with_capacity(masks);
    for j in 0..masks {
        let bw = image(cx, &args[1 + j])?;
        if bw.dims.len() != 2 || bw.rows() != rows || bw.cols() != cols {
            return cx.err(format!(
                "BW{} must be a 2-D mask of size {rows}-by-{cols} (the size of RGB(:,:,1))",
                j + 1
            ));
        }
        let mut s = Vec::new();
        for (i, &v) in bw.data.iter().enumerate() {
            if v != 0. {
                if owner[i] != usize::MAX {
                    return cx.err(format!(
                        "BW{} and BW{} must not overlap",
                        owner[i] + 1,
                        j + 1
                    ));
                }
                owner[i] = j;
                s.push(i);
            }
        }
        if s.is_empty() {
            return cx.err(format!("BW{} must mark at least one pixel", j + 1));
        }
        seeds.push(s);
    }
    let feat = match lab {
        Some(v) => image(cx, &v)?.data,
        None => return cx.err("internal: missing L*a*b* conversion"),
    };
    if feat.iter().any(|v| !v.is_finite()) {
        return cx.err("RGB must not contain NaN or Inf");
    }
    let prob = likelihoods(cx, &feat, n, &seeds, adaptive)?;
    let mut dist = Vec::with_capacity(masks);
    for (l, s) in seeds.iter().enumerate() {
        dist.push(geodesic(cx, rows, cols, &prob[l * n..(l + 1) * n], s)?);
    }
    let mut labels = vec![0.; n];
    let mut p = vec![0.; masks * n];
    for i in 0..n {
        cx.poll(i)?;
        let best = (0..masks)
            .min_by(|&a, &b| dist[a][i].total_cmp(&dist[b][i]))
            .unwrap_or(0);
        let zeros = (0..masks).filter(|&l| dist[l][i] == 0.).count();
        if zeros > 0 {
            for l in 0..masks {
                p[l * n + i] = f64::from(u8::from(dist[l][i] == 0.)) / zeros as f64;
            }
        } else {
            let total: f64 = (0..masks).map(|l| 1. / dist[l][i]).sum();
            for l in 0..masks {
                p[l * n + i] = 1. / dist[l][i] / total;
            }
        }
        let top = (0..masks).map(|l| p[l * n + i]).fold(0., f64::max);
        labels[i] = if top < threshold {
            0.
        } else {
            (best + 1) as f64
        };
    }
    let p_img = Img {
        dims: vec![rows, cols, masks],
        data: p,
        kind: Kind::Double,
    };
    Ok(vec![double(rows, cols, labels)?, value(cx, p_img)?])
}

/// Per-region colour probabilities Pl(x), stacked region by region.
fn likelihoods(
    cx: &Cx,
    feat: &[f64],
    n: usize,
    seeds: &[Vec<usize>],
    adaptive: bool,
) -> Result<Vec<f64>> {
    let k = seeds.len();
    let mut bins = vec![0usize; 3 * n];
    for c in 0..3 {
        let ch = &feat[c * n..(c + 1) * n];
        let lo = ch.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = ch.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        for i in 0..n {
            bins[c * n + i] = if hi > lo {
                (((ch[i] - lo) / (hi - lo) * BINS as f64) as usize).min(BINS - 1)
            } else {
                0
            };
        }
    }
    // Smoothed, normalised histograms hist[(l * 3 + c) * BINS + b].
    let kernel: Vec<f64> = (-3i32..=3)
        .map(|d| (-0.5 * f64::from(d * d)).exp())
        .collect();
    let mut hist = vec![0.; k * 3 * BINS];
    for (l, s) in seeds.iter().enumerate() {
        for c in 0..3 {
            let mut raw = [0f64; BINS];
            for &i in s {
                raw[bins[c * n + i]] += 1.;
            }
            let h = &mut hist[(l * 3 + c) * BINS..(l * 3 + c + 1) * BINS];
            for (b, slot) in h.iter_mut().enumerate() {
                *slot = (0..7)
                    .filter_map(|t| {
                        let src = b as i64 + t as i64 - 3;
                        (0..BINS as i64)
                            .contains(&src)
                            .then(|| raw[src as usize] * kernel[t])
                    })
                    .sum();
            }
            let total: f64 = h.iter().sum();
            h.iter_mut().for_each(|v| *v /= total);
        }
    }
    let mut weights = [1f64; 3];
    if adaptive && k > 1 {
        let mut sep = [0f64; 3];
        for (c, slot) in sep.iter_mut().enumerate() {
            let mut pairs = 0.;
            for a in 0..k {
                for b in a + 1..k {
                    let ha = &hist[(a * 3 + c) * BINS..(a * 3 + c + 1) * BINS];
                    let hb = &hist[(b * 3 + c) * BINS..(b * 3 + c + 1) * BINS];
                    let bc: f64 = ha.iter().zip(hb).map(|(x, y)| (x * y).sqrt()).sum();
                    *slot += (1. - bc).max(0.);
                    pairs += 1.;
                }
            }
            *slot /= pairs;
        }
        let total: f64 = sep.iter().sum();
        if total > 0. {
            weights = sep.map(|s| 3. * s / total);
        }
    }
    let mut prob = vec![0.; k * n];
    let mut logs = vec![0.; k];
    for i in 0..n {
        cx.poll(i)?;
        for (l, slot) in logs.iter_mut().enumerate() {
            *slot = (0..3)
                .map(|c| weights[c] * (hist[(l * 3 + c) * BINS + bins[c * n + i]] + FLOOR).ln())
                .sum();
        }
        let top = logs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let total: f64 = logs.iter().map(|v| (v - top).exp()).sum();
        for l in 0..k {
            prob[l * n + i] = (logs[l] - top).exp() / total;
        }
    }
    Ok(prob)
}

/// Dijkstra geodesic distance over the 8-neighbour grid with step cost
/// |P(p) - P(q)| + STEP * length.
fn geodesic(cx: &Cx, rows: usize, cols: usize, p: &[f64], seeds: &[usize]) -> Result<Vec<f64>> {
    let n = rows * cols;
    let mut d = vec![f64::INFINITY; n];
    let mut done = vec![false; n];
    let mut heap = BinaryHeap::new();
    for &s in seeds {
        d[s] = 0.;
        heap.push(Item(0., s));
    }
    let mut popped = 0usize;
    while let Some(Item(v, i)) = heap.pop() {
        if done[i] || v > d[i] {
            continue;
        }
        cx.poll(popped)?;
        popped += 1;
        done[i] = true;
        let (r, c) = ((i % rows) as i64, (i / rows) as i64);
        for (dr, dc) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (rr, cc) = (r + dr, c + dc);
            if rr < 0 || cc < 0 || rr >= rows as i64 || cc >= cols as i64 {
                continue;
            }
            let q = rr as usize + rows * cc as usize;
            if done[q] {
                continue;
            }
            let len = if dr != 0 && dc != 0 {
                std::f64::consts::SQRT_2
            } else {
                1.
            };
            let nd = v + (p[q] - p[i]).abs() + STEP * len;
            if nd < d[q] {
                d[q] = nd;
                heap.push(Item(nd, q));
            }
        }
    }
    Ok(d)
}
