//! imwarp of a volume by a 3-D transformation (affinetform3d, rigidtform3d,
//! simtform3d, transltform3d, affine3d, rigid3d), written from the public
//! MathWorks imwarp reference page; no MathWorks code.
//!
//! The rules are those of the 2-D warp (warp.rs) with one more axis: every
//! output voxel centre (world coordinates of the output view RB, an imref3d)
//! goes through the inverse transformation into input world coordinates,
//! then RA's world-to-intrinsic map, and is sampled with nearest, trilinear
//! or tricubic (Keys a = -0.5, separable) interpolation. Points inside the
//! voxel-centre hull [1, n] x [1, m] x [1, p] (1e-9 snap) are interpolated,
//! taps past the border repeat the edge voxel, other points get the fill
//! value; SmoothEdges pads with the fill value (hull grows by 2 voxels).
//! The default view is the bounding box of the transformed world limits at
//! RA's voxel extents, widened evenly to whole voxels.
use super::super::image_basic;
use super::imref3d::Imref3d;
use super::tform3d::Tform3d;
use super::warp::{Interp, Sampling};
use crate::Result;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

const WHO: &str = "imwarp";
/// Output voxels per cancellation poll and per parallel work item.
const BLOCK: usize = 1 << 15;
/// Work (output voxels times (taps + 12)) from which blocks run on the
/// worker pool: the 2-D warp's measured threshold (warp.rs PAR_WORK).
const PAR_WORK: usize = 1 << 22;
const SNAP: f64 = 1e-9;
const PAD: f64 = 2.;

/// The default output view of `imwarp(V, RA, tform)`.
pub(in crate::engine) fn default_view(ra: &Imref3d, t: &Tform3d) -> Result<Imref3d> {
    let out = t.output_limits(ra.limits);
    let extents = ra.extents();
    let mut counts = [0.; 3];
    let mut limits = [[0.; 2]; 3];
    for j in 0..3 {
        let span = out[j][1] - out[j][0];
        let pixels = span / extents[j];
        if !(out[j][0].is_finite() && out[j][1].is_finite() && pixels.is_finite()) {
            return Err(format!(
                "{WHO}: the transformed volume has no finite bounding box"
            ));
        }
        let count = (pixels - 1e-9).ceil().max(1.);
        if count > crate::matrix::MAX_ELEMENTS as f64 {
            return Err(format!(
                "{WHO}: the output would have {count} voxels along one axis (more than the {}-element limit); give a smaller 'OutputView'",
                crate::matrix::MAX_ELEMENTS
            ));
        }
        let nudge = (count * extents[j] - span) / 2.;
        counts[j] = count;
        limits[j] = [out[j][0] - nudge, out[j][1] + nudge];
    }
    // Limits are x, y, z; ImageSize is rows (y), columns (x), planes (z).
    Imref3d::with_limits([counts[1], counts[0], counts[2]], limits)
        .map_err(|m| format!("{WHO}: {m}"))
}

fn keys(s: f64) -> f64 {
    let a = s.abs();
    if a <= 1. {
        (1.5 * a - 2.5) * a * a + 1.
    } else if a < 2. {
        ((-0.5 * a + 2.5) * a - 4.) * a + 2.
    } else {
        0.
    }
}

/// One m-by-n-by-p column-major volume with its sampling rule.
pub(super) struct Sampler<'a> {
    pub(super) vol: &'a [f64],
    pub(super) size: [i64; 3],
    pub(super) s: Sampling,
    pub(super) lo: f64,
    /// Hull upper bounds along x (columns), y (rows), z (planes).
    pub(super) hi: [f64; 3],
}

impl Sampler<'_> {
    /// Voxel (r, c, k), 1-based.
    fn at(&self, r: i64, c: i64, k: i64) -> f64 {
        let [m, n, p] = self.size;
        if self.s.smooth && (r < 1 || c < 1 || k < 1 || r > m || c > n || k > p) {
            return self.s.fill;
        }
        let (r, c, k) = (r.clamp(1, m), c.clamp(1, n), k.clamp(1, p));
        self.vol[((k - 1) * m * n + (c - 1) * m + (r - 1)) as usize]
    }
    fn combine<const N: usize>(&self, start: [i64; 3], w: [[f64; N]; 3]) -> f64 {
        let mut total = 0.;
        for (a, wz) in w[2].into_iter().enumerate() {
            if wz == 0. {
                continue;
            }
            let mut plane = 0.;
            for (b, wy) in w[1].into_iter().enumerate() {
                if wy == 0. {
                    continue;
                }
                let mut row = 0.;
                for (c, wx) in w[0].into_iter().enumerate() {
                    if wx != 0. {
                        row += wx
                            * self.at(
                                start[1] + b as i64,
                                start[0] + c as i64,
                                start[2] + a as i64,
                            );
                    }
                }
                plane += wy * row;
            }
            total += wz * plane;
        }
        total
    }
    /// The value at intrinsic point (x, y, z).
    pub(super) fn value(&self, p: [f64; 3]) -> f64 {
        let mut q = p;
        for (v, &hi) in q.iter_mut().zip(&self.hi) {
            if *v < self.lo && *v >= self.lo - SNAP {
                *v = self.lo;
            } else if *v > hi && *v <= hi + SNAP {
                *v = hi;
            }
            if !(self.lo <= *v && *v <= hi) {
                return self.s.fill;
            }
        }
        let f = q.map(f64::floor);
        let d = [q[0] - f[0], q[1] - f[1], q[2] - f[2]];
        match self.s.interp {
            Interp::Nearest => self.at(
                q[1].round() as i64,
                q[0].round() as i64,
                q[2].round() as i64,
            ),
            Interp::Linear => self.combine(f.map(|v| v as i64), d.map(|t| [1. - t, t])),
            Interp::Cubic => self.combine(
                f.map(|v| v as i64 - 1),
                d.map(|t| [keys(1. + t), keys(t), keys(1. - t), keys(2. - t)]),
            ),
        }
    }
}

/// Warps the `fills.len()` volumes of `data` (each `size` = [m, n, p],
/// column-major) onto `rb`: output voxel centres map through the inverse of
/// `t` into `ra`'s intrinsic coordinates. Returns the volumes one after
/// another, each `rb.ImageSize`.
#[allow(clippy::too_many_arguments)]
pub(in crate::engine) fn warp(
    cancel: &AtomicBool,
    data: &[f64],
    size: [usize; 3],
    fills: &[f64],
    interp: Interp,
    smooth: bool,
    ra: &Imref3d,
    t: &Tform3d,
    rb: &Imref3d,
) -> Result<Vec<f64>> {
    let len = size[0] * size[1] * size[2];
    assert_eq!(data.len(), len * fills.len(), "volume sizes");
    let [rows, cols, planes] = rb.size.map(|v| v as usize);
    let n = rows * cols * planes;
    let pad = if smooth { PAD } else { 0. };
    let samplers: Vec<Sampler> = fills
        .iter()
        .enumerate()
        .map(|(k, &fill)| Sampler {
            vol: &data[k * len..(k + 1) * len],
            size: size.map(|v| v as i64),
            s: Sampling {
                interp,
                fill,
                smooth,
            },
            lo: 1. - pad,
            hi: [
                size[1] as f64 + pad,
                size[0] as f64 + pad,
                size[2] as f64 + pad,
            ],
        })
        .collect();
    let eb = rb.extents();
    let ea = ra.extents();
    let mut out = vec![0.; n * fills.len()];
    let mut items: Vec<Vec<&mut [f64]>> = (0..n.div_ceil(BLOCK))
        .map(|_| Vec::with_capacity(fills.len()))
        .collect();
    for vol in out.chunks_mut(n.max(1)) {
        for (b, chunk) in vol.chunks_mut(BLOCK).enumerate() {
            items[b].push(chunk);
        }
    }
    let work = |(b, mut slices): (usize, Vec<&mut [f64]>)| -> Result<()> {
        image_basic::cancelled(cancel)?;
        let count = slices.first().map_or(0, |s| s.len());
        let (mut x, mut y, mut z) = (vec![0.; count], vec![0.; count], vec![0.; count]);
        for k in 0..count {
            let idx = b * BLOCK + k;
            let (i, j, l) = (idx % rows, (idx / rows) % cols, idx / (rows * cols));
            x[k] = rb.limits[0][0] + ((j + 1) as f64 - 0.5) * eb[0];
            y[k] = rb.limits[1][0] + ((i + 1) as f64 - 0.5) * eb[1];
            z[k] = rb.limits[2][0] + ((l + 1) as f64 - 0.5) * eb[2];
        }
        t.map(&mut x, &mut y, &mut z, true, || {
            image_basic::cancelled(cancel)
        })
        .map_err(|m| format!("{WHO}: {m}"))?;
        for k in 0..count {
            x[k] = 0.5 + (x[k] - ra.limits[0][0]) / ea[0];
            y[k] = 0.5 + (y[k] - ra.limits[1][0]) / ea[1];
            z[k] = 0.5 + (z[k] - ra.limits[2][0]) / ea[2];
        }
        for (dst, sampler) in slices.iter_mut().zip(&samplers) {
            for (k, d) in dst.iter_mut().enumerate() {
                *d = sampler.value([x[k], y[k], z[k]]);
            }
        }
        Ok(())
    };
    let taps = match interp {
        Interp::Nearest => 1,
        Interp::Linear => 8,
        Interp::Cubic => 64,
    };
    let work_size = n.saturating_mul(taps * fills.len() + 12);
    if work_size >= PAR_WORK && crate::parallel::current_worker_count() > 1 {
        items.into_par_iter().enumerate().try_for_each(work)?;
    } else {
        items.into_iter().enumerate().try_for_each(work)?;
    }
    Ok(out)
}
