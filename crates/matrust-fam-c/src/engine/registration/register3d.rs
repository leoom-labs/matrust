//! imregtform and imregister on 3-D grayscale volumes (IPT stage 2 piece 23),
//! written from the public MathWorks imregtform/imregister reference pages
//! ("a 3-D numeric array representing a 3-D grayscale volume"; "The
//! reference image must have the same dimensionality as the image to be
//! registered") and the same public ITK algorithm descriptions as the 2-D
//! code in register.rs. No MathWorks code or examples.
//!
//! Everything follows the 2-D rules of register.rs with one more axis:
//!
//! - U(x) = A (x - c) + c + t maps fixed world to moving world, c the centre
//!   of Rfixed's world box; the result is its inverse (moving to fixed).
//!   translation: A = I, parameters [tx ty tz]; rigid: A = R(w) with w the
//!   rotation vector (axis times angle, radians; Rodrigues' formula), then
//!   t; similarity: A = s R(w), [s w t]; affine: A row by row, [A(:)' t].
//! - MeanSquares and MattesMutualInformation as in 2-D (trilinear moving
//!   values and gradients; the half voxel beyond the outer voxel centres
//!   repeats the edge value), "physical shift" parameter scales in fixed
//!   voxels of the level, the [1 3 3 1]/8 pyramid along all three axes,
//!   regular step gradient descent and one-plus-one evolutionary search with
//!   the same seeds and stopping rules.
//! - imregister warps moving with the 3-D imwarp (linear, fill 0) onto
//!   Rfixed's grid.
use super::super::image_basic::{self, Img, Kind as ImageKind, registration_config as rc};
use super::super::{Engine, Execution, Value};
use super::imref3d::Imref3d;
use super::register::{
    BLOCK, Cost, MAX_BINS, MIN_LEVEL_PIXELS, Random, SEED, Stop, TINY, TransformType, Window,
    bspline3, bspline3_derivative, class_name, min_size, option, pick, run_blocks, usage,
};
use super::tform::{Kind, Tform};
use super::tform3d::Tform3d;
use super::{Geo, Interp, geo_of, new_object};
use crate::Result;
use nalgebra::{Matrix3, Matrix4, Rotation3, Vector3};
use std::borrow::Cow;
use std::sync::atomic::AtomicBool;

/// Most parameters a 3-D model has (affine: 9 + 3).
const MAX_PARAMS: usize = 12;

/// Step of the central differences of the rotation matrix per rotation
/// vector component (radians): truncation ~1e-12, rounding ~1e-10.
const ROTATION_STEP: f64 = 1e-6;

fn kind_of(ty: TransformType) -> Kind {
    match ty {
        TransformType::Translation => Kind::Transl3d,
        TransformType::Rigid => Kind::Rigid3d,
        TransformType::Similarity => Kind::Sim3d,
        TransformType::Affine => Kind::Affine3d,
    }
}

/// The rotation matrix of the rotation vector `w` (Rodrigues' formula,
/// Taylor series of its coefficients near 0).
fn rodrigues(w: [f64; 3]) -> Matrix3<f64> {
    let t2 = w[0] * w[0] + w[1] * w[1] + w[2] * w[2];
    let t = t2.sqrt();
    let (a, b) = if t < 1e-4 {
        (
            1. - t2 / 6. + t2 * t2 / 120.,
            0.5 - t2 / 24. + t2 * t2 / 720.,
        )
    } else {
        (libm::sin(t) / t, (1. - libm::cos(t)) / t2)
    };
    let k = Matrix3::new(0., -w[2], w[1], w[2], 0., -w[0], -w[1], w[0], 0.);
    Matrix3::identity() + k * a + k * k * b
}

/// d R(w) / d w_j by central differences.
fn rodrigues_derivative(w: [f64; 3], j: usize) -> Matrix3<f64> {
    let (mut plus, mut minus) = (w, w);
    plus[j] += ROTATION_STEP;
    minus[j] -= ROTATION_STEP;
    (rodrigues(plus) - rodrigues(minus)) / (2. * ROTATION_STEP)
}

/// The rotation vector of a rotation matrix.
fn rotation_vector(r: &Matrix3<f64>) -> Vec<f64> {
    let v = Rotation3::from_matrix_unchecked(*r).scaled_axis();
    vec![v[0], v[1], v[2]]
}

/// U(x) = A (x - c) + c + t, fixed world to moving world.
#[derive(Clone, Copy, Debug)]
struct Model {
    ty: TransformType,
    c: Vector3<f64>,
}

impl Model {
    fn linear(&self, p: &[f64]) -> Matrix3<f64> {
        match self.ty {
            TransformType::Translation => Matrix3::identity(),
            TransformType::Rigid => rodrigues([p[0], p[1], p[2]]),
            TransformType::Similarity => rodrigues([p[1], p[2], p[3]]) * p[0],
            TransformType::Affine => Matrix3::from_row_slice(&p[..9]),
        }
    }
    /// A and the offset b of U(x) = A x + b.
    fn map(&self, p: &[f64]) -> (Matrix3<f64>, Vector3<f64>) {
        let n = p.len();
        let t = Vector3::new(p[n - 3], p[n - 2], p[n - 1]);
        let a = self.linear(p);
        if self.ty == TransformType::Translation {
            return (a, t);
        }
        (a, self.c + t - a * self.c)
    }
    /// dA/dp_j of the linear parameters (the translations follow).
    fn derivatives(&self, p: &[f64]) -> Vec<Matrix3<f64>> {
        match self.ty {
            TransformType::Translation => Vec::new(),
            TransformType::Rigid => (0..3)
                .map(|j| rodrigues_derivative([p[0], p[1], p[2]], j))
                .collect(),
            TransformType::Similarity => {
                let w = [p[1], p[2], p[3]];
                let mut d = vec![rodrigues(w)];
                d.extend((0..3).map(|j| rodrigues_derivative(w, j) * p[0]));
                d
            }
            TransformType::Affine => (0..9)
                .map(|j| {
                    let mut m = Matrix3::zeros();
                    m[(j / 3, j % 3)] = 1.;
                    m
                })
                .collect(),
        }
    }
    /// dU/dp_j at the fixed world point `x`, into `d[j]`, given the
    /// [`Self::derivatives`] `da`.
    #[inline]
    fn jacobian(&self, da: &[Matrix3<f64>], x: [f64; 3], d: &mut [[f64; 3]; MAX_PARAMS]) {
        let u = Vector3::new(x[0] - self.c[0], x[1] - self.c[1], x[2] - self.c[2]);
        for (dj, m) in d.iter_mut().zip(da) {
            let v = m * u;
            *dj = [v[0], v[1], v[2]];
        }
        let n = da.len();
        d[n] = [1., 0., 0.];
        d[n + 1] = [0., 1., 0.];
        d[n + 2] = [0., 0., 1.];
    }
    fn identity(&self) -> Vec<f64> {
        match self.ty {
            TransformType::Translation => vec![0.; 3],
            TransformType::Rigid => vec![0.; 6],
            TransformType::Similarity => vec![1., 0., 0., 0., 0., 0., 0.],
            TransformType::Affine => vec![1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.],
        }
    }
    /// The parameters of the fixed-to-moving map `u` (checked to be of this
    /// model's form).
    fn params(&self, u: &Tform3d) -> Vec<f64> {
        let m = u.matrix();
        let a: Matrix3<f64> = m.fixed_view::<3, 3>(0, 0).into_owned();
        let b = Vector3::new(m[(0, 3)], m[(1, 3)], m[(2, 3)]);
        if self.ty == TransformType::Translation {
            return vec![b[0], b[1], b[2]];
        }
        let mut p = match self.ty {
            TransformType::Rigid => rotation_vector(&a),
            TransformType::Similarity => {
                let s = a.determinant().cbrt();
                let mut p = vec![s];
                p.extend(rotation_vector(&(a / s)));
                p
            }
            _ => a.transpose().as_slice().to_vec(),
        };
        let t = a * self.c + b - self.c;
        p.extend([t[0], t[1], t[2]]);
        p
    }
    /// The moving-to-fixed transformation (the inverse of U) of the class of
    /// the transformation type.
    fn tform(&self, p: &[f64]) -> Result<Tform3d> {
        if self.ty == TransformType::Similarity && (p[0].is_nan() || p[0] <= 0.) {
            return Err(format!("the estimated scale ({}) is not positive", p[0]));
        }
        let (a, b) = self.map(p);
        let mut m = Matrix4::identity();
        m.fixed_view_mut::<3, 3>(0, 0).copy_from(&a);
        m.fixed_view_mut::<3, 1>(0, 3).copy_from(&b);
        Tform3d::from_matrix(kind_of(self.ty), m)
            .and_then(|u| u.inverse())
            .map_err(|_| "the estimated transformation is singular or not finite".into())
    }
}

/// One volume of a pyramid level: rows-by-columns-by-planes column-major
/// values (borrowed at full resolution) and their referencing object.
#[derive(Clone, Debug)]
struct Volume<'a> {
    size: [usize; 3],
    data: Cow<'a, [f64]>,
    r: Imref3d,
}

/// Halves `data` (`size`, column-major) along `axis` with the [1 3 3 1]/8
/// filter over voxel pairs (2k-1, 2k), edges repeated.
fn halve(
    data: &[f64],
    size: [usize; 3],
    axis: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<f64>, usize)> {
    const WEIGHTS: [f64; 4] = [0.125, 0.375, 0.375, 0.125];
    let n = size[axis];
    let n2 = n.div_ceil(2);
    let stride: usize = size[..axis].iter().product();
    let outer: usize = size[axis + 1..].iter().product();
    let mut out = vec![0.; stride * n2 * outer];
    for o in 0..outer {
        image_basic::cancelled(cancel)?;
        for k in 0..n2 {
            let dst = &mut out[(o * n2 + k) * stride..][..stride];
            let first = 2 * k as i64 - 1;
            for (i, w) in WEIGHTS.into_iter().enumerate() {
                let t = (first + i as i64).clamp(0, n as i64 - 1) as usize;
                let src = &data[(o * n + t) * stride..][..stride];
                for (d, s) in dst.iter_mut().zip(src) {
                    *d += w * s;
                }
            }
        }
    }
    Ok((out, n2))
}

impl Volume<'_> {
    fn len(&self) -> usize {
        self.size.iter().product()
    }
    /// Half size along each axis (ceil); the world box keeps its first
    /// corner, the voxel extents double.
    fn reduce(&self, cancel: &AtomicBool) -> Result<Volume<'static>> {
        let mut size = self.size;
        let mut data: Cow<[f64]> = Cow::Borrowed(&self.data);
        for axis in 0..3 {
            let (d, n2) = halve(&data, size, axis, cancel)?;
            size[axis] = n2;
            data = Cow::Owned(d);
        }
        let e = self.r.extents();
        // World x, y, z run along columns, rows, planes.
        let counts = [size[1], size[0], size[2]];
        let limits = std::array::from_fn(|j| {
            let l0 = self.r.limits[j][0];
            [l0, l0 + 2. * e[j] * counts[j] as f64]
        });
        let r = Imref3d::with_limits(size.map(|v| v as f64), limits)?;
        Ok(Volume {
            size,
            data: Cow::Owned(data.into_owned()),
            r,
        })
    }
}

/// The volume with its central-difference derivatives per world unit
/// (one-sided at the edges): [value, d/dx, d/dy, d/dz] per voxel.
fn with_gradients(v: &Volume, cancel: &AtomicBool) -> Result<Vec<[f64; 4]>> {
    let [h, w, d] = v.size;
    let e = v.r.extents();
    let at = |r: usize, c: usize, k: usize| v.data[(k * w + c) * h + r];
    let mut out = vec![[0.; 4]; h * w * d];
    for k in 0..d {
        image_basic::cancelled(cancel)?;
        let (k0, k1) = (k.saturating_sub(1), (k + 1).min(d - 1));
        for c in 0..w {
            let (c0, c1) = (c.saturating_sub(1), (c + 1).min(w - 1));
            for r in 0..h {
                let (r0, r1) = (r.saturating_sub(1), (r + 1).min(h - 1));
                let o = &mut out[(k * w + c) * h + r];
                o[0] = at(r, c, k);
                if c1 > c0 {
                    o[1] = (at(r, c1, k) - at(r, c0, k)) / ((c1 - c0) as f64 * e[0]);
                }
                if r1 > r0 {
                    o[2] = (at(r1, c, k) - at(r0, c, k)) / ((r1 - r0) as f64 * e[1]);
                }
                if k1 > k0 {
                    o[3] = (at(r, c, k1) - at(r, c, k0)) / ((k1 - k0) as f64 * e[2]);
                }
            }
        }
    }
    Ok(out)
}

/// The joint histogram layout of the Mattes metric at one level.
#[derive(Clone, Copy, Debug)]
struct Bins {
    count: usize,
    fixed: Window,
    moving: Window,
}

impl Bins {
    #[inline]
    fn index(&self, term: f64) -> usize {
        (term.max(2.) as usize).min(self.count - 3)
    }
}

/// One pyramid level.
struct Level<'a> {
    fixed: Volume<'a>,
    /// Moving volume size [rows, columns, planes] and referencing.
    msize: [usize; 3],
    mr: Imref3d,
    moving: Vec<[f64; 4]>,
    picks: Option<Vec<usize>>,
    bins: Option<Bins>,
}

impl<'a> Level<'a> {
    fn new(
        fixed: Volume<'a>,
        moving: &Volume,
        cost: &Cost,
        stage: usize,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let (mut picks, mut bins) = (None, None);
        if let Cost::MattesMutualInformation {
            bins: count,
            samples,
        } = *cost
        {
            bins = Some(Bins {
                count,
                fixed: Window::new(&fixed.data, count),
                moving: Window::new(&moving.data, count),
            });
            picks = samples.and_then(|wanted| pick(&fixed.data, wanted, stage));
        }
        Ok(Level {
            msize: moving.size,
            mr: moving.r.clone(),
            moving: with_gradients(moving, cancel)?,
            fixed,
            picks,
            bins,
        })
    }
    fn slots(&self) -> usize {
        self.picks.as_ref().map_or(self.fixed.len(), Vec::len)
    }
    /// Calls `f(world point, value)` for the finite fixed samples in the
    /// slots `start..end`.
    #[inline]
    fn samples(&self, start: usize, end: usize, mut f: impl FnMut([f64; 3], f64)) {
        let p = &self.fixed;
        let [h, w, _] = p.size;
        let e = p.r.extents();
        let l = &p.r.limits;
        let mut visit = |i: usize| {
            let v = p.data[i];
            if v.is_finite() {
                let (r, c, k) = (i % h, (i / h) % w, i / (h * w));
                f(
                    [
                        l[0][0] + (c as f64 + 0.5) * e[0],
                        l[1][0] + (r as f64 + 0.5) * e[1],
                        l[2][0] + (k as f64 + 0.5) * e[2],
                    ],
                    v,
                );
            }
        };
        match &self.picks {
            Some(picks) => picks[start..end].iter().for_each(|&i| visit(i)),
            None => (start..end).for_each(visit),
        }
    }
    /// RMS shift (fixed voxels of this level) of every fixed voxel per unit
    /// change of each parameter at `p`.
    fn scales(&self, model: &Model, p: &[f64], cancel: &AtomicBool) -> Result<Vec<f64>> {
        let e = self.fixed.r.extents();
        let da = model.derivatives(p);
        let mut total = vec![0.; p.len()];
        let mut count = 0usize;
        let mut d = [[0.; 3]; MAX_PARAMS];
        let n = self.fixed.len();
        let p0 = &self.fixed;
        let [h, w, _] = p0.size;
        let l = &p0.r.limits;
        for start in (0..n).step_by(BLOCK) {
            image_basic::cancelled(cancel)?;
            for i in start..(start + BLOCK).min(n) {
                if !p0.data[i].is_finite() {
                    continue;
                }
                let (r, c, k) = (i % h, (i / h) % w, i / (h * w));
                let x = [
                    l[0][0] + (c as f64 + 0.5) * e[0],
                    l[1][0] + (r as f64 + 0.5) * e[1],
                    l[2][0] + (k as f64 + 0.5) * e[2],
                ];
                model.jacobian(&da, x, &mut d);
                for (t, dj) in total.iter_mut().zip(&d) {
                    let s: [f64; 3] = std::array::from_fn(|a| dj[a] / e[a]);
                    *t += s[0] * s[0] + s[1] * s[1] + s[2] * s[2];
                }
                count += 1;
            }
        }
        let count = count.max(1) as f64;
        Ok(total
            .into_iter()
            .map(|t| (t / count).sqrt().max(1e-12))
            .collect())
    }
    /// U as a map from fixed world to moving intrinsic coordinates (rows
    /// x, y, z of a 3-by-4 affine map).
    fn to_moving_intrinsic(&self, a: &Matrix3<f64>, b: &Vector3<f64>) -> [[f64; 4]; 3] {
        let e = self.mr.extents();
        std::array::from_fn(|j| {
            [
                a[(j, 0)] / e[j],
                a[(j, 1)] / e[j],
                a[(j, 2)] / e[j],
                0.5 + (b[j] - self.mr.limits[j][0]) / e[j],
            ]
        })
    }
    /// Trilinear value and world gradient of the moving volume at intrinsic
    /// (x, y, z); None outside the voxel-centre hull plus half a voxel (where
    /// the edge values repeat) or where they are not finite.
    #[inline]
    fn moving_at(&self, u: [f64; 3]) -> Option<[f64; 4]> {
        let [mh, mw, md] = self.msize;
        let n = [mw as f64, mh as f64, md as f64];
        let mut i0 = [0usize; 3];
        let mut f = [0.; 3];
        for j in 0..3 {
            if !(0.5..=n[j] + 0.5).contains(&u[j]) {
                return None;
            }
            let q = u[j].clamp(1., n[j]);
            let i = q.floor().min(n[j] - 1.) - 1.;
            i0[j] = i as usize;
            f[j] = q - (i + 1.);
        }
        let (sx, sz) = (mh, mh * mw);
        let base = i0[2] * sz + i0[0] * sx + i0[1];
        let m = &self.moving;
        let mut out = [0.; 4];
        for (dz, wz) in [(0, 1. - f[2]), (sz, f[2])] {
            for (dx, wx) in [(0, 1. - f[0]), (sx, f[0])] {
                for (dy, wy) in [(0, 1. - f[1]), (1, f[1])] {
                    let wt = wz * wx * wy;
                    let v = &m[base + dz + dx + dy];
                    for (o, x) in out.iter_mut().zip(v) {
                        *o += wt * x;
                    }
                }
            }
        }
        out.iter().all(|v| v.is_finite()).then_some(out)
    }
}

/// One cost evaluation.
struct Eval {
    value: f64,
    gradient: Vec<f64>,
}

#[inline]
fn apply(t: &[[f64; 4]; 3], x: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|j| t[j][0] * x[0] + t[j][1] * x[1] + t[j][2] * x[2] + t[j][3])
}

fn evaluate(
    cost: &Cost,
    cancel: &AtomicBool,
    level: &Level,
    model: &Model,
    p: &[f64],
    gradient: bool,
) -> Result<Option<Eval>> {
    match cost {
        Cost::MeanSquares => mean_squares(cancel, level, model, p, gradient),
        Cost::MattesMutualInformation { .. } => mattes(cancel, level, model, p, gradient),
    }
}

/// Mean of squared differences over the overlapping samples and its
/// gradient; None when no sample overlaps the moving volume.
fn mean_squares(
    cancel: &AtomicBool,
    level: &Level,
    model: &Model,
    p: &[f64],
    gradient: bool,
) -> Result<Option<Eval>> {
    let (a, b) = model.map(p);
    let t = level.to_moving_intrinsic(&a, &b);
    let da = model.derivatives(p);
    let n = p.len();
    let slots = level.slots();
    let parts = run_blocks(slots, |k| -> Result<(f64, [f64; MAX_PARAMS], usize)> {
        image_basic::cancelled(cancel)?;
        let (mut sum, mut grad, mut count) = (0., [0.; MAX_PARAMS], 0usize);
        let mut d = [[0.; 3]; MAX_PARAMS];
        let start = k * BLOCK;
        level.samples(start, (start + BLOCK).min(slots), |x, f| {
            let Some([m, gx, gy, gz]) = level.moving_at(apply(&t, x)) else {
                return;
            };
            let r = m - f;
            sum += r * r;
            count += 1;
            if gradient {
                model.jacobian(&da, x, &mut d);
                for (g, dj) in grad[..n].iter_mut().zip(&d) {
                    *g += r * (gx * dj[0] + gy * dj[1] + gz * dj[2]);
                }
            }
        });
        Ok((sum, grad, count))
    })?;
    let (mut sum, mut grad, mut count) = (0., [0.; MAX_PARAMS], 0usize);
    for (s, g, c) in &parts {
        sum += s;
        count += c;
        for (t, v) in grad.iter_mut().zip(g) {
            *t += v;
        }
    }
    if count == 0 {
        return Ok(None);
    }
    let count = count as f64;
    Ok(Some(Eval {
        value: sum / count,
        gradient: if gradient {
            grad[..n].iter().map(|g| 2. * g / count).collect()
        } else {
            Vec::new()
        },
    }))
}

/// Minus the Mattes mutual information of the overlapping samples and its
/// gradient; None when no sample overlaps the moving volume.
fn mattes(
    cancel: &AtomicBool,
    level: &Level,
    model: &Model,
    p: &[f64],
    gradient: bool,
) -> Result<Option<Eval>> {
    let bins = level.bins.expect("the Mattes metric sets up its bins");
    let nb = bins.count;
    let (a, b) = model.map(p);
    let t = level.to_moving_intrinsic(&a, &b);
    let slots = level.slots();
    let parts = run_blocks(slots, |k| -> Result<Vec<(u32, f64)>> {
        image_basic::cancelled(cancel)?;
        let (start, end) = (k * BLOCK, ((k + 1) * BLOCK).min(slots));
        let mut part = Vec::with_capacity(end - start);
        level.samples(start, end, |x, f| {
            if let Some([m, ..]) = level.moving_at(apply(&t, x)) {
                part.push((bins.index(bins.fixed.term(f)) as u32, bins.moving.term(m)));
            }
        });
        Ok(part)
    })?;
    let mut joint = vec![0.; nb * nb];
    let mut count = 0usize;
    for &(fixed_bin, term) in parts.iter().flatten() {
        let k0 = bins.index(term);
        let row = &mut joint[fixed_bin as usize * nb..][..nb];
        for (k, h) in row.iter_mut().enumerate().take(k0 + 3).skip(k0 - 1) {
            *h += bspline3(k as f64 - term);
        }
        count += 1;
    }
    drop(parts);
    if count == 0 {
        return Ok(None);
    }
    let n = count as f64;
    let mut fixed_pdf = vec![0.; nb];
    let mut moving_pdf = vec![0.; nb];
    for (row, pf) in joint.chunks_exact_mut(nb).zip(&mut fixed_pdf) {
        for (h, pm) in row.iter_mut().zip(&mut moving_pdf) {
            *h /= n;
            *pf += *h;
            *pm += *h;
        }
    }
    let mut mi = 0.;
    for (row, &pf) in joint.chunks_exact_mut(nb).zip(&fixed_pdf) {
        for (h, &pm) in row.iter_mut().zip(&moving_pdf) {
            let pj = std::mem::take(h);
            if pj > TINY && pm > TINY && pf > TINY {
                let ratio = libm::log(pj / pm);
                *h = ratio;
                mi += pj * (ratio - libm::log(pf));
            }
        }
    }
    if !gradient {
        return Ok(Some(Eval {
            value: -mi,
            gradient: Vec::new(),
        }));
    }
    let table = &joint;
    let np = p.len();
    let da = model.derivatives(p);
    let parts = run_blocks(slots, |k| -> Result<[f64; MAX_PARAMS]> {
        image_basic::cancelled(cancel)?;
        let mut g = [0.; MAX_PARAMS];
        let mut d = [[0.; 3]; MAX_PARAMS];
        let start = k * BLOCK;
        level.samples(start, (start + BLOCK).min(slots), |x, f| {
            let Some([m, gx, gy, gz]) = level.moving_at(apply(&t, x)) else {
                return;
            };
            let term = bins.moving.term(m);
            let k0 = bins.index(term);
            let row = &table[bins.index(bins.fixed.term(f)) * nb..][..nb];
            let w: f64 = (k0 - 1..=k0 + 2)
                .map(|k| bspline3_derivative(k as f64 - term) * row[k])
                .sum();
            if w == 0. {
                return;
            }
            model.jacobian(&da, x, &mut d);
            for (gj, dj) in g[..np].iter_mut().zip(&d) {
                *gj += w * (gx * dj[0] + gy * dj[1] + gz * dj[2]);
            }
        });
        Ok(g)
    })?;
    let mut total = [0.; MAX_PARAMS];
    for g in &parts {
        for (t, v) in total.iter_mut().zip(g) {
            *t += v;
        }
    }
    let scale = 1. / (n * bins.moving.size);
    Ok(Some(Eval {
        value: -mi,
        gradient: total[..np].iter().map(|g| g * scale).collect(),
    }))
}

/// One progress report (as in 2-D).
struct Progress {
    level: usize,
    levels: usize,
    size: [usize; 3],
    iteration: usize,
    value: f64,
    gradient: f64,
    step: f64,
    stop: Option<Stop>,
}

type ReportFn<'a> = dyn FnMut(usize, f64, f64, f64, Option<Stop>) -> Result<()> + 'a;

/// Regular step gradient descent at one level (the 2-D rules).
#[allow(clippy::too_many_arguments)]
fn regular_step(
    cancel: &AtomicBool,
    o: &rc::RegularStepGradientDescent,
    cost: &Cost,
    level: &Level,
    model: &Model,
    p: &mut [f64],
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
                Some(Stop::MaximumIterations),
            );
        }
        iteration += 1;
        image_basic::cancelled(cancel)?;
        let eval =
            evaluate(cost, cancel, level, model, p, true)?.ok_or_else(|| overlap(iteration))?;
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
                Some(Stop::MinimumStepLength),
            );
        }
        for ((pj, gj), c) in p.iter_mut().zip(&g).zip(&scales) {
            *pj -= step * gj / magnitude / c;
        }
        previous = g;
        report(iteration, eval.value, magnitude, step, None)?;
    }
}

/// One-plus-one evolutionary search at one level (the 2-D rules).
#[allow(clippy::too_many_arguments)]
fn one_plus_one(
    cancel: &AtomicBool,
    o: &rc::OnePlusOneEvolutionary,
    cost: &Cost,
    level: &Level,
    model: &Model,
    p: &mut [f64],
    random: &mut Random,
    report: &mut ReportFn<'_>,
    overlap: &dyn Fn(usize) -> String,
) -> Result<()> {
    let scales = level.scales(model, p, cancel)?;
    let n = p.len();
    let mut a = vec![0.; n * n];
    for i in 0..n {
        a[i * n + i] = o.initial_radius;
    }
    let shrink = o.growth_factor.powf(-0.25);
    let mut parent = evaluate(cost, cancel, level, model, p, false)?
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
        let better = match evaluate(cost, cancel, level, model, &child, false)? {
            Some(e) if e.value < parent => {
                parent = e.value;
                p.copy_from_slice(&child);
                true
            }
            _ => false,
        };
        radius = a.iter().map(|v| v * v).sum::<f64>().sqrt();
        if radius <= o.epsilon {
            return report(iteration, parent, f64::NAN, radius, Some(Stop::Epsilon));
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
        report(iteration, parent, f64::NAN, radius, None)?;
    }
    report(
        iteration,
        parent,
        f64::NAN,
        radius,
        Some(Stop::MaximumIterations),
    )
}

/// What a 3-D imregtform estimates.
struct Settings {
    ty: TransformType,
    optimizer: rc::Optimizer,
    metric: rc::Metric,
    /// Starting moving-to-fixed transformation (None: identity).
    initial: Option<Tform3d>,
    levels: usize,
}

/// The InitialTransformation as a fixed-to-moving map of the model's form.
fn initial_map(ty: TransformType, t: &Tform3d) -> Result<Tform3d> {
    let fits = match ty {
        TransformType::Translation => t.is_translation(),
        TransformType::Rigid => t.is_rigid(),
        TransformType::Similarity => {
            t.is_similarity() && t.matrix().fixed_view::<3, 3>(0, 0).determinant() > 0.
        }
        TransformType::Affine => true,
    };
    let class = kind_of(ty).class();
    if !fits {
        return Err(format!(
            "InitialTransformation must be a {class} transformation for transformType '{}' (its matrix must have that form)",
            ty.name()
        ));
    }
    let t = Tform3d::from_matrix(kind_of(ty), t.matrix())
        .map_err(|m| format!("InitialTransformation must be a {class} transformation ({m})"))?;
    t.inverse()
        .map_err(|_| "InitialTransformation must be invertible".to_string())
}

/// The moving-to-fixed transformation that aligns `moving` with `fixed`.
fn estimate(
    cancel: &AtomicBool,
    moving: Volume,
    fixed: Volume,
    settings: &Settings,
    progress: &mut dyn FnMut(&Progress) -> Result<()>,
) -> Result<Tform3d> {
    let cost = Cost::new(&settings.metric)?;
    let levels = settings.levels.max(1);
    let smallest = |s: [usize; 3]| s.into_iter().min().unwrap_or(0);
    let need = min_size(levels);
    if need.is_none_or(|n| smallest(moving.size) < n || smallest(fixed.size) < n) {
        let need = need.map_or("more".into(), |n| n.to_string());
        let [a, b, c] = moving.size;
        let [d, e, f] = fixed.size;
        let rgb = if moving.size[2] == 3 || fixed.size[2] == 3 {
            " (an M-by-N-by-3 array is a 3-D volume of 3 planes here: the images are 2-D grayscale images or 3-D grayscale volumes, not RGB images; convert an RGB image with rgb2gray first)"
        } else {
            ""
        };
        return Err(format!(
            "the volumes are too small for PyramidLevels = {levels}: each dimension of the moving and fixed volumes needs at least {need} voxels ({MIN_LEVEL_PIXELS} at the coarsest level, {MIN_LEVEL_PIXELS}*2^(PyramidLevels-1)); moving is {a}-by-{b}-by-{c}, fixed is {d}-by-{e}-by-{f}{rgb}. Use fewer pyramid levels"
        ));
    }
    let l = &fixed.r.limits;
    let model = Model {
        ty: settings.ty,
        c: Vector3::from_fn(|j, _| (l[j][0] + l[j][1]) / 2.),
    };
    let mut p = match &settings.initial {
        None => model.identity(),
        Some(t) => model.params(&initial_map(settings.ty, t)?),
    };
    let mut fixed_levels = vec![fixed];
    let mut moving_levels = vec![moving];
    for _ in 1..levels {
        let f = fixed_levels.last().unwrap().reduce(cancel)?;
        let m = moving_levels.last().unwrap().reduce(cancel)?;
        fixed_levels.push(f);
        moving_levels.push(m);
    }
    let mut random = Random::new(SEED);
    for stage in 1..=levels {
        let level = Level::new(
            fixed_levels.pop().expect("one volume per level"),
            &moving_levels.pop().expect("one volume per level"),
            &cost,
            stage,
            cancel,
        )?;
        let size = level.fixed.size;
        let mut report = |iteration: usize,
                          value: f64,
                          gradient: f64,
                          step: f64,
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
                stop,
            })
        };
        let overlap = |iteration: usize| {
            format!(
                "no fixed voxel maps inside the moving volume at pyramid level {stage} of {levels}, iteration {iteration}; the volumes do not overlap at the current transformation (give a closer 'InitialTransformation', or a smaller MaximumStepLength or InitialRadius)"
            )
        };
        match &settings.optimizer {
            rc::Optimizer::RegularStepGradientDescent(o) => regular_step(
                cancel,
                o,
                &cost,
                &level,
                &model,
                &mut p,
                &mut report,
                &overlap,
            )?,
            rc::Optimizer::OnePlusOneEvolutionary(o) => one_plus_one(
                cancel,
                o,
                &cost,
                &level,
                &model,
                &mut p,
                &mut random,
                &mut report,
                &overlap,
            )?,
        }
    }
    model.tform(&p)
}

// ------------------------------------------------------------------ builtins

fn imref3_of(e: &Engine, v: &Value) -> Option<Imref3d> {
    match geo_of(e, v)?.as_ref() {
        Geo::Imref3d(r) => Some(r.clone()),
        _ => None,
    }
}

/// A plain (non-object) array with a third dimension.
fn is_volume(e: &Engine, v: &Value) -> bool {
    geo_of(e, v).is_none() && v.dims().len() > 2
}

/// Whether imregtform/imregister get volumes: an imref3d second argument,
/// or (without imref2d referencing) a moving or fixed array with a third
/// dimension; the 3-D path then reports a dimensionality mismatch.
pub(super) fn is_volume_call(e: &Engine, args: &[Value]) -> bool {
    match args.get(1) {
        Some(v) if imref3_of(e, v).is_some() => true,
        Some(v) if geo_of(e, v).is_some() => false,
        _ => args.iter().take(2).any(|v| is_volume(e, v)),
    }
}

/// A 2-D or 3-D grayscale array of a class the reference page lists.
fn grayscale(e: &Engine, who: &str, what: &str, v: &Value) -> Result<Img> {
    if geo_of(e, v).is_some()
        || (e.obj_live()
            && crate::engine::image_basic::registration_config::reg_config_value(e, v).is_some())
    {
        return Err(format!(
            "{who}: {what} must be an image or volume, not a {} object. {}",
            class_name(e, v),
            usage(who)
        ));
    }
    let dims = v.dims().len();
    if dims > 3 {
        return Err(format!(
            "{who}: {what} must be a 2-D grayscale image or a 3-D grayscale volume, not a {dims}-D array"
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
    if img.h == 0 || img.w == 0 || img.c == 0 {
        return Err(format!("{who}: {what} must not be empty"));
    }
    Ok(img)
}

fn volume<'a>(img: &'a Img, r: &Imref3d) -> Volume<'a> {
    Volume {
        size: [img.h, img.w, img.c],
        data: Cow::Borrowed(&img.data),
        r: r.clone(),
    }
}

fn shape(img: &Img) -> String {
    if img.c == 1 {
        format!("a 2-D {}-by-{} image", img.h, img.w)
    } else {
        format!("a 3-D {}-by-{}-by-{} volume", img.h, img.w, img.c)
    }
}

fn referencing(
    e: &Engine,
    who: &str,
    what: &str,
    v: &Value,
    img: &Img,
    name: &str,
) -> Result<Imref3d> {
    let r = imref3_of(e, v).ok_or_else(|| {
        format!(
            "{who}: {what} must be an imref3d object for 3-D volumes, not a {}. {}",
            class_name(e, v),
            usage(who)
        )
    })?;
    if r.size != [img.h as f64, img.w as f64, img.c as f64] {
        return Err(format!(
            "{who}: {what}.ImageSize [{} {} {}] must match the size of {name} ({}-by-{}-by-{})",
            r.size[0], r.size[1], r.size[2], img.h, img.w, img.c
        ));
    }
    Ok(r)
}

struct Inputs {
    moving: Img,
    rm: Imref3d,
    fixed: Img,
    rf: Imref3d,
    settings: Settings,
    display: bool,
}

fn inputs(e: &Engine, who: &str, args: &[Value]) -> Result<Inputs> {
    let referenced = args.get(1).is_some_and(|v| imref3_of(e, v).is_some());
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
        if moving.c == 1 || fixed.c == 1 {
            return Err(format!(
                "{who}: fixed must have the same dimensionality as moving (both 2-D grayscale images or both 3-D grayscale volumes); moving is {}, fixed is {}",
                shape(&moving),
                shape(&fixed)
            ));
        }
        let size = |i: &Img| [i.h as f64, i.w as f64, i.c as f64];
        let (rm, rf) = (Imref3d::new(size(&moving)), Imref3d::new(size(&fixed)));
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
                let t = match geo_of(e, value).as_deref() {
                    Some(Geo::Tform(Tform::ThreeD(t))) => t.clone(),
                    _ => {
                        return Err(format!(
                            "{who}: InitialTransformation of a 3-D registration must be a 3-D geometric transformation object (transltform3d, rigidtform3d, simtform3d, affinetform3d, rigid3d or affine3d), not a {}",
                            class_name(e, value)
                        ));
                    }
                };
                settings.initial = Some(t);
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

/// One DisplayOptimization line (the 2-D format).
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

/// `imregtform(...)` and `imregister(...)` on volumes.
pub(super) fn builtin(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let register = name == "imregister";
    let inputs = inputs(e, name, args)?;
    let (mpx, fpx) = (inputs.moving.data.len(), inputs.fixed.data.len());
    let mattes = match inputs.settings.metric {
        rc::Metric::MattesMutualInformation(m) => {
            let bins = m.number_of_histogram_bins.clamp(0., MAX_BINS as f64) as usize;
            fpx.saturating_mul(2).saturating_add(bins * bins)
        }
        rc::Metric::MeanSquares => 0,
    };
    // The moving volume with its three gradients, both pyramids (a seventh
    // more) and the Mattes buffers.
    e.preflight_elements(
        mpx.saturating_mul(5)
            .saturating_add(fpx / 4)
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
                    "Pyramid level {} of {} ({}-by-{}-by-{} fixed volume):",
                    p.level, p.levels, p.size[0], p.size[1], p.size[2]
                ),
            )?;
        }
        e.emit(out, display_line(p))
    };
    let tform = estimate(
        &cancel,
        volume(&inputs.moving, &inputs.rm),
        volume(&inputs.fixed, &inputs.rf),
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
        return Ok(vec![new_object(e, Geo::Tform(Tform::ThreeD(tform)))?]);
    }
    let rf = inputs.rf;
    let [rows, cols, planes] = rf.size.map(|v| v as usize);
    e.preflight_elements(rows * cols * planes)?;
    let m = &inputs.moving;
    let data = super::warp3d::warp(
        &cancel,
        &m.data,
        [m.h, m.w, m.c],
        &[0.],
        Interp::Linear,
        false,
        &inputs.rm,
        &tform,
        &rf,
    )
    .map_err(|msg| msg.replacen("imwarp", name, 1))?;
    let image = Img {
        h: rows,
        w: cols,
        c: planes,
        kind: inputs.moving.kind,
        data,
    };
    let mut outputs = vec![image_basic::to_value(e, image)?];
    if nargout > 1 {
        outputs.push(new_object(e, Geo::Imref3d(rf))?);
    }
    Ok(outputs)
}
