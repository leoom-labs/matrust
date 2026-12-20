//! Control-point fits (IPT stage 2, piece 25a): fitgeotform2d, fitgeotrans
//! and cp2tform, with nonlinear types delegated to nonlinear.rs. Behaviour follows the
//! public MathWorks reference pages; numerical oracles are independent NumPy
//! least squares and the GNU Octave image package (tool/refs/image/
//! registration_fit.py). No MathWorks code.
//!
//! Every fit maps moving points onto fixed points (forward least squares).
//! Points are first normalized per set (centroid to the origin, mean distance
//! sqrt(2): Hartley's normalization), which leaves the affine and similarity
//! least-squares optima unchanged and defines the projective (DLT) one.
//! - rigid: closed-form 2-D Procrustes (Kabsch, rotation only), on centered
//!   unnormalized points.
//! - nonreflective similarity: linear least squares in (a, b, tx, ty) with
//!   the 2-by-2 part [a -b; b a].
//! - similarity with reflection: the nonreflective fit of the points and of
//!   the points mirrored in x, whichever leaves the smaller residual (ties keep
//!   no reflection).
//! - affine: linear least squares of [u v 1] against x and y.
//! - projective: homogeneous DLT (right singular vector of the smallest
//!   singular value of the 2M-by-9 system), scaled so A(3,3) = 1.
use super::{Engine, Execution, Geo, Kind, Mat3, Tform, Value, correlate, maketform, new_object};
use crate::{Array, Matrix, Result};
use nalgebra::{DMatrix, DVector};

/// Relative singular-value floor below which a point set counts as degenerate.
const RANK_TOL: f64 = 1e3 * f64::EPSILON;
/// Point pairs accepted per call (keeps the 2M-by-9 systems bounded).
const MAX_POINTS: usize = 1 << 20;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "fitgeotform2d" | "fitgeotrans" | "cp2tform")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Model {
    Rigid,
    NonreflectiveSimilarity,
    Similarity,
    Affine,
    Projective,
}

impl Model {
    fn min_points(self) -> usize {
        match self {
            Model::Rigid | Model::NonreflectiveSimilarity => 2,
            Model::Similarity | Model::Affine => 3,
            Model::Projective => 4,
        }
    }
}

/// Type names each function documents, with the model they select; `None`
/// routes to the nonlinear types of piece 25b.
fn types(who: &str) -> &'static [(&'static str, Option<Model>)] {
    match who {
        "fitgeotform2d" => &[
            ("rigid", Some(Model::Rigid)),
            ("similarity", Some(Model::NonreflectiveSimilarity)),
            ("affine", Some(Model::Affine)),
            ("projective", Some(Model::Projective)),
            ("polynomial", None),
            ("pwl", None),
            ("lwm", None),
        ],
        "fitgeotrans" => &[
            (
                "nonreflectivesimilarity",
                Some(Model::NonreflectiveSimilarity),
            ),
            ("similarity", Some(Model::Similarity)),
            ("affine", Some(Model::Affine)),
            ("projective", Some(Model::Projective)),
            ("polynomial", None),
            ("pwl", None),
            ("lwm", None),
        ],
        _ => &[
            (
                "nonreflective similarity",
                Some(Model::NonreflectiveSimilarity),
            ),
            // The older documented name of 'nonreflective similarity'.
            ("linear conformal", Some(Model::NonreflectiveSimilarity)),
            ("similarity", Some(Model::Similarity)),
            ("affine", Some(Model::Affine)),
            ("projective", Some(Model::Projective)),
            ("polynomial", None),
            ("piecewise linear", None),
            ("lwm", None),
        ],
    }
}

fn model(e: &Engine, who: &str, v: &Value) -> Result<(Option<Model>, &'static str)> {
    let list = types(who);
    let names = list.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ");
    let unknown = || format!("{who}: transformation type must be one of: {names}");
    let text = super::text_arg(e, v)
        .ok_or_else(unknown)?
        .to_ascii_lowercase();
    // Case-insensitive, with unambiguous leading abbreviations.
    let hit = list
        .iter()
        .find(|(n, _)| *n == text)
        .or_else(|| {
            let mut m = list
                .iter()
                .filter(|(n, _)| !text.is_empty() && n.starts_with(&text));
            match (m.next(), m.next()) {
                (Some(h), None) => Some(h),
                _ => None,
            }
        })
        .ok_or_else(unknown)?;
    Ok((hit.1, hit.0))
}

/// An M-by-2 real finite point list as (x, y) pairs.
pub(super) fn points(e: &Engine, who: &str, what: &str, v: &Value) -> Result<Vec<[f64; 2]>> {
    if super::geo_of(e, v).is_some() || matches!(v, Value::Text(_) | Value::QuotedString(_)) {
        return Err(format!("{who}: {what} must be an M-by-2 numeric matrix"));
    }
    let (rows, cols, data) = super::numbers(e, who, what, v)?;
    if cols != 2 && !(rows == 0 && cols == 0) {
        return Err(format!("{who}: {what} must be an M-by-2 numeric matrix"));
    }
    if rows > MAX_POINTS {
        return Err(format!(
            "{who}: at most {MAX_POINTS} point pairs are supported"
        ));
    }
    if data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{who}: {what} must be finite"));
    }
    Ok((0..rows).map(|i| [data[i], data[rows + i]]).collect())
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    super::max_outputs(nargout, if name == "cp2tform" { 5 } else { 1 })?;
    // cp2tform(cpstruct, type) decodes the pairs as cpstruct2pairs does.
    let cpstruct =
        name == "cp2tform" && matches!(args.first(), Some(Value::Container(Array::Struct(_))));
    let (moving, fixed, rest, pair_values) = if cpstruct {
        let pairs = correlate::call(e, "cpstruct2pairs", &args[..1], 2)?;
        let m = points(e, name, "input points", &pairs[0])?;
        let f = points(e, name, "base points", &pairs[1])?;
        (m, f, &args[1..], pairs)
    } else {
        if args.len() < 3 {
            return Err(match name {
                "cp2tform" => "cp2tform: expected cp2tform(movingPoints, fixedPoints, type) or cp2tform(cpstruct, type)".into(),
                _ => format!("{name}: expected {name}(movingPoints, fixedPoints, type)"),
            });
        }
        let m = points(e, name, "movingPoints", &args[0])?;
        let f = points(e, name, "fixedPoints", &args[1])?;
        (m, f, &args[2..], args[..2].to_vec())
    };
    let Some(kind) = rest.first() else {
        return Err(format!("{name}: expected a transformation type"));
    };
    let (model, type_name) = model(e, name, kind)?;
    if model.is_none() {
        let kind = match type_name {
            "polynomial" => Kind::Polynomial,
            "lwm" => Kind::Lwm,
            _ => Kind::Pwl,
        };
        if rest.len() > 2 {
            return Err(format!("{name}: too many input arguments"));
        }
        if nargout > 3 && (name != "cp2tform" || kind != Kind::Pwl) {
            return Err("Too many output arguments.".into());
        }
        let (t, used) = super::nonlinear::fitted(e, name, kind, &moving, &fixed, rest.get(1))?;
        let t = if name == "cp2tform" {
            super::nonlinear::legacy(e, t, out)?
        } else {
            new_object(e, Geo::Tform(t))?
        };
        let mut values = vec![t];
        if name == "cp2tform" {
            let bad: Vec<usize> = (0..moving.len()).filter(|i| !used.contains(i)).collect();
            for ids in [&used, &bad] {
                for points in [&moving, &fixed] {
                    values.push(Value::Matrix(Matrix::from_column_vec(
                        ids.len(),
                        2,
                        (0..2)
                            .flat_map(|k| ids.iter().map(move |&i| points[i][k]))
                            .collect(),
                    )?));
                }
            }
        }
        return Ok(values);
    }
    let model = model.expect("nonlinear returned above");
    super::max_outputs(nargout, if name == "cp2tform" { 3 } else { 1 })?;
    if rest.len() > 1 {
        return Err(format!(
            "{name}: too many input arguments for the '{type_name}' transformation type"
        ));
    }
    if moving.len() != fixed.len() {
        return Err(format!(
            "{name}: movingPoints and fixedPoints must have the same number of points"
        ));
    }
    let need = model.min_points();
    if moving.len() < need {
        return Err(format!(
            "{name}: at least {need} point pairs are needed for the '{type_name}' transformation type"
        ));
    }
    let a = fit(e, model, &moving, &fixed).map_err(|err| match err {
        Fault::Degenerate => format!(
            "{name}: at least {need} non-collinear points needed to infer the '{type_name}' transformation (degenerate or collinear point set)"
        ),
        Fault::Engine(s) => s,
    })?;
    e.check_cancel()?;
    let tform = match name {
        "fitgeotform2d" => new_object(e, Geo::Tform(object(name, model, &a)?))?,
        "fitgeotrans" => {
            let kind = if model == Model::Projective {
                Kind::Projective2d
            } else {
                Kind::Affine2d
            };
            let t = Tform::from_premultiply(kind, a, name).map_err(|_| degenerate_out(name))?;
            new_object(e, Geo::Tform(t))?
        }
        _ => {
            // Legacy TFORM struct: maketform's postmultiply T = A.'.
            let t = super::tform::transpose3(&a);
            let data = (0..3)
                .flat_map(|c| (0..3).map(move |r| t[r][c] + 0.))
                .collect();
            let kind = if model == Model::Projective {
                "projective"
            } else {
                "affine"
            };
            maketform::call(
                e,
                "maketform",
                &[
                    Value::Text(kind.into()),
                    Value::Matrix(Matrix::from_column_vec(3, 3, data)?),
                ],
                1,
                out,
            )
            .map_err(|_| degenerate_out(name))?
            .swap_remove(0)
        }
    };
    let mut values = vec![tform];
    if name == "cp2tform" {
        values.extend(pair_values);
    }
    Ok(values)
}

fn degenerate_out(name: &str) -> String {
    format!("{name}: the fitted transformation is singular (degenerate fixed points)")
}

/// The fitgeotform2d object of `model` with premultiply matrix `a`.
fn object(who: &str, model: Model, a: &Mat3) -> Result<Tform> {
    let t = [a[0][2], a[1][2]];
    let r = |c: f64, s: f64| [[c, -s], [s, c]];
    match model {
        Model::Rigid => Tform::rigid_from_rotation(r(a[0][0], a[1][0]), t),
        Model::NonreflectiveSimilarity => {
            let scale = a[0][0].hypot(a[1][0]);
            if scale.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || !scale.is_finite() {
                return Err(degenerate_out(who));
            }
            Tform::similarity_from_rotation(scale, r(a[0][0] / scale, a[1][0] / scale), t)
        }
        Model::Affine => Tform::affine(*a).map_err(|_| degenerate_out(who)),
        _ => Tform::from_premultiply(Kind::Proj, *a, who).map_err(|_| degenerate_out(who)),
    }
}

enum Fault {
    Degenerate,
    Engine(String),
}
impl From<String> for Fault {
    fn from(s: String) -> Self {
        Fault::Engine(s)
    }
}

/// Hartley normalization of one point set: `n = s * (p - c)`.
struct Norm {
    c: [f64; 2],
    s: f64,
}
impl Norm {
    fn new(p: &[[f64; 2]]) -> std::result::Result<Self, Fault> {
        let m = p.len() as f64;
        let c = [
            p.iter().map(|q| q[0]).sum::<f64>() / m,
            p.iter().map(|q| q[1]).sum::<f64>() / m,
        ];
        let d = p
            .iter()
            .map(|q| (q[0] - c[0]).hypot(q[1] - c[1]))
            .sum::<f64>()
            / m;
        if d.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
            || !d.is_finite()
            || !c.iter().all(|v| v.is_finite())
        {
            return Err(Fault::Degenerate);
        }
        let s = std::f64::consts::SQRT_2 / d;
        if !(s.is_finite() && s > 0.) {
            return Err(Fault::Degenerate);
        }
        Ok(Norm { c, s })
    }
    fn apply(&self, p: &[[f64; 2]]) -> Vec<[f64; 2]> {
        p.iter()
            .map(|q| [self.s * (q[0] - self.c[0]), self.s * (q[1] - self.c[1])])
            .collect()
    }
    /// Homogeneous premultiply matrix of the normalization.
    fn matrix(&self) -> DMatrix<f64> {
        let s = self.s;
        DMatrix::from_row_slice(
            3,
            3,
            &[s, 0., -s * self.c[0], 0., s, -s * self.c[1], 0., 0., 1.],
        )
    }
    fn inverse(&self) -> DMatrix<f64> {
        let s = 1. / self.s;
        DMatrix::from_row_slice(3, 3, &[s, 0., self.c[0], 0., s, self.c[1], 0., 0., 1.])
    }
}

/// Least squares `a x = b` by SVD, refusing rank-deficient systems.
fn lstsq(a: DMatrix<f64>, b: DVector<f64>) -> std::result::Result<DVector<f64>, Fault> {
    let svd = a.svd(true, true);
    let max = svd.singular_values.max();
    let min = svd.singular_values.min();
    if max.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || min <= max * RANK_TOL {
        return Err(Fault::Degenerate);
    }
    svd.solve(&b, 0.).map_err(|s| Fault::Engine(s.into()))
}

/// The premultiply matrix of a fit in normalized coordinates, mapped back:
/// `A = Nx^-1 * An * Nu`.
fn denormalize(an: DMatrix<f64>, nu: &Norm, nx: &Norm) -> Mat3 {
    let a = nx.inverse() * an * nu.matrix();
    let w = a[(2, 2)];
    let w = if w.is_finite() && w.abs() > a.amax() * RANK_TOL {
        w
    } else {
        1.
    };
    std::array::from_fn(|r| std::array::from_fn(|c| a[(r, c)] / w))
}

fn similarity_normalized(
    e: &Engine,
    u: &[[f64; 2]],
    x: &[[f64; 2]],
) -> std::result::Result<(DMatrix<f64>, f64), Fault> {
    let m = u.len();
    e.check_cancel()?;
    let mut a = DMatrix::zeros(2 * m, 4);
    let mut b = DVector::zeros(2 * m);
    for (i, (p, q)) in u.iter().zip(x).enumerate() {
        a[(2 * i, 0)] = p[0];
        a[(2 * i, 1)] = -p[1];
        a[(2 * i, 2)] = 1.;
        a[(2 * i + 1, 0)] = p[1];
        a[(2 * i + 1, 1)] = p[0];
        a[(2 * i + 1, 3)] = 1.;
        b[2 * i] = q[0];
        b[2 * i + 1] = q[1];
    }
    let h = lstsq(a.clone(), b.clone())?;
    let residual = (a * &h - b).norm_squared();
    let an = DMatrix::from_row_slice(3, 3, &[h[0], -h[1], h[2], h[1], h[0], h[3], 0., 0., 1.]);
    Ok((an, residual))
}

fn fit(
    e: &Engine,
    model: Model,
    u: &[[f64; 2]],
    x: &[[f64; 2]],
) -> std::result::Result<Mat3, Fault> {
    let nu = Norm::new(u)?;
    let nx = Norm::new(x)?;
    let (un, xn) = (nu.apply(u), nx.apply(x));
    let m = u.len();
    match model {
        Model::Rigid => {
            // Maximize sum x' R u over rotations: the angle of
            // (sum u.x, sum u cross x) on centered points.
            let (mut dot, mut cross) = (0., 0.);
            for (p, q) in u.iter().zip(x) {
                let (pu, pv) = (p[0] - nu.c[0], p[1] - nu.c[1]);
                let (qx, qy) = (q[0] - nx.c[0], q[1] - nx.c[1]);
                dot += pu * qx + pv * qy;
                cross += pu * qy - pv * qx;
            }
            let h = f64::hypot(dot, cross);
            if h.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || !h.is_finite() {
                return Err(Fault::Degenerate);
            }
            let (c, s) = (dot / h, cross / h);
            let t = [
                nx.c[0] - (c * nu.c[0] - s * nu.c[1]),
                nx.c[1] - (s * nu.c[0] + c * nu.c[1]),
            ];
            Ok([[c, -s, t[0]], [s, c, t[1]], [0., 0., 1.]])
        }
        Model::NonreflectiveSimilarity => {
            Ok(denormalize(similarity_normalized(e, &un, &xn)?.0, &nu, &nx))
        }
        Model::Similarity => {
            let (plain, r0) = similarity_normalized(e, &un, &xn)?;
            let mirrored: Vec<[f64; 2]> = un.iter().map(|p| [-p[0], p[1]]).collect();
            let (refl, r1) = similarity_normalized(e, &mirrored, &xn)?;
            let an = if r1 < r0 {
                // x = An * diag(-1, 1, 1) * u.
                refl * DMatrix::from_diagonal(&DVector::from_row_slice(&[-1., 1., 1.]))
            } else {
                plain
            };
            Ok(denormalize(an, &nu, &nx))
        }
        Model::Affine => {
            e.check_cancel()?;
            // Both point sets must span the plane, not only the moving one.
            let fixed = DMatrix::from_fn(m, 3, |i, c| if c < 2 { xn[i][c] } else { 1. });
            let sv = fixed.singular_values();
            if sv.max().partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
                || sv.min() <= sv.max() * RANK_TOL
            {
                return Err(Fault::Degenerate);
            }
            let a = DMatrix::from_fn(m, 3, |i, c| if c < 2 { un[i][c] } else { 1. });
            let bx = DVector::from_fn(m, |i, _| xn[i][0]);
            let by = DVector::from_fn(m, |i, _| xn[i][1]);
            let hx = lstsq(a.clone(), bx)?;
            let hy = lstsq(a, by)?;
            let an = DMatrix::from_row_slice(
                3,
                3,
                &[hx[0], hx[1], hx[2], hy[0], hy[1], hy[2], 0., 0., 1.],
            );
            Ok(denormalize(an, &nu, &nx))
        }
        Model::Projective => {
            e.check_cancel()?;
            // At least 9 rows so the SVD keeps all nine right singular vectors.
            let rows = (2 * m).max(9);
            let mut a = DMatrix::zeros(rows, 9);
            for (i, (p, q)) in un.iter().zip(&xn).enumerate() {
                for (row, off, z) in [(2 * i, 0, q[0]), (2 * i + 1, 3, q[1])] {
                    a[(row, off)] = p[0];
                    a[(row, off + 1)] = p[1];
                    a[(row, off + 2)] = 1.;
                    a[(row, 6)] = -p[0] * z;
                    a[(row, 7)] = -p[1] * z;
                    a[(row, 8)] = -z;
                }
            }
            e.check_cancel()?;
            let svd = a.svd(false, true);
            let vt = svd.v_t.ok_or(Fault::Degenerate)?;
            let mut order: Vec<usize> = (0..svd.singular_values.len()).collect();
            order.sort_by(|&i, &j| svd.singular_values[j].total_cmp(&svd.singular_values[i]));
            let sv = |k: usize| svd.singular_values[order[k]];
            // A unique null direction: the second-smallest singular value
            // must stay clear of zero (no three collinear among four points).
            if sv(0).partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
                || sv(7) <= sv(0) * RANK_TOL
            {
                return Err(Fault::Degenerate);
            }
            let k = order[8];
            let an = DMatrix::from_fn(3, 3, |r, c| vt[(k, 3 * r + c)]);
            let a = denormalize(an, &nu, &nx);
            if !a.iter().flatten().all(|v| v.is_finite()) {
                return Err(Fault::Degenerate);
            }
            Ok(a)
        }
    }
}
