//! `imsegfmm`: segmentation by fast marching geodesic distance.
//!
//! Clean room: documented behaviour (signatures, seed forms, normalised
//! distance output, BW = D <= thresh) and the published first-order fast
//! marching method: Sethian, "A fast marching level set method for
//! monotonically advancing fronts", PNAS 93(4), 1996.  The arrival time T solves
//! |grad T| = 1 / W on the unit grid with the upwind quadratic over the
//! 4-neighbour (2-D) or 6-neighbour (3-D) stencil; pixels with W = 0 are never
//! reached.  D = T / max(finite T); unreached pixels get D = Inf.
use super::{Cx, Img, Kind, check_elements, image, numbers, scalar, value};
use crate::Result;
use crate::engine::Value;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Heap entry ordered by smallest time first (ties by smaller index).
#[derive(PartialEq)]
struct Trial(f64, usize);
impl Eq for Trial {}
impl PartialOrd for Trial {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Trial {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

/// `[BW, D] = imsegfmm(W, mask, thresh)`, `imsegfmm(W, C, R, thresh)`,
/// `imsegfmm(W, C, R, P, thresh)`.
pub(super) fn imsegfmm(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if !(3..=5).contains(&args.len()) {
        return cx.err(
            "expected imsegfmm(W, mask, thresh), imsegfmm(W, C, R, thresh) or imsegfmm(W, C, R, P, thresh)",
        );
    }
    let w: Img = image(cx, &args[0])?;
    if w.dims.len() > 3 {
        return cx.err("W must be a 2-D or 3-D array");
    }
    if w.data.iter().any(|v| v.is_nan()) {
        return cx.err("W must not contain NaN");
    }
    if w.data.iter().any(|&v| v < 0.) {
        return cx.err("W must be non-negative");
    }
    let dims = [w.rows(), w.cols(), w.planes()];
    let n = w.len();
    check_elements(cx, 3 * n)?;
    let thresh = scalar(cx, &args[args.len() - 1], "thresh")?;
    if !(0. ..=1.).contains(&thresh) {
        return cx.err("thresh must be a scalar in [0, 1]");
    }
    let seeds: Vec<usize> = if args.len() == 3 {
        let mask = image(cx, &args[1])?;
        if mask.dims != w.dims {
            return cx.err("mask must be the same size as W");
        }
        (0..n).filter(|&i| mask.data[i] != 0.).collect()
    } else {
        let three = args.len() == 5;
        if w.dims.len() == 3 && !three {
            return cx.err("a 3-D W needs seed coordinates C, R and P");
        }
        let c = numbers(cx, &args[1], "C")?;
        let r = numbers(cx, &args[2], "R")?;
        let p = if three {
            numbers(cx, &args[3], "P")?
        } else {
            vec![1.; c.len()]
        };
        if c.len() != r.len() || c.len() != p.len() {
            return cx.err("seed coordinate vectors must have the same length");
        }
        let index = |v: f64, size: usize, what: &str| -> Result<usize> {
            if v.fract() != 0. || v < 1. || v > size as f64 {
                return cx.err(format!(
                    "{what} seed coordinates must be integers from 1 to {size}"
                ));
            }
            Ok(v as usize - 1)
        };
        let mut s = Vec::with_capacity(c.len());
        for k in 0..c.len() {
            let (cc, rr, pp) = (
                index(c[k], dims[1], "C")?,
                index(r[k], dims[0], "R")?,
                index(p[k], dims[2], "P")?,
            );
            s.push(rr + dims[0] * (cc + dims[1] * pp));
        }
        s
    };
    if seeds.is_empty() {
        return cx.err("at least one seed location is required");
    }
    let t = march(cx, dims, &w.data, &seeds)?;
    let max = t
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0., f64::max);
    let d: Vec<f64> = if max > 0. {
        t.iter().map(|v| v / max).collect()
    } else {
        t
    };
    let bw: Vec<f64> = d
        .iter()
        .map(|&v| f64::from(u8::from(v <= thresh)))
        .collect();
    Ok(vec![
        value(cx, w.with(bw, Kind::Logical))?,
        value(cx, w.with(d, Kind::Double))?,
    ])
}

/// First-order fast marching arrival times from `seeds` with speed `w`.
fn march(cx: &Cx, dims: [usize; 3], w: &[f64], seeds: &[usize]) -> Result<Vec<f64>> {
    let n = w.len();
    let strides = [1, dims[0], dims[0] * dims[1]];
    let mut t = vec![f64::INFINITY; n];
    let mut frozen = vec![false; n];
    let mut heap = BinaryHeap::new();
    for &s in seeds {
        t[s] = 0.;
        heap.push(Trial(0., s));
    }
    // Coordinate of linear index `i` along `axis`.
    let coord = |i: usize, axis: usize| (i / strides[axis]) % dims[axis];
    let mut popped = 0usize;
    while let Some(Trial(v, p)) = heap.pop() {
        if frozen[p] || v > t[p] {
            continue;
        }
        cx.poll(popped)?;
        popped += 1;
        frozen[p] = true;
        for axis in 0..3 {
            let k = coord(p, axis);
            for q in [
                (k > 0).then(|| p - strides[axis]),
                (k + 1 < dims[axis]).then(|| p + strides[axis]),
            ]
            .into_iter()
            .flatten()
            {
                if frozen[q] || w[q] <= 0. {
                    continue;
                }
                // Smallest frozen neighbour time along each axis.
                let mut vals: Vec<f64> = (0..3)
                    .filter_map(|b| {
                        let kb = coord(q, b);
                        let lo = (kb > 0).then(|| q - strides[b]);
                        let hi = (kb + 1 < dims[b]).then(|| q + strides[b]);
                        [lo, hi]
                            .into_iter()
                            .flatten()
                            .filter(|&j| frozen[j])
                            .map(|j| t[j])
                            .min_by(f64::total_cmp)
                    })
                    .collect();
                vals.sort_by(f64::total_cmp);
                let f = 1. / w[q];
                let mut new = vals[0] + f;
                for m in 2..=vals.len() {
                    if new > vals[m - 1] {
                        let s1: f64 = vals[..m].iter().sum();
                        let s2: f64 = vals[..m].iter().map(|x| x * x).sum();
                        let mf = m as f64;
                        new = (s1 + (s1 * s1 - mf * (s2 - f * f)).max(0.).sqrt()) / mf;
                    }
                }
                if new < t[q] {
                    t[q] = new;
                    heap.push(Trial(new, q));
                }
            }
        }
    }
    Ok(t)
}
