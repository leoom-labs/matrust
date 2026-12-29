//! imregtform and imregister (pieces 7c3a, 7c3b): intensity-based 2-D
//! registration, written from the public MathWorks imregtform/imregister
//! reference pages and the public ITK documentation (Apache-2.0, algorithm
//! reference only) of the regular step gradient descent and one-plus-one
//! evolutionary optimizers and the Mattes mutual information metric. No
//! MathWorks code or examples.
//!
//! The estimated map U goes from fixed world coordinates to moving world
//! coordinates (ITK's direction); the result is its inverse T (moving to
//! fixed), so imwarp(moving, T, 'OutputView', Rfixed) aligns moving with
//! fixed. U(x) = A (x - c) + c + t about the centre c of Rfixed's world
//! box, so rotation, scale and translation do not fight each other:
//!
//! - translation: A = I; rigid: A = R(theta); similarity: A = s R(theta);
//!   affine: A = [a b; d e]. Parameters [theta], [s theta], [a b d e], then
//!   [tx ty], in world units and radians.
//! - metric (MeanSquares): mean of (M(U x) - F(x))^2 over the fixed pixels
//!   whose U x lands inside the moving image (bilinear M; as in ITK, the
//!   half pixel beyond the outer pixel centres counts and repeats the edge
//!   value, so a small move from a grid-aligned start keeps every sample);
//!   the gradient uses central-difference images of M, sampled bilinearly.
//! - metric (MattesMutualInformation, Mattes et al. as ITK describes it):
//!   minus the mutual information of the joint histogram of fixed and moving
//!   values over the overlapping samples. NumberOfHistogramBins bins per
//!   image with two padding bins at each end, so the level's smallest..
//!   largest value spans bins 2..bins-2; a fixed value adds 1 to its bin
//!   (zero-order kernel), a moving value M(U x) spreads over four bins with
//!   the cubic B-spline (Parzen window). The analytic gradient differentiates
//!   the B-spline (Thevenaz and Unser); the fixed marginal does not move.
//!   Samples: every finite fixed pixel (UseAllPixels) or
//!   NumberOfSpatialSamples distinct ones drawn per level with a fixed seed.
//! - scales: parameter j is normalised by c_j = RMS over the fixed pixels of
//!   the shift (fixed pixels of the level) a unit change of it causes
//!   (ITK's "physical shift" scales). RegularStepGradientDescent steps
//!   in these normalised units, so one step length suits rotation, scale,
//!   shear and translation; step lengths are pixels of the current level.
//! - pyramid: each level halves both images with the [1 3 3 1]/8 filter over
//!   pixel pairs (same world box; the last pixel of an odd size repeats the
//!   edge); levels run coarse to fine and the world-unit parameters carry
//!   over unchanged, so translations in pixels double from level to level.
//! - OnePlusOneEvolutionary (ITK's rules, Styner et al.): per iteration a
//!   child = parent + A z with z standard normal (fixed seed, so runs
//!   repeat); a lower cost makes the child the parent and stretches A along
//!   z by GrowthFactor, otherwise A shrinks along z by GrowthFactor^(-1/4).
//!   A starts as InitialRadius times the identity in the normalised units
//!   above (pixels of the level) at every level; the level stops when the
//!   Frobenius norm of A is at most Epsilon or after MaximumIterations.
//!
//! The app (7c4) calls [`estimate`] with a progress callback.
use super::super::image_basic::{self, Img, Kind as ImageKind, registration_config as rc};
use super::super::{Engine, Execution, Value};
use super::{Geo, Imref2d, Interp, Kind, Sampling, Tform, geo_of, imref_of, new_object, tform_of};
use crate::Result;
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

/// Fixed samples per block: one cancellation poll and one parallel work item.
pub(super) const BLOCK: usize = 1 << 14;

/// Fixed samples from which a metric evaluation runs its blocks on the
/// worker pool. 2026-11-17, i7-12700KF under load (gate profile), affine,
/// 30 iterations: 512^2 257 ms on 1 worker, 178 ms on 8; 2048^2 4.96 s vs
/// 2.25 s; forcing the pool at 64^2 cost nothing measurable.
pub(super) const PAR_SAMPLES: usize = 1 << 16;

/// Pixels a dimension keeps at the coarsest pyramid level, at least.
pub(super) const MIN_LEVEL_PIXELS: usize = 4;

/// Most histogram bins per image of the Mattes metric (its joint histogram
/// has bins^2 entries).
pub(super) const MAX_BINS: usize = 4096;

/// Probabilities at or below this are empty histogram entries (ITK's).
pub(super) const TINY: f64 = 1e-16;

/// Seed of the spatial sample draws (plus the level number) and of the
/// evolutionary search.
pub(super) const SEED: u64 = 0x6d61_7472_7573_7463;

/// SplitMix64 with Box-Muller normal variates: small, fixed-seed, so a
/// registration repeats exactly.
pub(super) struct Random {
    state: u64,
    spare: Option<f64>,
}

impl Random {
    pub(super) fn new(seed: u64) -> Self {
        Random {
            state: seed,
            spare: None,
        }
    }
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in [0, n).
    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }
    /// Uniform in [0, 1).
    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller; both values of a pair are used).
    pub(super) fn normal(&mut self) -> f64 {
        if let Some(v) = self.spare.take() {
            return v;
        }
        let r = (-2. * libm::log(1. - self.uniform())).sqrt();
        let a = std::f64::consts::TAU * self.uniform();
        self.spare = Some(r * libm::sin(a));
        r * libm::cos(a)
    }
}

/// `wanted` distinct finite pixels of `data` (sorted indices), drawn with
/// a fixed seed for pyramid level `stage`; None when that is all of them.
pub(super) fn pick(data: &[f64], wanted: usize, stage: usize) -> Option<Vec<usize>> {
    let finite = data.iter().filter(|v| v.is_finite()).count();
    if wanted >= finite {
        return None;
    }
    let mut random = Random::new(SEED.wrapping_add(stage as u64));
    // Floyd's algorithm: `wanted` distinct positions among the finite ones.
    let mut chosen = HashSet::with_capacity(wanted);
    for j in finite - wanted..finite {
        let t = random.below(j + 1);
        if !chosen.insert(t) {
            chosen.insert(j);
        }
    }
    let mut positions: Vec<usize> = chosen.into_iter().collect();
    positions.sort_unstable();
    if finite == data.len() {
        return Some(positions);
    }
    // Position k among the finite pixels -> pixel index.
    let finite_indices = data
        .iter()
        .enumerate()
        .filter(|(_, v)| v.is_finite())
        .map(|(i, _)| i);
    let mut next = positions.into_iter().peekable();
    let mut out = Vec::with_capacity(wanted);
    for (k, i) in finite_indices.enumerate() {
        match next.peek() {
            None => break,
            Some(&want) if want == k => {
                out.push(i);
                next.next();
            }
            _ => {}
        }
    }
    Some(out)
}

/// The transformation model of imregtform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine) enum TransformType {
    Translation,
    Rigid,
    Similarity,
    Affine,
}

impl TransformType {
    const NAMES: [&'static str; 4] = ["translation", "rigid", "similarity", "affine"];
    const ALL: [Self; 4] = [
        Self::Translation,
        Self::Rigid,
        Self::Similarity,
        Self::Affine,
    ];
    /// A name or a unique prefix of one, any case.
    pub(in crate::engine) fn parse(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        let found: Vec<_> = Self::NAMES
            .iter()
            .zip(Self::ALL)
            .filter(|(n, _)| n.starts_with(&lower))
            .collect();
        match found.as_slice() {
            [(_, t)] => Some(*t),
            _ => None,
        }
    }
    pub(in crate::engine) fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
    pub(in crate::engine) fn kind(self) -> Kind {
        match self {
            Self::Translation => Kind::Transl,
            Self::Rigid => Kind::Rigid,
            Self::Similarity => Kind::Sim,
            Self::Affine => Kind::Affine,
        }
    }
}

/// U(x) = A (x - c) + c + t, fixed world to moving world.
#[derive(Clone, Copy, Debug)]
struct Model {
    ty: TransformType,
    c: [f64; 2],
}

/// Most parameters a model has.
const MAX_PARAMS: usize = 6;

impl Model {
    /// A and the offset b of U(x) = A x + b.
    fn map(&self, p: &[f64]) -> ([[f64; 2]; 2], [f64; 2]) {
        let a = match self.ty {
            TransformType::Translation => [[1., 0.], [0., 1.]],
            TransformType::Rigid => rotation(p[0]),
            TransformType::Similarity => {
                let r = rotation(p[1]);
                [
                    [p[0] * r[0][0], p[0] * r[0][1]],
                    [p[0] * r[1][0], p[0] * r[1][1]],
                ]
            }
            TransformType::Affine => [[p[0], p[1]], [p[2], p[3]]],
        };
        let n = p.len();
        if self.ty == TransformType::Translation {
            return (a, [p[0], p[1]]);
        }
        let [cx, cy] = self.c;
        let b = [
            cx + p[n - 2] - (a[0][0] * cx + a[0][1] * cy),
            cy + p[n - 1] - (a[1][0] * cx + a[1][1] * cy),
        ];
        (a, b)
    }
    /// The parameters of the fixed-to-moving map `u` (a transformation of
    /// this model's class).
    fn params(&self, u: &Tform) -> Vec<f64> {
        let a = u.matrix();
        if self.ty == TransformType::Translation {
            return vec![a[0][2], a[1][2]];
        }
        let (theta_scale, m): (Vec<f64>, [[f64; 2]; 2]) = match u {
            Tform::Transl(_) => (Vec::new(), [[1., 0.], [0., 1.]]),
            Tform::Rigid { angle, .. } => {
                let theta = angle.to_radians();
                (vec![theta], rotation(theta))
            }
            Tform::Sim { scale, angle, .. } => {
                let theta = angle.to_radians();
                let r = rotation(theta);
                (
                    vec![*scale, theta],
                    [
                        [scale * r[0][0], scale * r[0][1]],
                        [scale * r[1][0], scale * r[1][1]],
                    ],
                )
            }
            _ => {
                let m = [[a[0][0], a[0][1]], [a[1][0], a[1][1]]];
                (vec![m[0][0], m[0][1], m[1][0], m[1][1]], m)
            }
        };
        let [cx, cy] = self.c;
        let mut p = theta_scale;
        p.push(m[0][0] * cx + m[0][1] * cy + a[0][2] - cx);
        p.push(m[1][0] * cx + m[1][1] * cy + a[1][2] - cy);
        p
    }
    /// The parameters of the identity map.
    fn identity(&self) -> Vec<f64> {
        match self.ty {
            TransformType::Translation => vec![0.; 2],
            TransformType::Rigid => vec![0.; 3],
            TransformType::Similarity => vec![1., 0., 0., 0.],
            TransformType::Affine => vec![1., 0., 0., 1., 0., 0.],
        }
    }
    /// The moving-to-fixed transformation (the inverse of U), of the class
    /// of the transformation type.
    fn tform(&self, p: &[f64]) -> Result<Tform> {
        let (a, b) = self.map(p);
        let u = match self.ty {
            TransformType::Translation => return Tform::translation([-b[0], -b[1]]),
            TransformType::Rigid => Tform::rigid(p[0].to_degrees(), b)?,
            TransformType::Similarity => {
                if p[0].is_nan() || p[0] <= 0. {
                    return Err(format!("the estimated scale ({}) is not positive", p[0]));
                }
                Tform::similarity(p[0], p[1].to_degrees(), b)?
            }
            TransformType::Affine => Tform::affine([
                [a[0][0], a[0][1], b[0]],
                [a[1][0], a[1][1], b[1]],
                [0., 0., 1.],
            ])?,
        };
        u.inverse()
            .map_err(|_| "the estimated transformation is singular".into())
    }
}

/// `[cos -sin; sin cos]` of an angle in radians.
fn rotation(theta: f64) -> [[f64; 2]; 2] {
    let (s, c) = (libm::sin(theta), libm::cos(theta));
    [[c, -s], [s, c]]
}

/// Precomputed per-evaluation Jacobian helper (hoists sin/cos out of pixel
/// loops while preserving bit-for-bit identical arithmetic).
#[derive(Clone, Copy)]
struct ModelJacobian {
    ty: TransformType,
    c: [f64; 2],
    n: usize,
    s: f64,
    cos: f64,
    k: f64,
}

impl ModelJacobian {
    fn new(model: &Model, p: &[f64]) -> Self {
        let (s, cos, k) = match model.ty {
            TransformType::Rigid => (libm::sin(p[0]), libm::cos(p[0]), 1.),
            TransformType::Similarity => (libm::sin(p[1]), libm::cos(p[1]), p[0]),
            TransformType::Translation | TransformType::Affine => (0., 1., 1.),
        };
        ModelJacobian {
            ty: model.ty,
            c: model.c,
            n: p.len(),
            s,
            cos,
            k,
        }
    }
    /// dU/dp_j at the fixed world point (x, y), into `d[j]` = [dx, dy].
    #[inline]
    fn eval(&self, x: f64, y: f64, d: &mut [[f64; 2]; MAX_PARAMS]) {
        let (u, v) = (x - self.c[0], y - self.c[1]);
        match self.ty {
            TransformType::Translation => {}
            TransformType::Rigid => {
                d[0] = [-self.s * u - self.cos * v, self.cos * u - self.s * v];
            }
            TransformType::Similarity => {
                d[0] = [self.cos * u - self.s * v, self.s * u + self.cos * v];
                d[1] = [
                    self.k * (-self.s * u - self.cos * v),
                    self.k * (self.cos * u - self.s * v),
                ];
            }
            TransformType::Affine => {
                d[0] = [u, 0.];
                d[1] = [v, 0.];
                d[2] = [0., u];
                d[3] = [0., v];
            }
        }
        d[self.n - 2] = [1., 0.];
        d[self.n - 1] = [0., 1.];
    }
    /// Adds `w * (gx * dU_x/dp_j + gy * dU_y/dp_j)` into `grad[j]`,
    /// preserving exact floating-point parenthesization.
    #[inline]
    fn accumulate(&self, x: f64, y: f64, w: f64, gx: f64, gy: f64, grad: &mut [f64; MAX_PARAMS]) {
        let (u, v) = (x - self.c[0], y - self.c[1]);
        match self.ty {
            TransformType::Translation => {
                grad[0] += w * gx;
                grad[1] += w * gy;
            }
            TransformType::Rigid => {
                grad[0] +=
                    w * (gx * (-self.s * u - self.cos * v) + gy * (self.cos * u - self.s * v));
                grad[1] += w * gx;
                grad[2] += w * gy;
            }
            TransformType::Similarity => {
                grad[0] +=
                    w * (gx * (self.cos * u - self.s * v) + gy * (self.s * u + self.cos * v));
                grad[1] += w
                    * (gx * (self.k * (-self.s * u - self.cos * v))
                        + gy * (self.k * (self.cos * u - self.s * v)));
                grad[2] += w * gx;
                grad[3] += w * gy;
            }
            TransformType::Affine => {
                grad[0] += w * (gx * u);
                grad[1] += w * (gx * v);
                grad[2] += w * (gy * u);
                grad[3] += w * (gy * v);
                grad[4] += w * gx;
                grad[5] += w * gy;
            }
        }
    }
}

/// Polls `cancel` once per BLOCK elements of a loop over columns of `rows`.
fn poll_column(cancel: &AtomicBool, column: usize, rows: usize) -> Result<()> {
    if column.is_multiple_of((BLOCK / rows.max(1)).max(1)) {
        image_basic::cancelled(cancel)?;
    }
    Ok(())
}

/// One image of a pyramid level: m-by-n column-major values (borrowed at
/// full resolution) and their referencing object.
#[derive(Clone, Debug)]
struct Plane<'a> {
    h: usize,
    w: usize,
    data: Cow<'a, [f64]>,
    r: Imref2d,
}

impl Plane<'_> {
    /// Half size along each axis (ceil): the [1 3 3 1]/8 filter over the
    /// pixel pairs (2k-1, 2k), edges repeated. The world box keeps its first
    /// corner; the pixel extents double.
    fn reduce(&self, cancel: &AtomicBool) -> Result<Plane<'static>> {
        let (h, w) = (self.h, self.w);
        let (h2, w2) = (h.div_ceil(2), w.div_ceil(2));
        let taps = |k: usize, n: usize| -> [usize; 4] {
            let first = 2 * k as i64 - 1;
            std::array::from_fn(|i| (first + i as i64).clamp(0, n as i64 - 1) as usize)
        };
        const WEIGHTS: [f64; 4] = [0.125, 0.375, 0.375, 0.125];
        // Along columns (rows halve) first, then along rows.
        let mut half = vec![0.; h2 * w];
        for c in 0..w {
            poll_column(cancel, c, h)?;
            let column = &self.data[c * h..(c + 1) * h];
            for k in 0..h2 {
                half[c * h2 + k] = taps(k, h)
                    .iter()
                    .zip(WEIGHTS)
                    .map(|(&i, wt)| wt * column[i])
                    .sum();
            }
        }
        let mut data = vec![0.; h2 * w2];
        for k in 0..w2 {
            poll_column(cancel, k, h2)?;
            let cols = taps(k, w);
            for r in 0..h2 {
                data[k * h2 + r] = cols
                    .iter()
                    .zip(WEIGHTS)
                    .map(|(&c, wt)| wt * half[c * h2 + r])
                    .sum();
            }
        }
        let (ex, ey) = (self.r.pixel_extent_x(), self.r.pixel_extent_y());
        let (x0, y0) = (self.r.x[0], self.r.y[0]);
        let r = Imref2d::with_limits(
            [h2 as f64, w2 as f64],
            &[x0, x0 + 2. * ex * w2 as f64],
            &[y0, y0 + 2. * ey * h2 as f64],
        )?;
        Ok(Plane {
            h: h2,
            w: w2,
            data: Cow::Owned(data),
            r,
        })
    }
}

/// The plane with its central-difference derivatives per world unit
/// (one-sided at the edges): [value, d/dx, d/dy] per pixel, interleaved so a
/// bilinear sample reads four neighbouring entries.
fn with_gradients(p: &Plane, cancel: &AtomicBool) -> Result<Vec<[f64; 3]>> {
    let (h, w) = (p.h, p.w);
    let (ex, ey) = (p.r.pixel_extent_x(), p.r.pixel_extent_y());
    let at = |r: usize, c: usize| p.data[c * h + r];
    let mut out = vec![[0.; 3]; h * w];
    for c in 0..w {
        poll_column(cancel, c, h)?;
        let (c0, c1) = (c.saturating_sub(1), (c + 1).min(w - 1));
        for r in 0..h {
            let (r0, r1) = (r.saturating_sub(1), (r + 1).min(h - 1));
            let o = &mut out[c * h + r];
            o[0] = at(r, c);
            if c1 > c0 {
                o[1] = (at(r, c1) - at(r, c0)) / ((c1 - c0) as f64 * ex);
            }
            if r1 > r0 {
                o[2] = (at(r1, c) - at(r0, c)) / ((r1 - r0) as f64 * ey);
            }
        }
    }
    Ok(out)
}

/// Checks whether `p` and its central-difference gradients (as computed by
/// [`with_gradients`]) are all finite and bounded so bilinear interpolation
/// cannot overflow.
fn moving_gradients_all_finite(p: &Plane, cancel: &AtomicBool) -> Result<bool> {
    const FAST_LIMIT: f64 = 1e150;
    const GRAD_LIMIT: f64 = 1e300;
    let (h, w) = (p.h, p.w);
    let (ex, ey) = (p.r.pixel_extent_x(), p.r.pixel_extent_y());
    if ex >= 1e-100 && ey >= 1e-100 {
        let mut fast_ok = true;
        for start in (0..p.data.len()).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            if !p.data[start..(start + BLOCK).min(p.data.len())]
                .iter()
                .all(|v| v.is_finite() && v.abs() <= FAST_LIMIT)
            {
                fast_ok = false;
                break;
            }
        }
        if fast_ok {
            return Ok(true);
        }
    }
    let at = |r: usize, c: usize| p.data[c * h + r];
    for c in 0..w {
        poll_column(cancel, c, h)?;
        let (c0, c1) = (c.saturating_sub(1), (c + 1).min(w - 1));
        for r in 0..h {
            let v = at(r, c);
            if !v.is_finite() || v.abs() > GRAD_LIMIT {
                return Ok(false);
            }
            if c1 > c0 {
                let gx = (at(r, c1) - at(r, c0)) / ((c1 - c0) as f64 * ex);
                if !gx.is_finite() || gx.abs() > GRAD_LIMIT {
                    return Ok(false);
                }
            }
            let (r0, r1) = (r.saturating_sub(1), (r + 1).min(h - 1));
            if r1 > r0 {
                let gy = (at(r1, c) - at(r0, c)) / ((r1 - r0) as f64 * ey);
                if !gy.is_finite() || gy.abs() > GRAD_LIMIT {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Bin layout of one image for the Mattes metric: two padding bins at each
/// end, so the values min..max have Parzen window terms 2..bins-2.
#[derive(Clone, Copy, Debug)]
pub(super) struct Window {
    min: f64,
    pub(super) size: f64,
}

impl Window {
    /// Over the finite `values`: bin size (max - min)/(bins - 4); 1 when all
    /// values are equal.
    pub(super) fn new(values: &[f64], bins: usize) -> Self {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for &v in values.iter().filter(|v| v.is_finite()) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        if lo > hi {
            (lo, hi) = (0., 0.);
        }
        let size = (hi - lo) / (bins - 4) as f64;
        Window {
            min: lo,
            size: if size > 0. && size.is_finite() {
                size
            } else {
                1.
            },
        }
    }
    #[inline]
    pub(super) fn term(&self, v: f64) -> f64 {
        2. + (v - self.min) / self.size
    }
}

/// The joint histogram layout of the Mattes metric at one level.
#[derive(Clone, Copy, Debug)]
struct Bins {
    count: usize,
    fixed: Window,
    moving: Window,
}

impl Bins {
    /// The bin of a window term: its floor, kept in [2, count - 3].
    #[inline]
    fn index(&self, term: f64) -> usize {
        (term.max(2.) as usize).min(self.count - 3)
    }
}

/// Cubic B-spline.
#[inline]
pub(super) fn bspline3(x: f64) -> f64 {
    let a = x.abs();
    if a < 1. {
        (4. - 6. * a * a + 3. * a * a * a) / 6.
    } else if a < 2. {
        let b = 2. - a;
        b * b * b / 6.
    } else {
        0.
    }
}

/// Derivative of the cubic B-spline.
#[inline]
pub(super) fn bspline3_derivative(x: f64) -> f64 {
    let a = x.abs();
    if a < 1. {
        x * (1.5 * a - 2.)
    } else if a < 2. {
        let b = 2. - a;
        -0.5 * b * b * x.signum()
    } else {
        0.
    }
}

/// Accumulates the four cubic B-spline weights for `term` at `k0 - 1..=k0 + 2`
/// into `joint[base..base + 4]`, bit-for-bit identical to calling [`bspline3`]
/// for each bin.
#[inline]
fn accumulate_bspline3(joint: &mut [f64], base: usize, k0: usize, term: f64) {
    let kf = k0 as f64;
    let s = &mut joint[base..base + 4];
    if (kf..=kf + 1.).contains(&term) {
        let a0 = term - (kf - 1.);
        let b0 = 2. - a0;
        let a1 = term - kf;
        let a2 = (kf + 1.) - term;
        let a3 = (kf + 2.) - term;
        let b3 = 2. - a3;
        s[0] += b0 * b0 * b0 / 6.;
        s[1] += (4. - 6. * a1 * a1 + 3. * a1 * a1 * a1) / 6.;
        s[2] += (4. - 6. * a2 * a2 + 3. * a2 * a2 * a2) / 6.;
        s[3] += b3 * b3 * b3 / 6.;
    } else {
        s[0] += bspline3((kf - 1.) - term);
        s[1] += bspline3(kf - term);
        s[2] += bspline3((kf + 1.) - term);
        s[3] += bspline3((kf + 2.) - term);
    }
}

/// Inner product of the four cubic B-spline derivatives at `k0 - 1..=k0 + 2`
/// with `table[base..base + 4]`, bit-for-bit identical to summing
/// `bspline3_derivative(k as f64 - term) * row[k]` left to right.
#[inline]
fn bspline3_derivative_dot(table: &[f64], base: usize, k0: usize, term: f64) -> f64 {
    let kf = k0 as f64;
    let s = &table[base..base + 4];
    if (kf..=kf + 1.).contains(&term) {
        let a0 = term - (kf - 1.);
        let b0 = 2. - a0;
        let x1 = kf - term;
        let a1 = -x1;
        let x2 = (kf + 1.) - term;
        let a3 = (kf + 2.) - term;
        let b3 = 2. - a3;
        let d0 = 0.5 * b0 * b0;
        let d1 = x1 * (1.5 * a1 - 2.);
        let d2 = x2 * (1.5 * x2 - 2.);
        let d3 = if a3 < 2. { -0.5 * b3 * b3 } else { 0. };
        ((d0 * s[0] + d1 * s[1]) + d2 * s[2]) + d3 * s[3]
    } else {
        let d0 = bspline3_derivative((kf - 1.) - term);
        let d1 = bspline3_derivative(kf - term);
        let d2 = bspline3_derivative((kf + 1.) - term);
        let d3 = bspline3_derivative((kf + 2.) - term);
        ((d0 * s[0] + d1 * s[1]) + d2 * s[2]) + d3 * s[3]
    }
}

/// Rows per batch of the value-only metric passes (stack buffers).
const BATCH: usize = 64;

/// Histogram placement of a batch of moving values: the window term, its bin
/// (as f64) and the four cubic B-spline weights of bins `k0 - 1..=k0 + 2`.
struct ParzenBatch {
    term: [f64; BATCH],
    bin: [f64; BATCH],
    weight: [[f64; BATCH]; 4],
}

impl ParzenBatch {
    fn new() -> Self {
        ParzenBatch {
            term: [0.; BATCH],
            bin: [0.; BATCH],
            weight: [[0.; BATCH]; 4],
        }
    }
    /// Fills the first `values.len()` entries; entries of NaN values are
    /// unspecified.
    fn fill(&mut self, bins: &Bins, values: &[f64]) {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 was detected on this CPU.
            unsafe { self.fill_avx2(bins, values) };
            return;
        }
        self.fill_with(bins, values);
    }
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn fill_avx2(&mut self, bins: &Bins, values: &[f64]) {
        self.fill_with(bins, values);
    }
    /// The same operations per weight as [`accumulate_bspline3`] for a term
    /// inside its bin.
    #[inline(always)]
    fn fill_with(&mut self, bins: &Bins, values: &[f64]) {
        let last = (bins.count - 3) as f64;
        let n = values.len();
        let (terms, ks) = (&mut self.term[..n], &mut self.bin[..n]);
        for ((term, k), &m) in terms.iter_mut().zip(ks.iter_mut()).zip(values) {
            *term = bins.moving.term(m);
            *k = term.max(2.).min(last).floor();
        }
        let [w0, w1, w2, w3] = &mut self.weight;
        let (w0, w1, w2, w3) = (&mut w0[..n], &mut w1[..n], &mut w2[..n], &mut w3[..n]);
        for i in 0..n {
            let (term, kf) = (terms[i], ks[i]);
            let b0 = 2. - (term - (kf - 1.));
            let a1 = term - kf;
            let a2 = (kf + 1.) - term;
            let b3 = 2. - ((kf + 2.) - term);
            w0[i] = b0 * b0 * b0 / 6.;
            w1[i] = (4. - 6. * a1 * a1 + 3. * a1 * a1 * a1) / 6.;
            w2[i] = (4. - 6. * a2 * a2 + 3. * a2 * a2 * a2) / 6.;
            w3[i] = b3 * b3 * b3 / 6.;
        }
    }
    /// Adds sample `i` to the row of fixed bin `fb` of the joint histogram.
    #[inline]
    fn add(&self, i: usize, fb: u16, nb: usize, joint: &mut [f64]) {
        let (term, kf) = (self.term[i], self.bin[i]);
        let k0 = kf as usize;
        let base = fb as usize * nb + k0 - 1;
        if (kf..=kf + 1.).contains(&term) {
            for (s, w) in joint[base..base + 4].iter_mut().zip(&self.weight) {
                *s += w[i];
            }
        } else {
            accumulate_bspline3(joint, base, k0, term);
        }
    }
}

/// Sentinel in `Level::fixed_bins` for non-finite fixed pixels.
const INVALID_BIN: u16 = u16::MAX;

/// Precomputed world coordinates and fixed histogram bins for sampled Mattes
/// pixels (`UseAllPixels = false`).
struct PickedSamples {
    x: Vec<f64>,
    y: Vec<f64>,
    fixed_bin: Vec<u16>,
}

/// Cached Pass-1 sample for single-block Mattes gradient evaluations.
#[derive(Clone, Copy)]
struct GradSample {
    x: f64,
    y: f64,
    gx: f64,
    gy: f64,
    term: f64,
    fixed_bin: u16,
    k0: u16,
}

/// Reusable per-registration scratch buffers (avoids per-iteration heap churn).
#[derive(Default)]
struct Scratch {
    joint: Vec<f64>,
    fixed_pdf: Vec<f64>,
    moving_pdf: Vec<f64>,
    ty0: Vec<f64>,
    ty1: Vec<f64>,
    grad_samples: Vec<GradSample>,
}

impl Scratch {
    fn prepare_mattes(&mut self, nb: usize) {
        let nn = nb * nb;
        if self.joint.len() != nn {
            self.joint.resize(nn, 0.);
            self.joint.fill(0.);
        } else {
            self.joint[2 * nb..(nb - 2) * nb].fill(0.);
        }
        if self.fixed_pdf.len() != nb {
            self.fixed_pdf.resize(nb, 0.);
        }
        if self.moving_pdf.len() != nb {
            self.moving_pdf.resize(nb, 0.);
        }
        self.fixed_pdf.fill(0.);
        self.moving_pdf.fill(0.);
    }
    fn prepare_row_terms(&mut self, ys: &[f64], t01: f64, t11: f64) {
        self.ty0.clear();
        self.ty0.extend(ys.iter().map(|&y| t01 * y));
        self.ty1.clear();
        self.ty1.extend(ys.iter().map(|&y| t11 * y));
    }
}

/// One pyramid level: the fixed image (its finite pixels, or the picked
/// ones, are the samples) and the moving image with its world-unit
/// gradients (when needed).
struct Level<'a> {
    fixed: Plane<'a>,
    /// Precomputed world x (per column) and y (per row) centres of `fixed`.
    xs: Vec<f64>,
    ys: Vec<f64>,
    /// True when every pixel of `fixed.data` is finite.
    fixed_all_finite: bool,
    /// Moving image values (borrowed at full resolution) and referencing.
    moving_plane: Plane<'a>,
    /// Moving image size [rows, columns].
    msize: [usize; 2],
    /// Moving image with world-unit gradients (empty when unused and
    /// `moving_all_finite` is true).
    moving_grad: Vec<[f64; 3]>,
    /// True when every moving pixel and central-difference gradient is
    /// finite and bounded so bilinear interpolation cannot overflow.
    moving_all_finite: bool,
    /// Precomputed fixed histogram bins for all fixed pixels (Mattes with all
    /// pixels); `INVALID_BIN` marks non-finite pixels.
    fixed_bins: Vec<u16>,
    /// Precomputed sampled fixed pixels (Mattes with `UseAllPixels = false`).
    picked: Option<PickedSamples>,
    /// Histogram layout (Mattes metric only).
    bins: Option<Bins>,
}

impl<'a> Level<'a> {
    /// Level `stage` (1 = coarsest), set up for `cost` and `needs_gradient`.
    fn new(
        fixed: Plane<'a>,
        moving_plane: Plane<'a>,
        cost: &Cost,
        needs_gradient: bool,
        stage: usize,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let (ex, ey) = (fixed.r.pixel_extent_x(), fixed.r.pixel_extent_y());
        let xs: Vec<f64> = (0..fixed.w)
            .map(|c| fixed.r.x[0] + (c as f64 + 0.5) * ex)
            .collect();
        let ys: Vec<f64> = (0..fixed.h)
            .map(|r| fixed.r.y[0] + (r as f64 + 0.5) * ey)
            .collect();
        let mut fixed_all_finite = true;
        for start in (0..fixed.data.len()).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            if !fixed.data[start..(start + BLOCK).min(fixed.data.len())]
                .iter()
                .all(|v| v.is_finite())
            {
                fixed_all_finite = false;
                break;
            }
        }
        let (mut picked, mut fixed_bins, mut bins) = (None, Vec::new(), None);
        if let Cost::MattesMutualInformation {
            bins: count,
            samples,
        } = *cost
        {
            let b = Bins {
                count,
                fixed: Window::new(&fixed.data, count),
                moving: Window::new(&moving_plane.data, count),
            };
            if let Some(picks) = samples.and_then(|wanted| pick(&fixed.data, wanted, stage)) {
                let mut px = Vec::with_capacity(picks.len());
                let mut py = Vec::with_capacity(picks.len());
                let mut pb = Vec::with_capacity(picks.len());
                for (k, &i) in picks.iter().enumerate() {
                    if k.is_multiple_of(BLOCK) {
                        image_basic::cancelled(cancel)?;
                    }
                    let v = fixed.data[i];
                    if v.is_finite() {
                        px.push(xs[i / fixed.h]);
                        py.push(ys[i % fixed.h]);
                        pb.push(b.index(b.fixed.term(v)) as u16);
                    }
                }
                picked = Some(PickedSamples {
                    x: px,
                    y: py,
                    fixed_bin: pb,
                });
            } else {
                fixed_bins = Vec::with_capacity(fixed.data.len());
                for start in (0..fixed.data.len()).step_by(BLOCK) {
                    image_basic::cancelled(cancel)?;
                    let chunk = &fixed.data[start..(start + BLOCK).min(fixed.data.len())];
                    if fixed_all_finite {
                        fixed_bins.extend(chunk.iter().map(|&v| b.index(b.fixed.term(v)) as u16));
                    } else {
                        fixed_bins.extend(chunk.iter().map(|&v| {
                            if v.is_finite() {
                                b.index(b.fixed.term(v)) as u16
                            } else {
                                INVALID_BIN
                            }
                        }));
                    }
                }
            }
            bins = Some(b);
        }
        let (moving_grad, moving_all_finite) = if needs_gradient {
            let g = with_gradients(&moving_plane, cancel)?;
            let mut all_ok = true;
            for start in (0..g.len()).step_by(BLOCK) {
                image_basic::cancelled(cancel)?;
                if !g[start..(start + BLOCK).min(g.len())].iter().all(|t| {
                    t[0].is_finite()
                        && t[0].abs() <= 1e300
                        && t[1].is_finite()
                        && t[1].abs() <= 1e300
                        && t[2].is_finite()
                        && t[2].abs() <= 1e300
                }) {
                    all_ok = false;
                    break;
                }
            }
            (g, all_ok)
        } else if moving_gradients_all_finite(&moving_plane, cancel)? {
            (Vec::new(), true)
        } else {
            (with_gradients(&moving_plane, cancel)?, false)
        };
        let msize = [moving_plane.h, moving_plane.w];
        Ok(Level {
            fixed,
            xs,
            ys,
            fixed_all_finite,
            moving_plane,
            msize,
            moving_grad,
            moving_all_finite,
            fixed_bins,
            picked,
            bins,
        })
    }
    /// Sample slots: the picked pixels, or every pixel.
    fn slots(&self) -> usize {
        self.picked
            .as_ref()
            .map_or(self.fixed.data.len(), |p| p.fixed_bin.len())
    }
    /// Calls `f(x, y, value)` for the finite fixed pixels `start..end`
    /// (column-major) at their world centres.
    #[inline]
    fn pixels(&self, start: usize, end: usize, mut f: impl FnMut(f64, f64, f64)) {
        let h = self.fixed.h;
        let data = self.fixed.data.as_ref();
        let all_finite = self.fixed_all_finite;
        let mut idx = start;
        let mut c = start / h;
        let mut r0 = start % h;
        while idx < end {
            let r1 = h.min(r0 + (end - idx));
            let x = self.xs[c];
            for (&v, &y) in data[idx..idx + (r1 - r0)].iter().zip(&self.ys[r0..r1]) {
                if all_finite || v.is_finite() {
                    f(x, y, v);
                }
            }
            idx += r1 - r0;
            c += 1;
            r0 = 0;
        }
    }
    /// RMS shift (fixed pixels of this level) of the samples per unit change
    /// of each parameter at `p`.
    fn scales(&self, model: &Model, p: &[f64], cancel: &AtomicBool) -> Result<Vec<f64>> {
        let (ex, ey) = (self.fixed.r.pixel_extent_x(), self.fixed.r.pixel_extent_y());
        let mut total = vec![0.; p.len()];
        let mut count = 0usize;
        let jac = ModelJacobian::new(model, p);
        let mut d = [[0.; 2]; MAX_PARAMS];
        let n = self.fixed.data.len();
        for start in (0..n).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            self.pixels(start, (start + BLOCK).min(n), |x, y, _| {
                jac.eval(x, y, &mut d);
                for (t, dj) in total.iter_mut().zip(&d) {
                    let (sx, sy) = (dj[0] / ex, dj[1] / ey);
                    *t += sx * sx + sy * sy;
                }
                count += 1;
            });
        }
        let count = count.max(1) as f64;
        Ok(total
            .into_iter()
            .map(|t| (t / count).sqrt().max(1e-12))
            .collect())
    }
    /// U as a map from fixed world coordinates to moving intrinsic
    /// coordinates: `[[a00, a01, b0], [a10, a11, b1]]`.
    fn to_moving_intrinsic(&self, a: [[f64; 2]; 2], b: [f64; 2]) -> [[f64; 3]; 2] {
        let mr = &self.moving_plane.r;
        let (ex, ey) = (mr.pixel_extent_x(), mr.pixel_extent_y());
        [
            [a[0][0] / ex, a[0][1] / ex, 0.5 + (b[0] - mr.x[0]) / ex],
            [a[1][0] / ey, a[1][1] / ey, 0.5 + (b[1] - mr.y[0]) / ey],
        ]
    }
    /// Traverse the same sample order for both passes and worker settings.
    /// Row terms apply only when visiting every pixel in column-major order.
    #[inline]
    fn mattes_samples(
        &self,
        range: std::ops::Range<usize>,
        [[t00, t01, t02], [t10, t11, t12]]: [[f64; 3]; 2],
        (ty0, ty1): (&[f64], &[f64]),
        mut sample: impl FnMut(f64, f64, f64, f64, u16),
    ) {
        if let Some(p) = &self.picked {
            for ((&x, &y), &fb) in p.x[range.clone()]
                .iter()
                .zip(&p.y[range.clone()])
                .zip(&p.fixed_bin[range])
            {
                sample(
                    x,
                    y,
                    (t00 * x + t01 * y) + t02,
                    (t10 * x + t11 * y) + t12,
                    fb,
                );
            }
            return;
        }
        let h = self.fixed.h;
        let mut i = range.start;
        while i < range.end {
            let r0 = i % h;
            let r1 = h.min(r0 + range.end - i);
            let x = self.xs[i / h];
            let tx0 = t00 * x;
            let tx1 = t10 * x;
            let col = &self.fixed_bins[i..i + (r1 - r0)];
            for (((&fb, &y0), &y1), &y) in col
                .iter()
                .zip(&ty0[r0..r1])
                .zip(&ty1[r0..r1])
                .zip(&self.ys[r0..r1])
            {
                if self.fixed_all_finite || fb != INVALID_BIN {
                    sample(x, y, (tx0 + y0) + t02, (tx1 + y1) + t12, fb);
                }
            }
            i += r1 - r0;
        }
    }
    /// Bilinear value and world gradient of the moving image at intrinsic
    /// (u, v); None outside the image (the pixel-centre hull plus half a
    /// pixel, where the edge values repeat) or where they are not finite.
    #[inline]
    fn moving_at(&self, u: f64, v: f64) -> Option<[f64; 3]> {
        let [mh, mw] = self.msize;
        let (w, h) = (mw as f64, mh as f64);
        if !(0.5..=w + 0.5).contains(&u) || !(0.5..=h + 0.5).contains(&v) {
            return None;
        }
        let (u, v) = (u.clamp(1., w), v.clamp(1., h));
        // Upper-left tap, 0-based; the last pixel interpolates from before it.
        let c0 = (u as usize).min(mw - 1) - 1;
        let r0 = (v as usize).min(mh - 1) - 1;
        let (fx, fy) = (u - (c0 + 1) as f64, v - (r0 + 1) as f64);
        let (omfx, omfy) = (1. - fx, 1. - fy);
        let i = c0 * mh + r0;
        let m = &self.moving_grad;
        let (a, b, c, d) = (m[i], m[i + 1], m[i + mh], m[i + mh + 1]);
        let out = [
            omfx * (omfy * a[0] + fy * b[0]) + fx * (omfy * c[0] + fy * d[0]),
            omfx * (omfy * a[1] + fy * b[1]) + fx * (omfy * c[1] + fy * d[1]),
            omfx * (omfy * a[2] + fy * b[2]) + fx * (omfy * c[2] + fy * d[2]),
        ];
        if self.moving_all_finite || out.iter().all(|v| v.is_finite()) {
            Some(out)
        } else {
            None
        }
    }
    /// Bilinear value of the moving image at intrinsic (u, v); bit-for-bit
    /// identical to `moving_at(u, v).map(|v| v[0])` without loading or
    /// interpolating gradients when all moving values and gradients are finite.
    #[inline]
    fn moving_value_at(&self, u: f64, v: f64) -> Option<f64> {
        if !self.moving_all_finite {
            return self.moving_at(u, v).map(|v| v[0]);
        }
        let [mh, mw] = self.msize;
        let (w, h) = (mw as f64, mh as f64);
        if !(0.5..=w + 0.5).contains(&u) || !(0.5..=h + 0.5).contains(&v) {
            return None;
        }
        let (u, v) = (u.clamp(1., w), v.clamp(1., h));
        let c0 = (u as usize).min(mw - 1) - 1;
        let r0 = (v as usize).min(mh - 1) - 1;
        let (fx, fy) = (u - (c0 + 1) as f64, v - (r0 + 1) as f64);
        let (omfx, omfy) = (1. - fx, 1. - fy);
        let i = c0 * mh + r0;
        let m = self.moving_plane.data.as_ref();
        let col0 = &m[i..i + 2];
        let col1 = &m[i + mh..i + mh + 2];
        Some(omfx * (omfy * col0[0] + fy * col0[1]) + fx * (omfy * col1[0] + fy * col1[1]))
    }
    /// [`Level::moving_value_at`] of the fixed pixels `range` (column-major)
    /// in batches: calls `f(first, values)` with the moving values of pixels
    /// `first..first + values.len()`, at most [`BATCH`] of one column; NaN
    /// marks a pixel that maps outside the moving image. `f` returns false
    /// to stop.
    #[inline]
    fn moving_batches(
        &self,
        range: std::ops::Range<usize>,
        [[t00, _, t02], [t10, _, t12]]: [[f64; 3]; 2],
        (ty0, ty1): (&[f64], &[f64]),
        mut f: impl FnMut(usize, &[f64]) -> bool,
    ) {
        let h = self.fixed.h;
        let mut values = [0.; BATCH];
        let mut i = range.start;
        while i < range.end {
            let r = i % h;
            let n = BATCH.min(h - r).min(range.end - i);
            let x = self.xs[i / h];
            self.moving_values(
                [t00 * x, t02, t10 * x, t12],
                &ty0[r..r + n],
                &ty1[r..r + n],
                &mut values[..n],
            );
            if !f(i, &values[..n]) {
                return;
            }
            i += n;
        }
    }
    /// The moving values at `u = (tx0 + ty0[k]) + t02`, `v = (tx1 + ty1[k]) +
    /// t12`; NaN outside the image.
    fn moving_values(&self, t: [f64; 4], ty0: &[f64], ty1: &[f64], out: &mut [f64]) {
        #[cfg(target_arch = "x86_64")]
        if self.moving_all_finite
            && i32::try_from(self.moving_plane.data.len()).is_ok()
            && is_x86_feature_detected!("avx2")
        {
            // SAFETY: AVX2 was detected on this CPU.
            unsafe { self.moving_values_avx2(t, ty0, ty1, out) };
            return;
        }
        self.moving_values_scalar(t, ty0, ty1, out);
    }
    fn moving_values_scalar(&self, t: [f64; 4], ty0: &[f64], ty1: &[f64], out: &mut [f64]) {
        let [tx0, t02, tx1, t12] = t;
        for ((o, &y0), &y1) in out.iter_mut().zip(ty0).zip(ty1) {
            *o = self
                .moving_value_at((tx0 + y0) + t02, (tx1 + y1) + t12)
                .unwrap_or(f64::NAN);
        }
    }
    /// Four pixels at a time with the operations of
    /// [`Level::moving_value_at`] in the same order (no fused multiply-add),
    /// so the results have the same bits. Needs `moving_all_finite` and a
    /// moving image of at most `i32::MAX` pixels.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn moving_values_avx2(&self, t: [f64; 4], ty0: &[f64], ty1: &[f64], out: &mut [f64]) {
        use std::arch::x86_64::*;
        let data = self.moving_plane.data.as_ref();
        let [mh, mw] = self.msize;
        assert!(mh >= 2 && mw >= 2 && data.len() == mh * mw && i32::try_from(data.len()).is_ok());
        let n = out.len();
        assert!(ty0.len() == n && ty1.len() == n);
        let [tx0, t02, tx1, t12] = t.map(|v| _mm256_set1_pd(v));
        let (w, h) = (_mm256_set1_pd(mw as f64), _mm256_set1_pd(mh as f64));
        let (half, one) = (_mm256_set1_pd(0.5), _mm256_set1_pd(1.));
        let (w_end, h_end) = (_mm256_add_pd(w, half), _mm256_add_pd(h, half));
        let (w_tap, h_tap) = (_mm256_sub_pd(w, one), _mm256_sub_pd(h, one));
        let nan = _mm256_set1_pd(f64::NAN);
        let whole = n - n % 4;
        for k in (0..whole).step_by(4) {
            // SAFETY: k + 4 <= n, the length of ty0, ty1 and out.
            let (y0, y1) = unsafe {
                (
                    _mm256_loadu_pd(ty0.as_ptr().add(k)),
                    _mm256_loadu_pd(ty1.as_ptr().add(k)),
                )
            };
            let u = _mm256_add_pd(_mm256_add_pd(tx0, y0), t02);
            let v = _mm256_add_pd(_mm256_add_pd(tx1, y1), t12);
            let inside = _mm256_and_pd(
                _mm256_and_pd(
                    _mm256_cmp_pd::<_CMP_GE_OQ>(u, half),
                    _mm256_cmp_pd::<_CMP_LE_OQ>(u, w_end),
                ),
                _mm256_and_pd(
                    _mm256_cmp_pd::<_CMP_GE_OQ>(v, half),
                    _mm256_cmp_pd::<_CMP_LE_OQ>(v, h_end),
                ),
            );
            // max returns its second operand for NaN, so every lane, inside
            // or not, is clamped to 1..=w (1..=h) and has valid taps.
            let u = _mm256_min_pd(_mm256_max_pd(u, one), w);
            let v = _mm256_min_pd(_mm256_max_pd(v, one), h);
            let c = _mm256_min_pd(_mm256_floor_pd(u), w_tap);
            let r = _mm256_min_pd(_mm256_floor_pd(v), h_tap);
            let (fx, fy) = (_mm256_sub_pd(u, c), _mm256_sub_pd(v, r));
            let (omfx, omfy) = (_mm256_sub_pd(one, fx), _mm256_sub_pd(one, fy));
            // Upper-left tap (c - 1) * mh + (r - 1), exact below 2^31.
            let tap = _mm256_add_pd(
                _mm256_mul_pd(_mm256_sub_pd(c, one), h),
                _mm256_sub_pd(r, one),
            );
            let mut at = [0i32; 4];
            // SAFETY: `at` holds four i32.
            unsafe { _mm_storeu_si128(at.as_mut_ptr().cast(), _mm256_cvttpd_epi32(tap)) };
            // Taps (0, 0), (1, 0) of lanes 0..4, `shift` entries further on.
            let pairs = |shift: usize| {
                // SAFETY: 1 <= c <= mw - 1 and 1 <= r <= mh - 1 give
                // at + mh + 1 <= mh * mw - 1, the last index of `data`.
                let [p0, p1, p2, p3] =
                    at.map(|i| unsafe { _mm_loadu_pd(data.as_ptr().add(i as usize + shift)) });
                let even = _mm256_insertf128_pd::<1>(_mm256_castpd128_pd256(p0), p2);
                let odd = _mm256_insertf128_pd::<1>(_mm256_castpd128_pd256(p1), p3);
                _mm256_add_pd(
                    _mm256_mul_pd(omfy, _mm256_unpacklo_pd(even, odd)),
                    _mm256_mul_pd(fy, _mm256_unpackhi_pd(even, odd)),
                )
            };
            let value = _mm256_add_pd(_mm256_mul_pd(omfx, pairs(0)), _mm256_mul_pd(fx, pairs(mh)));
            let value = _mm256_blendv_pd(nan, value, inside);
            // SAFETY: k + 4 <= n = out.len().
            unsafe { _mm256_storeu_pd(out.as_mut_ptr().add(k), value) };
        }
        self.moving_values_scalar(t, &ty0[whole..], &ty1[whole..], &mut out[whole..]);
    }
}

/// A cost to minimise over the transformation parameters.
#[derive(Clone, Copy, Debug)]
pub(in crate::engine) enum Cost {
    MeanSquares,
    /// Minus the Mattes mutual information: histogram bins per image and
    /// spatial samples per level (None: every pixel).
    MattesMutualInformation {
        bins: usize,
        samples: Option<usize>,
    },
}

/// One cost evaluation.
struct Eval {
    value: f64,
    /// d value / d p (empty when not asked for).
    gradient: Vec<f64>,
}

/// Partial sums over one block of samples.
#[derive(Clone, Copy)]
struct Partial {
    sum: f64,
    grad: [f64; MAX_PARAMS],
    count: usize,
}

impl Cost {
    pub(super) fn new(m: &rc::Metric) -> Result<Self> {
        match m {
            rc::Metric::MeanSquares => Ok(Cost::MeanSquares),
            rc::Metric::MattesMutualInformation(m) => {
                let bins = m.number_of_histogram_bins;
                if !(5. ..=MAX_BINS as f64).contains(&bins) || bins.fract() != 0. {
                    return Err(format!(
                        "NumberOfHistogramBins of the MattesMutualInformation metric must be an integer from 5 to {MAX_BINS} (the joint histogram has NumberOfHistogramBins^2 entries), not {bins}"
                    ));
                }
                Ok(Cost::MattesMutualInformation {
                    bins: bins as usize,
                    samples: (!m.use_all_pixels)
                        .then(|| m.number_of_spatial_samples.max(1.) as usize),
                })
            }
        }
    }
    /// The cost at `p`; None when no sample overlaps the moving image, or
    /// when the value is known to be at least `reject_at`.
    #[allow(clippy::too_many_arguments)]
    fn evaluate(
        &self,
        cancel: &AtomicBool,
        level: &Level,
        model: &Model,
        p: &[f64],
        gradient: bool,
        reject_at: Option<f64>,
        scratch: &mut Scratch,
    ) -> Result<Option<Eval>> {
        match self {
            Cost::MeanSquares => {
                mean_squares(cancel, level, model, p, gradient, reject_at, scratch)
            }
            Cost::MattesMutualInformation { .. } => {
                mattes(cancel, level, model, p, gradient, scratch)
            }
        }
    }
}

/// `block(k)` for every block of `slots` sample slots, in block order; on
/// the worker pool from PAR_SAMPLES slots. Callers combine the results in
/// that order, so 1 and N workers give the same sums.
pub(super) fn run_blocks<T: Send>(
    slots: usize,
    block: impl Fn(usize) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    let blocks = slots.div_ceil(BLOCK);
    if slots >= PAR_SAMPLES && crate::parallel::current_worker_count() > 1 {
        (0..blocks).into_par_iter().map(block).collect()
    } else {
        (0..blocks).map(block).collect()
    }
}

/// Mean of squared differences over the overlapping samples and its
/// gradient; None when no sample overlaps the moving image, or as soon as the
/// value is known to be at least `reject_at`: the sum of squares only grows
/// and at most every sample slot counts, so `sum / slots` bounds the final
/// value from below, also after rounding.
fn mean_squares(
    cancel: &AtomicBool,
    level: &Level,
    model: &Model,
    p: &[f64],
    gradient: bool,
    reject_at: Option<f64>,
    scratch: &mut Scratch,
) -> Result<Option<Eval>> {
    let (a, b) = model.map(p);
    let t = level.to_moving_intrinsic(a, b);
    let (t00, t01, t02) = (t[0][0], t[0][1], t[0][2]);
    let (t10, t11, t12) = (t[1][0], t[1][1], t[1][2]);
    let n = p.len();
    let slots = level.slots();
    let jac = ModelJacobian::new(model, p);
    scratch.prepare_row_terms(&level.ys, t01, t11);
    let ty0: &[f64] = &scratch.ty0;
    let ty1: &[f64] = &scratch.ty1;
    let h = level.fixed.h;
    let fixed_data = level.fixed.data.as_ref();
    let all_finite = level.fixed_all_finite;
    let rejected = |sum: f64| reject_at.is_some_and(|limit| sum / slots as f64 >= limit);
    let block = |k: usize| -> Result<Partial> {
        image_basic::cancelled(cancel)?;
        let mut part = Partial {
            sum: 0.,
            grad: [0.; MAX_PARAMS],
            count: 0,
        };
        let start = k * BLOCK;
        let end = (start + BLOCK).min(slots);
        if !gradient {
            level.moving_batches(start..end, t, (ty0, ty1), |first, values| {
                let mut squares = [0.; BATCH];
                let fixed = &fixed_data[first..first + values.len()];
                for ((s, &m), &f) in squares.iter_mut().zip(values).zip(fixed) {
                    let used = !m.is_nan() & f.is_finite();
                    let diff = m - f;
                    // Adding 0 leaves the (nonnegative) sum unchanged.
                    *s = if used { diff * diff } else { 0. };
                    part.count += usize::from(used);
                }
                for s in &squares[..values.len()] {
                    part.sum += s;
                }
                !rejected(part.sum)
            });
            return Ok(part);
        }
        let mut idx = start;
        let mut c = start / h;
        let mut r0 = start % h;
        while idx < end {
            let r1 = h.min(r0 + (end - idx));
            let x = level.xs[c];
            let tx0 = t00 * x;
            let tx1 = t10 * x;
            let col = &fixed_data[idx..idx + (r1 - r0)];
            let ty0_col = &ty0[r0..r1];
            let ty1_col = &ty1[r0..r1];
            let ys_col = &level.ys[r0..r1];
            for (((&f, &y0), &y1), &y) in col.iter().zip(ty0_col).zip(ty1_col).zip(ys_col) {
                if !all_finite && !f.is_finite() {
                    continue;
                }
                let u = (tx0 + y0) + t02;
                let v = (tx1 + y1) + t12;
                let Some([m, gx, gy]) = level.moving_at(u, v) else {
                    continue;
                };
                let diff = m - f;
                part.sum += diff * diff;
                part.count += 1;
                jac.accumulate(x, y, diff, gx, gy, &mut part.grad);
            }
            idx += r1 - r0;
            c += 1;
            r0 = 0;
        }
        Ok(part)
    };
    let mut total = Partial {
        sum: 0.,
        grad: [0.; MAX_PARAMS],
        count: 0,
    };
    if slots >= PAR_SAMPLES && crate::parallel::current_worker_count() > 1 {
        let parts = run_blocks(slots, block)?;
        // Blocks combine in order: the same sums on 1 or N workers.
        for part in &parts {
            total.sum += part.sum;
            total.count += part.count;
            for (t, g) in total.grad.iter_mut().zip(part.grad) {
                *t += g;
            }
        }
    } else {
        let blocks = slots.div_ceil(BLOCK);
        for k in 0..blocks {
            let part = block(k)?;
            total.sum += part.sum;
            total.count += part.count;
            for (t, g) in total.grad.iter_mut().zip(part.grad) {
                *t += g;
            }
            if rejected(total.sum) {
                return Ok(None);
            }
        }
    }
    if total.count == 0 || rejected(total.sum) {
        return Ok(None);
    }
    let count = total.count as f64;
    Ok(Some(Eval {
        value: total.sum / count,
        gradient: if gradient {
            total.grad[..n].iter().map(|g| 2. * g / count).collect()
        } else {
            Vec::new()
        },
    }))
}

/// Minus the Mattes mutual information of the joint histogram of the
/// overlapping samples, and its gradient; None when no sample overlaps the
/// moving image.
fn mattes(
    cancel: &AtomicBool,
    level: &Level,
    model: &Model,
    p: &[f64],
    gradient: bool,
    scratch: &mut Scratch,
) -> Result<Option<Eval>> {
    let bins = level.bins.expect("the Mattes metric sets up its bins");
    let nb = bins.count;
    let (a, b) = model.map(p);
    let t = level.to_moving_intrinsic(a, b);
    let slots = level.slots();
    scratch.prepare_mattes(nb);
    if level.picked.is_none() {
        scratch.prepare_row_terms(&level.ys, t[0][1], t[1][1]);
    }
    let Scratch {
        joint,
        fixed_pdf,
        moving_pdf,
        ty0,
        ty1,
        grad_samples,
    } = scratch;
    let row_terms = (ty0.as_slice(), ty1.as_slice());
    let parallel = slots >= PAR_SAMPLES && crate::parallel::current_worker_count() > 1;
    let cache_grad = gradient && slots <= BLOCK;
    let mut count = 0usize;
    let add = |joint: &mut [f64], fb: u16, term: f64| {
        let k0 = bins.index(term);
        let base = fb as usize * nb + k0 - 1;
        accumulate_bspline3(joint, base, k0, term);
        k0 as u16
    };
    let batched = level.picked.is_none();
    if batched && !parallel && !cache_grad {
        let mut parzen = ParzenBatch::new();
        for start in (0..slots).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            let range = start..(start + BLOCK).min(slots);
            level.moving_batches(range, t, row_terms, |first, values| {
                parzen.fill(&bins, values);
                let fixed = &level.fixed_bins[first..first + values.len()];
                for (i, (&m, &fb)) in values.iter().zip(fixed).enumerate() {
                    if !m.is_nan() && fb != INVALID_BIN {
                        parzen.add(i, fb, nb, joint);
                        count += 1;
                    }
                }
                true
            });
        }
    } else if parallel {
        let parts = run_blocks(slots, |k| -> Result<Vec<(u16, f64)>> {
            image_basic::cancelled(cancel)?;
            let range = k * BLOCK..((k + 1) * BLOCK).min(slots);
            let mut part = Vec::with_capacity(range.len());
            if batched {
                level.moving_batches(range, t, row_terms, |first, values| {
                    for (&m, &fb) in values.iter().zip(&level.fixed_bins[first..]) {
                        if !m.is_nan() && fb != INVALID_BIN {
                            part.push((fb, bins.moving.term(m)));
                        }
                    }
                    true
                });
                return Ok(part);
            }
            level.mattes_samples(range, t, row_terms, |_, _, u, v, fb| {
                if let Some(m) = level.moving_value_at(u, v) {
                    part.push((fb, bins.moving.term(m)));
                }
            });
            Ok(part)
        })?;
        for part in parts {
            image_basic::cancelled(cancel)?;
            for (fb, term) in part {
                add(joint, fb, term);
                count += 1;
            }
        }
    } else if cache_grad {
        image_basic::cancelled(cancel)?;
        grad_samples.clear();
        grad_samples.reserve_exact(slots);
        level.mattes_samples(0..slots, t, row_terms, |x, y, u, v, fb| {
            if let Some([m, gx, gy]) = level.moving_at(u, v) {
                let term = bins.moving.term(m);
                let k0 = add(joint, fb, term);
                count += 1;
                grad_samples.push(GradSample {
                    x,
                    y,
                    gx,
                    gy,
                    term,
                    fixed_bin: fb,
                    k0,
                });
            }
        });
    } else {
        for start in (0..slots).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            let range = start..(start + BLOCK).min(slots);
            level.mattes_samples(range, t, row_terms, |_, _, u, v, fb| {
                if let Some(m) = level.moving_value_at(u, v) {
                    add(joint, fb, bins.moving.term(m));
                    count += 1;
                }
            });
        }
    }
    if count == 0 {
        return Ok(None);
    }
    let n = count as f64;
    for (row, pf) in joint[2 * nb..(nb - 2) * nb]
        .chunks_exact_mut(nb)
        .zip(&mut fixed_pdf[2..nb - 2])
    {
        image_basic::cancelled(cancel)?;
        let mut row_sum = 0.;
        for (h, pm) in row[1..].iter_mut().zip(&mut moving_pdf[1..]) {
            let v = *h / n;
            *h = v;
            row_sum += v;
            *pm += v;
        }
        *pf = row_sum;
    }
    // The mutual information and, in place of the joint probabilities, the
    // log ratios log(p(i, k) / pM(k)) the gradient weighs.
    let mut mi = 0.;
    if gradient {
        for (row, &pf) in joint[2 * nb..(nb - 2) * nb]
            .chunks_exact_mut(nb)
            .zip(&fixed_pdf[2..nb - 2])
        {
            image_basic::cancelled(cancel)?;
            if pf > TINY {
                let log_pf = libm::log(pf);
                for (h, &pm) in row[1..].iter_mut().zip(&moving_pdf[1..]) {
                    let pj = std::mem::take(h);
                    if pj > TINY && pm > TINY {
                        let ratio = libm::log(pj / pm);
                        *h = ratio;
                        mi += pj * (ratio - log_pf);
                    }
                }
            } else {
                row[1..].fill(0.);
            }
        }
    } else {
        for (row, &pf) in joint[2 * nb..(nb - 2) * nb]
            .chunks_exact(nb)
            .zip(&fixed_pdf[2..nb - 2])
        {
            image_basic::cancelled(cancel)?;
            if pf > TINY {
                let log_pf = libm::log(pf);
                for (&pj, &pm) in row[1..].iter().zip(&moving_pdf[1..]) {
                    if pj > TINY && pm > TINY {
                        let ratio = libm::log(pj / pm);
                        mi += pj * (ratio - log_pf);
                    }
                }
            }
        }
        return Ok(Some(Eval {
            value: -mi,
            gradient: Vec::new(),
        }));
    }
    // d(-MI)/dp_j = 1/(n binsize) sum over samples of
    // sum_k B3'(k - term) log(p(i, k)/pM(k)) * (grad M . dU/dp_j).
    let table: &[f64] = joint;
    let np = p.len();
    let jac = ModelJacobian::new(model, p);
    let mut total = [0.; MAX_PARAMS];
    if cache_grad {
        image_basic::cancelled(cancel)?;
        for gs in grad_samples.iter() {
            let k0 = gs.k0 as usize;
            let base = gs.fixed_bin as usize * nb + k0 - 1;
            let w = bspline3_derivative_dot(table, base, k0, gs.term);
            if w != 0. {
                jac.accumulate(gs.x, gs.y, w, gs.gx, gs.gy, &mut total);
            }
        }
    } else {
        let block = |k: usize| -> Result<[f64; MAX_PARAMS]> {
            image_basic::cancelled(cancel)?;
            let mut g = [0.; MAX_PARAMS];
            let (start, end) = (k * BLOCK, ((k + 1) * BLOCK).min(slots));
            level.mattes_samples(start..end, t, row_terms, |x, y, u, v, fb| {
                if let Some([m, gx, gy]) = level.moving_at(u, v) {
                    let term = bins.moving.term(m);
                    let k0 = bins.index(term);
                    let base = fb as usize * nb + k0 - 1;
                    let w = bspline3_derivative_dot(table, base, k0, term);
                    if w != 0. {
                        jac.accumulate(x, y, w, gx, gy, &mut g);
                    }
                }
            });
            Ok(g)
        };
        if parallel {
            let parts = run_blocks(slots, block)?;
            for g in &parts {
                for (t, v) in total.iter_mut().zip(g) {
                    *t += v;
                }
            }
        } else {
            let blocks = slots.div_ceil(BLOCK);
            for k in 0..blocks {
                let g = block(k)?;
                for (t, v) in total.iter_mut().zip(g) {
                    *t += v;
                }
            }
        }
    }
    let scale = 1. / (n * bins.moving.size);
    Ok(Some(Eval {
        value: -mi,
        gradient: total[..np].iter().map(|g| g * scale).collect(),
    }))
}

/// Why an optimization at one level stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine) enum Stop {
    /// The normalised gradient fell below GradientMagnitudeTolerance.
    GradientMagnitude,
    /// The relaxed step fell below MinimumStepLength.
    MinimumStepLength,
    /// MaximumIterations iterations ran.
    MaximumIterations,
    /// The evolutionary search radius fell to Epsilon.
    Epsilon,
}

impl Stop {
    pub(super) fn text(self) -> &'static str {
        match self {
            Stop::GradientMagnitude => "gradient magnitude below GradientMagnitudeTolerance",
            Stop::MinimumStepLength => "step length below MinimumStepLength",
            Stop::MaximumIterations => "MaximumIterations reached",
            Stop::Epsilon => "search radius at most Epsilon",
        }
    }
}

/// One progress report: after every iteration (`stop` None) and once at the
/// end of each level (`stop` Some).
#[allow(dead_code)] // `tform` is for the Registration Estimator (7c4).
#[derive(Clone, Debug)]
pub(in crate::engine) struct Progress {
    /// 1 = coarsest; `levels` = full resolution.
    pub level: usize,
    pub levels: usize,
    /// Fixed image size at this level.
    pub size: [usize; 2],
    pub iteration: usize,
    /// Cost at the start of the iteration (gradient descent) or of the
    /// parent after it (evolutionary).
    pub value: f64,
    /// Normalised gradient magnitude at the start of the iteration; NaN for
    /// the evolutionary search.
    pub gradient: f64,
    /// Step length taken (level pixels); the last one at a level end. For
    /// the evolutionary search: the search radius (Frobenius norm of A,
    /// level pixels) the iteration used.
    pub step: f64,
    /// The estimate after the iteration (moving to fixed), when valid.
    pub tform: Option<Tform>,
    pub stop: Option<Stop>,
}

/// The search over the parameters.
#[derive(Clone, Copy, Debug)]
pub(in crate::engine) enum Search {
    RegularStepGradientDescent(rc::RegularStepGradientDescent),
    OnePlusOneEvolutionary(rc::OnePlusOneEvolutionary),
}

impl Search {
    fn new(o: &rc::Optimizer) -> Result<Self> {
        match o {
            rc::Optimizer::RegularStepGradientDescent(o) => {
                Ok(Search::RegularStepGradientDescent(*o))
            }
            rc::Optimizer::OnePlusOneEvolutionary(o) => Ok(Search::OnePlusOneEvolutionary(*o)),
        }
    }
}

/// What imregtform estimates.
#[derive(Clone, Debug)]
pub(in crate::engine) struct Settings {
    pub ty: TransformType,
    pub optimizer: rc::Optimizer,
    pub metric: rc::Metric,
    /// Starting moving-to-fixed transformation (None: identity).
    pub initial: Option<Tform>,
    /// Pyramid levels, at least 1.
    pub levels: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ty: TransformType::Rigid,
            optimizer: rc::Optimizer::RegularStepGradientDescent(Default::default()),
            metric: rc::Metric::MeanSquares,
            initial: None,
            levels: 3,
        }
    }
}

/// An image to register: m-by-n column-major values placed by `r`.
#[derive(Clone, Copy, Debug)]
pub(in crate::engine) struct Image<'a> {
    pub data: &'a [f64],
    pub size: [usize; 2],
    pub r: &'a Imref2d,
}

impl<'a> Image<'a> {
    fn plane(&self) -> Plane<'a> {
        Plane {
            h: self.size[0],
            w: self.size[1],
            data: Cow::Borrowed(self.data),
            r: self.r.clone(),
        }
    }
}

/// Per-iteration progress callback shared by the optimizers.
type ReportFn<'a> = dyn FnMut(usize, f64, f64, f64, &[f64], Option<Stop>) -> Result<()> + 'a;

/// Regular step gradient descent at one level (ITK's rules): the step starts
/// at MaximumStepLength; it is multiplied by RelaxationFactor whenever the
/// normalised gradient turns by more than 90 degrees from the previous one;
/// the search stops when the gradient magnitude is below
/// GradientMagnitudeTolerance, when the step falls below MinimumStepLength or
/// after MaximumIterations steps. Each step moves the normalised parameters
/// by the step length against the gradient.
#[allow(clippy::too_many_arguments)]
fn regular_step(
    cancel: &AtomicBool,
    o: &rc::RegularStepGradientDescent,
    cost: &Cost,
    level: &Level,
    model: &Model,
    p: &mut [f64],
    scratch: &mut Scratch,
    report: &mut ReportFn<'_>,
    overlap: &dyn Fn(usize) -> String,
) -> Result<()> {
    let scales = level.scales(model, p, cancel)?;
    let mut step = o.maximum_step_length;
    let mut previous = vec![0.; p.len()];
    let mut iteration = 0;
    let mut last = (f64::NAN, f64::NAN);
    loop {
        if iteration as f64 >= o.maximum_iterations {
            return report(
                iteration,
                last.0,
                last.1,
                step,
                p,
                Some(Stop::MaximumIterations),
            );
        }
        iteration += 1;
        image_basic::cancelled(cancel)?;
        let eval = cost
            .evaluate(cancel, level, model, p, true, None, scratch)?
            .ok_or_else(|| overlap(iteration))?;
        let g: Vec<f64> = eval
            .gradient
            .iter()
            .zip(&scales)
            .map(|(g, c)| g / c)
            .collect();
        let magnitude = g.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !(eval.value.is_finite() && magnitude.is_finite()) {
            return Err(format!(
                "the metric is not finite at iteration {iteration} (value {}, gradient {magnitude})",
                eval.value
            ));
        }
        last = (eval.value, magnitude);
        if magnitude < o.gradient_magnitude_tolerance {
            return report(
                iteration,
                eval.value,
                magnitude,
                step,
                p,
                Some(Stop::GradientMagnitude),
            );
        }
        let turn: f64 = g.iter().zip(&previous).map(|(a, b)| a * b).sum();
        if turn < 0. {
            step *= o.relaxation_factor;
        }
        if step < o.minimum_step_length {
            return report(
                iteration,
                eval.value,
                magnitude,
                step,
                p,
                Some(Stop::MinimumStepLength),
            );
        }
        for ((pj, gj), c) in p.iter_mut().zip(&g).zip(&scales) {
            *pj -= step * gj / magnitude / c;
        }
        previous = g;
        report(iteration, eval.value, magnitude, step, p, None)?;
    }
}

/// One-plus-one evolutionary search at one level (ITK's rules): A starts
/// as InitialRadius times the identity in normalised units (level pixels);
/// each iteration tries child = parent + A z with z standard normal and
/// keeps it when its cost is lower (a child without overlap or with a
/// non-finite cost is worse); then the search stops if the Frobenius norm
/// of A is at most Epsilon, else A += (adjust - 1)/|z|^2 (A z) z' with
/// adjust GrowthFactor after a success and GrowthFactor^(-1/4) after a
/// failure. At most MaximumIterations children per level.
#[allow(clippy::too_many_arguments)]
fn one_plus_one(
    cancel: &AtomicBool,
    o: &rc::OnePlusOneEvolutionary,
    cost: &Cost,
    level: &Level,
    model: &Model,
    p: &mut [f64],
    random: &mut Random,
    scratch: &mut Scratch,
    report: &mut ReportFn<'_>,
    overlap: &dyn Fn(usize) -> String,
) -> Result<()> {
    let scales = level.scales(model, p, cancel)?;
    let n = p.len();
    // A, column-major, in normalised units.
    let mut a = vec![0.; n * n];
    for i in 0..n {
        a[i * n + i] = o.initial_radius;
    }
    let shrink = o.growth_factor.powf(-0.25);
    let mut parent = cost
        .evaluate(cancel, level, model, p, false, None, scratch)?
        .ok_or_else(|| overlap(0))?
        .value;
    if !parent.is_finite() {
        return Err(format!(
            "the metric is not finite at the start of the level (value {parent})"
        ));
    }
    let (mut z, mut delta, mut child) = (vec![0.; n], vec![0.; n], vec![0.; n]);
    let mut radius = o.initial_radius * (n as f64).sqrt();
    let mut iteration = 0;
    while (iteration as f64) < o.maximum_iterations {
        iteration += 1;
        image_basic::cancelled(cancel)?;
        z.fill_with(|| random.normal());
        for (r, dr) in delta.iter_mut().enumerate() {
            *dr = z.iter().enumerate().map(|(c, zc)| a[c * n + r] * zc).sum();
        }
        for (((cj, pj), dj), sj) in child.iter_mut().zip(&*p).zip(&delta).zip(&scales) {
            *cj = pj + dj / sj;
        }
        let better =
            match cost.evaluate(cancel, level, model, &child, false, Some(parent), scratch)? {
                Some(e) if e.value < parent => {
                    parent = e.value;
                    p.copy_from_slice(&child);
                    true
                }
                _ => false,
            };
        radius = a.iter().map(|v| v * v).sum::<f64>().sqrt();
        if radius <= o.epsilon {
            return report(iteration, parent, f64::NAN, radius, p, Some(Stop::Epsilon));
        }
        let adjust = if better { o.growth_factor } else { shrink };
        let zz: f64 = z.iter().map(|v| v * v).sum();
        if zz > 0. {
            let alpha = (adjust - 1.) / zz;
            for (c, zc) in z.iter().enumerate() {
                for (r, dr) in delta.iter().enumerate() {
                    a[c * n + r] += alpha * dr * zc;
                }
            }
        }
        report(iteration, parent, f64::NAN, radius, p, None)?;
    }
    report(
        iteration,
        parent,
        f64::NAN,
        radius,
        p,
        Some(Stop::MaximumIterations),
    )
}

/// Smallest image dimension `levels` pyramid levels need.
pub(super) fn min_size(levels: usize) -> Option<usize> {
    let shift = u32::try_from(levels.checked_sub(1)?).ok()?;
    MIN_LEVEL_PIXELS
        .checked_shl(shift)
        .filter(|v| v >> shift == MIN_LEVEL_PIXELS)
}

/// The moving-to-fixed transformation that aligns `moving` with `fixed`,
/// of the class `settings.ty` gives. `progress` hears every iteration and
/// every level end (an error from it stops the estimate); `cancel` is
/// polled every iteration and every 16384 samples.
pub(in crate::engine) fn estimate(
    cancel: &AtomicBool,
    moving: Image,
    fixed: Image,
    settings: &Settings,
    progress: &mut dyn FnMut(&Progress) -> Result<()>,
) -> Result<Tform> {
    let cost = Cost::new(&settings.metric)?;
    let search = Search::new(&settings.optimizer)?;
    let levels = settings.levels.max(1);
    let smallest = |s: [usize; 2]| s[0].min(s[1]);
    let need = min_size(levels);
    if need.is_none_or(|n| smallest(moving.size) < n || smallest(fixed.size) < n) {
        let need = need.map_or("more".into(), |n| n.to_string());
        return Err(format!(
            "the images are too small for PyramidLevels = {levels}: each dimension of the moving and fixed images needs at least {need} pixels ({MIN_LEVEL_PIXELS} at the coarsest level, {MIN_LEVEL_PIXELS}*2^(PyramidLevels-1)); moving is {}-by-{}, fixed is {}-by-{}. Use fewer pyramid levels",
            moving.size[0], moving.size[1], fixed.size[0], fixed.size[1]
        ));
    }
    let kind = settings.ty.kind();
    let model = Model {
        ty: settings.ty,
        c: [
            (fixed.r.x[0] + fixed.r.x[1]) / 2.,
            (fixed.r.y[0] + fixed.r.y[1]) / 2.,
        ],
    };
    let mut p = match &settings.initial {
        None => model.identity(),
        Some(t) => {
            let t = Tform::from_premultiply(kind, t.matrix(), kind.class()).map_err(|m| {
                format!(
                    "InitialTransformation must be a {} transformation for transformType '{}' ({m})",
                    kind.class(),
                    settings.ty.name()
                )
            })?;
            let u = t
                .inverse()
                .map_err(|_| "InitialTransformation must be invertible".to_string())?;
            model.params(&u)
        }
    };
    // Pyramids, full resolution (borrowed) first.
    let mut fixed_levels = vec![fixed.plane()];
    let mut moving_levels = vec![moving.plane()];
    for _ in 1..levels {
        let f = fixed_levels.last().unwrap().reduce(cancel)?;
        let m = moving_levels.last().unwrap().reduce(cancel)?;
        fixed_levels.push(f);
        moving_levels.push(m);
    }
    let mut random = Random::new(SEED);
    let mut scratch = Scratch::default();
    let needs_gradient = matches!(search, Search::RegularStepGradientDescent(_));
    for stage in 1..=levels {
        let level = Level::new(
            fixed_levels.pop().expect("one plane per level"),
            moving_levels.pop().expect("one plane per level"),
            &cost,
            needs_gradient,
            stage,
            cancel,
        )?;
        let size = [level.fixed.h, level.fixed.w];
        let mut report = |iteration: usize,
                          value: f64,
                          gradient: f64,
                          step: f64,
                          p: &[f64],
                          stop: Option<Stop>|
         -> Result<()> {
            progress(&Progress {
                level: stage,
                levels,
                size,
                iteration,
                value,
                gradient,
                step,
                tform: model.tform(p).ok(),
                stop,
            })
        };
        let overlap = |iteration: usize| {
            format!(
                "no fixed pixel maps inside the moving image at pyramid level {stage} of {levels}, iteration {iteration}; the images do not overlap at the current transformation (give a closer 'InitialTransformation', or a smaller MaximumStepLength or InitialRadius)"
            )
        };
        match &search {
            Search::RegularStepGradientDescent(o) => regular_step(
                cancel,
                o,
                &cost,
                &level,
                &model,
                &mut p,
                &mut scratch,
                &mut report,
                &overlap,
            )?,
            Search::OnePlusOneEvolutionary(o) => one_plus_one(
                cancel,
                o,
                &cost,
                &level,
                &model,
                &mut p,
                &mut random,
                &mut scratch,
                &mut report,
                &overlap,
            )?,
        }
    }
    model.tform(&p)
}

// ------------------------------------------------------------------ builtins

const OPTIONS: [&str; 3] = [
    "DisplayOptimization",
    "InitialTransformation",
    "PyramidLevels",
];

pub(super) fn usage(who: &str) -> String {
    format!(
        "{who}: expected {who}(moving, fixed, transformType, optimizer, metric) or {who}(moving, Rmoving, fixed, Rfixed, transformType, optimizer, metric), then name-value pairs 'DisplayOptimization', 'InitialTransformation', 'PyramidLevels'"
    )
}

/// A parameter name: exact or a unique prefix, any case.
pub(super) fn option(who: &str, name: &str) -> Result<&'static str> {
    if let Some(found) = OPTIONS.iter().find(|o| o.eq_ignore_ascii_case(name)) {
        return Ok(found);
    }
    let lower = name.to_ascii_lowercase();
    let matches: Vec<_> = OPTIONS
        .iter()
        .filter(|o| !lower.is_empty() && o.to_ascii_lowercase().starts_with(&lower))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        _ => Err(format!(
            "{who}: unknown parameter '{name}' (expected 'DisplayOptimization', 'InitialTransformation' or 'PyramidLevels')"
        )),
    }
}

/// Class name of any argument, for messages.
pub(super) fn class_name(e: &Engine, v: &Value) -> String {
    if let Some(g) = geo_of(e, v) {
        return g.class().into();
    }
    if e.obj_live()
        && let Some(c) = crate::engine::image_basic::registration_config::reg_config_value(e, v)
    {
        return c.class().into();
    }
    match v {
        Value::Text(_) => "char".into(),
        Value::QuotedString(_) => "string".into(),
        _ => v
            .clone()
            .array(&e.cancel)
            .map(|a| a.class().to_owned())
            .unwrap_or_else(|_| "unknown".into()),
    }
}

/// A 2-D grayscale image of a class the reference page lists.
fn grayscale(e: &Engine, who: &str, what: &str, v: &Value) -> Result<Img> {
    if geo_of(e, v).is_some()
        || (e.obj_live()
            && crate::engine::image_basic::registration_config::reg_config_value(e, v).is_some())
    {
        return Err(format!(
            "{who}: {what} must be an image, not a {} object. {}",
            class_name(e, v),
            usage(who)
        ));
    }
    let img = image_basic::image(e, who, v)?;
    let supported = match img.kind {
        ImageKind::Double => true,
        ImageKind::Logical => false,
        ImageKind::Typed(c) => !matches!(c.name(), "int64" | "uint64"),
    };
    if !supported {
        return Err(format!(
            "{who}: {what} must be single, double, int8, int16, int32, uint8, uint16 or uint32, not {}",
            class_name(e, v)
        ));
    }
    if img.c != 1 {
        // Reached only with imref2d referencing (other 3-D arrays go to
        // register3d as volumes, as the reference page reads them).
        return Err(format!(
            "{who}: {what} must be a 2-D grayscale image to go with an imref2d object, not a {}-by-{}-by-{} array. {who} registers 2-D grayscale images and 3-D grayscale volumes (place volumes with imref3d); RGB images are not accepted: convert them with rgb2gray first",
            img.h, img.w, img.c
        ));
    }
    if img.h == 0 || img.w == 0 {
        return Err(format!("{who}: {what} must not be empty"));
    }
    Ok(img)
}

fn referencing(
    e: &Engine,
    who: &str,
    what: &str,
    v: &Value,
    img: &Img,
    name: &str,
) -> Result<Imref2d> {
    let r = imref_of(e, v).ok_or_else(|| {
        format!(
            "{who}: {what} must be an imref2d object, not a {}. {}",
            class_name(e, v),
            usage(who)
        )
    })?;
    if r.size != [img.h as f64, img.w as f64] {
        return Err(format!(
            "{who}: {what}.ImageSize [{} {}] must match the size of {name} ({}-by-{})",
            r.size[0], r.size[1], img.h, img.w
        ));
    }
    Ok(r)
}

/// The parsed inputs of imregtform/imregister.
struct Inputs {
    moving: Img,
    rm: Imref2d,
    fixed: Img,
    rf: Imref2d,
    settings: Settings,
    display: bool,
}

fn inputs(e: &Engine, who: &str, args: &[Value]) -> Result<Inputs> {
    let referenced = args.get(1).is_some_and(|v| imref_of(e, v).is_some());
    let used = if referenced { 7 } else { 5 };
    if args.len() < used {
        return Err(format!("{who}: not enough input arguments. {}", usage(who)));
    }
    let moving = grayscale(e, who, "moving", &args[0])?;
    let (fixed, rm, rf) = if referenced {
        let fixed = grayscale(e, who, "fixed", &args[2])?;
        let rm = referencing(e, who, "Rmoving", &args[1], &moving, "moving")?;
        let rf = referencing(e, who, "Rfixed", &args[3], &fixed, "fixed")?;
        (fixed, rm, rf)
    } else {
        let fixed = grayscale(e, who, "fixed", &args[1])?;
        let rm = Imref2d::new([moving.h as f64, moving.w as f64]);
        let rf = Imref2d::new([fixed.h as f64, fixed.w as f64]);
        (fixed, rm, rf)
    };
    let (ty, opt, met) = (&args[used - 3], &args[used - 2], &args[used - 1]);
    let ty_text = image_basic::text(e, ty).ok_or_else(|| {
        format!(
            "{who}: transformType must be 'translation', 'rigid', 'similarity' or 'affine', not a {} input. {}",
            class_name(e, ty),
            usage(who)
        )
    })?;
    let ty = TransformType::parse(&ty_text).ok_or_else(|| {
        format!(
            "{who}: transformType must be 'translation', 'rigid', 'similarity' or 'affine', not '{ty_text}'"
        )
    })?;
    let optimizer = rc::optimizer(e, opt).ok_or_else(|| {
        let hint = if rc::metric(e, opt).is_some() {
            " (the optimizer comes before the metric)"
        } else {
            ""
        };
        format!(
            "{who}: OPTIMIZER must be a registration.optimizer object (RegularStepGradientDescent or OnePlusOneEvolutionary, made by imregconfig), not a {}{hint}",
            class_name(e, opt)
        )
    })?;
    let metric = rc::metric(e, met).ok_or_else(|| {
        format!(
            "{who}: METRIC must be a registration.metric object (MeanSquares or MattesMutualInformation, made by imregconfig), not a {}",
            class_name(e, met)
        )
    })?;
    let mut settings = Settings {
        ty,
        optimizer,
        metric,
        initial: None,
        levels: 3,
    };
    let mut display = false;
    let mut rest = &args[used..];
    while let Some(first) = rest.first() {
        let key = image_basic::text(e, first).ok_or_else(|| {
            format!(
                "{who}: expected a parameter name, not a {} input. {}",
                class_name(e, first),
                usage(who)
            )
        })?;
        let name = option(who, &key)?;
        let value = rest
            .get(1)
            .ok_or_else(|| format!("{who}: the parameter '{name}' needs a value"))?;
        match name {
            "DisplayOptimization" => {
                let v = image_basic::numbers(value)
                    .filter(|v| v.len() == 1 && !v[0].is_nan())
                    .ok_or_else(|| {
                        format!(
                            "{who}: DisplayOptimization must be a logical scalar (true or false)"
                        )
                    })?;
                display = v[0] != 0.;
            }
            "InitialTransformation" => {
                // Nonlinear tforms have no homogeneous matrix to start from.
                let t = tform_of(e, value).filter(|t| !matches!(t, Tform::Nonlinear(_)));
                settings.initial = Some(t.ok_or_else(|| {
                    format!(
                        "{who}: InitialTransformation must be a 2-D geometric transformation object (transltform2d, rigidtform2d, simtform2d, affinetform2d or affine2d), not a {}",
                        class_name(e, value)
                    )
                })?);
            }
            _ => {
                let v = image_basic::numbers(value)
                    .filter(|v| {
                        v.len() == 1 && v[0] >= 1. && v[0].fract() == 0. && v[0].is_finite()
                    })
                    .ok_or_else(|| format!("{who}: PyramidLevels must be a positive integer"))?;
                settings.levels = v[0].min(1e6) as usize;
            }
        }
        rest = &rest[2..];
    }
    Ok(Inputs {
        moving,
        rm,
        fixed,
        rf,
        settings,
        display,
    })
}

/// One DisplayOptimization line (our format; the reference page gives none).
fn display_line(p: &Progress) -> String {
    match p.stop {
        None if p.gradient.is_nan() => format!(
            "  iteration {:4}  metric {:.6e}  radius {:.4e}",
            p.iteration, p.value, p.step
        ),
        None => format!(
            "  iteration {:4}  metric {:.6e}  gradient {:.4e}  step {:.4e}",
            p.iteration, p.value, p.gradient, p.step
        ),
        Some(stop) => format!(
            "  stopped after {}: {}",
            crate::display_format::counted(p.iteration, "iteration"),
            stop.text()
        ),
    }
}

/// `imregtform(...)` and `imregister(...)`.
pub(in crate::engine) fn builtin(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let register = name == "imregister";
    if nargout > if register { 2 } else { 1 } {
        return Err("Too many output arguments.".into());
    }
    if super::register3d::is_volume_call(e, args) {
        return super::register3d::builtin(e, name, args, nargout, out);
    }
    let inputs = inputs(e, name, args)?;
    // Working memory: the moving image with its two gradients and both
    // pyramids (a third more).
    // Include the level's coordinate vectors and the two row products.
    let (mpx, fpx) = (inputs.moving.data.len(), inputs.fixed.data.len());
    let coordinates = inputs.fixed.w + 3 * inputs.fixed.h;
    let mattes = match inputs.settings.metric {
        rc::Metric::MattesMutualInformation(m) => {
            let bins = m.number_of_histogram_bins.clamp(0., MAX_BINS as f64) as usize;
            // Sample coordinates and bins, plus either parallel histogram
            // contributions or the cached gradients of at most one block.
            let sampled = if m.use_all_pixels {
                fpx.div_ceil(4)
            } else {
                fpx.div_ceil(4).saturating_add(
                    (m.number_of_spatial_samples as usize)
                        .min(fpx)
                        .saturating_mul(3),
                )
            };
            let cache = if matches!(
                inputs.settings.optimizer,
                rc::Optimizer::RegularStepGradientDescent(_)
            ) {
                fpx.min(BLOCK) * size_of::<GradSample>().div_ceil(8)
            } else {
                0
            };
            sampled
                .saturating_add(fpx.saturating_mul(2).max(cache))
                .saturating_add(bins * bins + 2 * bins)
        }
        rc::Metric::MeanSquares => 0,
    };
    e.preflight_elements(
        mpx.saturating_mul(4)
            .saturating_add(fpx / 2)
            .saturating_add(coordinates)
            .saturating_add(mattes),
    )?;
    let cancel = e.cancel.clone();
    let mut shown = 0;
    let mut progress = |p: &Progress| -> Result<()> {
        if !inputs.display {
            return Ok(());
        }
        if p.level != shown {
            shown = p.level;
            e.emit(
                out,
                format!(
                    "Pyramid level {} of {} ({}-by-{} fixed image):",
                    p.level, p.levels, p.size[0], p.size[1]
                ),
            )?;
        }
        e.emit(out, display_line(p))
    };
    let tform = estimate(
        &cancel,
        Image {
            data: &inputs.moving.data,
            size: [inputs.moving.h, inputs.moving.w],
            r: &inputs.rm,
        },
        Image {
            data: &inputs.fixed.data,
            size: [inputs.fixed.h, inputs.fixed.w],
            r: &inputs.rf,
        },
        &inputs.settings,
        &mut progress,
    )
    .map_err(|m| {
        if m == "Calculation cancelled" || m.starts_with(name) {
            m
        } else {
            format!("{name}: {m}")
        }
    })?;
    if !register {
        return Ok(vec![new_object(e, Geo::Tform(tform))?]);
    }
    let rf = inputs.rf;
    let (rows, cols) = (rf.size[0] as usize, rf.size[1] as usize);
    e.preflight_elements(rows * cols)?;
    let data = super::warp(
        &cancel,
        &inputs.moving.data,
        [inputs.moving.h, inputs.moving.w],
        &inputs.rm,
        &tform,
        &rf,
        Sampling {
            interp: Interp::Linear,
            fill: 0.,
            smooth: false,
        },
    )
    .map_err(|m| m.replacen("imwarp", name, 1))?;
    let image = Img {
        h: rows,
        w: cols,
        c: 1,
        kind: inputs.moving.kind,
        data,
    };
    let mut outputs = vec![image_basic::to_value(e, image)?];
    if nargout > 1 {
        outputs.push(new_object(e, Geo::Imref(rf))?);
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(h: usize, w: usize, random: &mut Random) -> Plane<'static> {
        Plane {
            h,
            w,
            data: Cow::Owned((0..h * w).map(|_| random.normal()).collect()),
            r: Imref2d::new([h as f64, w as f64]),
        }
    }

    /// The batched value pass gives the bits of the per-pixel formulas:
    /// inside, on and beyond the image edge, with odd column lengths, with
    /// and without non-finite moving pixels.
    #[test]
    fn batches_match_the_per_sample_formulas_exactly() {
        let cancel = AtomicBool::new(false);
        let mut random = Random::new(SEED);
        let nb = 9;
        let cost = Cost::MattesMutualInformation {
            bins: nb,
            samples: None,
        };
        for (h, w, broken) in [(67, 13, false), (8, 9, false), (67, 13, true)] {
            let fixed = plane(h, w, &mut random);
            let mut moving = plane(h, w, &mut random);
            if broken {
                moving.data.to_mut()[h + 3] = f64::NAN;
            }
            let level = Level::new(fixed, moving, &cost, false, 1, &cancel).unwrap();
            let bins = level.bins.unwrap();
            for t in [
                [[1., 0., 0.], [0., 1., 0.]],
                [[1., 0., 0.5], [0., 1., -0.5]],
                [[1.07, 0.04, -1.3], [-0.05, 0.93, 2.1]],
                [[1., 0., 1e12], [0., 1., f64::NAN]],
            ] {
                let mut scratch = Scratch::default();
                scratch.prepare_row_terms(&level.ys, t[0][1], t[1][1]);
                let rows = (scratch.ty0.as_slice(), scratch.ty1.as_slice());
                let (mut batched, mut single) = (vec![0.; nb * nb], vec![0.; nb * nb]);
                let mut parzen = ParzenBatch::new();
                let mut seen = 0;
                level.moving_batches(2..h * w, t, rows, |first, values| {
                    parzen.fill(&bins, values);
                    for (i, &m) in values.iter().enumerate() {
                        let at = first + i;
                        let (x, y) = (level.xs[at / h], level.ys[at % h]);
                        let expected = level.moving_value_at(
                            (t[0][0] * x + t[0][1] * y) + t[0][2],
                            (t[1][0] * x + t[1][1] * y) + t[1][2],
                        );
                        assert_eq!(m.is_nan(), expected.is_none(), "pixel {at}");
                        if let Some(e) = expected {
                            assert_eq!(m.to_bits(), e.to_bits(), "pixel {at}");
                            let fb = level.fixed_bins[at];
                            parzen.add(i, fb, nb, &mut batched);
                            let term = bins.moving.term(e);
                            let k0 = bins.index(term);
                            let base = fb as usize * nb + k0 - 1;
                            accumulate_bspline3(&mut single, base, k0, term);
                        }
                    }
                    seen += values.len();
                    true
                });
                assert_eq!(seen, h * w - 2);
                let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(&batched), bits(&single));
            }
        }
    }

    /// Mean squares gives up only on values that are not below the limit.
    #[test]
    fn mean_squares_rejects_only_values_at_or_above_the_limit() {
        let cancel = AtomicBool::new(false);
        let mut random = Random::new(SEED);
        let (fixed, moving) = (plane(70, 11, &mut random), plane(70, 11, &mut random));
        let level = Level::new(fixed, moving, &Cost::MeanSquares, false, 1, &cancel).unwrap();
        let model = Model {
            ty: TransformType::Translation,
            c: [0.; 2],
        };
        let mut scratch = Scratch::default();
        for p in [[0., 0.], [3.2, -1.7]] {
            let mut value = |limit: Option<f64>| {
                mean_squares(&cancel, &level, &model, &p, false, limit, &mut scratch)
                    .unwrap()
                    .map(|e| e.value)
            };
            let full = value(None).unwrap();
            assert_eq!(value(Some(full.next_up())), Some(full));
            assert!(value(Some(full)).is_none_or(|v| v >= full));
            assert_eq!(value(Some(full / 4.)), None);
        }
    }
}
