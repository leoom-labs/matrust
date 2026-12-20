//! Nonlinear inverse-only 2-D transforms. Behaviour: public MathWorks docs;
//! independent numerical oracles: tool/refs/image/registration_nonlinear.py.
//! No MathWorks source. Fits use normalized monomials and SVD, never normal
//! equations. Immutable model data is shared by Tform through Arc.
use super::{Engine, Execution, Geo, Kind, Lu2, Tform, Value, fit, maketform, new_object};
use crate::{Array, FunctionHandle, Matrix, Result};
use nalgebra::DMatrix;
use std::sync::Arc;

pub(super) const INVERSE_CALLBACK: &str = "matrustNonlinearInverse";
const MAX_POINTS: usize = 4096;
const MAX_FIT_WORK: usize = 16_000_000;
const POWERS: [(i32, i32); 15] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (1, 1),
    (2, 0),
    (0, 2),
    (2, 1),
    (1, 2),
    (3, 0),
    (0, 3),
    (3, 1),
    (2, 2),
    (1, 3),
    (4, 0),
    (0, 4),
];
fn terms(degree: usize) -> usize {
    (degree + 1) * (degree + 2) / 2
}
fn basis(p: [f64; 2], n: usize) -> [f64; 15] {
    let [x, y] = p;
    let (xx, yy) = (x * x, y * y);
    let mut b = [0.; 15];
    b[..6].copy_from_slice(&[1., x, y, x * y, xx, yy]);
    if n > 6 {
        b[6..10].copy_from_slice(&[xx * y, x * yy, xx * x, yy * y]);
    }
    if n > 10 {
        b[10..].copy_from_slice(&[xx * x * y, xx * yy, x * yy * y, xx * xx, yy * yy]);
    }
    b
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct Polynomial {
    degree: usize,
    center: [f64; 2],
    scale: [f64; 2],
    // Normalized coefficients for stable evaluation; raw coefficients for A/B.
    coefficients: Vec<[f64; 2]>,
    raw: Vec<[f64; 2]>,
}
impl Polynomial {
    fn at(&self, p: [f64; 2]) -> [f64; 2] {
        let b = basis(
            [
                (p[0] - self.center[0]) / self.scale[0],
                (p[1] - self.center[1]) / self.scale[1],
            ],
            self.coefficients.len(),
        );
        std::array::from_fn(|k| self.coefficients.iter().zip(b).map(|(a, b)| a[k] * b).sum())
    }
}
fn choose(n: i32, k: i32) -> f64 {
    (0..k).fold(1., |v, i| v * (n - i) as f64 / (i + 1) as f64)
}
fn polynomial(
    e: &Engine,
    moving: &[[f64; 2]],
    fixed: &[[f64; 2]],
    degree: usize,
) -> Result<Polynomial> {
    let n = terms(degree);
    let workspace = fixed.len().saturating_mul(n + 8).saturating_mul(64);
    if workspace > super::super::limits::memory_bytes(&e.limits) {
        return Err(super::super::limits::memory_error(
            "nonlinear polynomial workspace",
            &e.limits,
        ));
    }
    if fixed.len() < n {
        return Err(format!(
            "polynomial: at least {n} point pairs are needed for degree {degree}"
        ));
    }
    e.check_cancel()?;
    let center =
        std::array::from_fn(|k| fixed.iter().map(|p| p[k] / fixed.len() as f64).sum::<f64>());
    let scale: [f64; 2] = std::array::from_fn(|k| {
        fixed
            .iter()
            .map(|p| (p[k] - center[k]).abs())
            .fold(0., f64::max)
    });
    if center.iter().chain(&scale).any(|x| !x.is_finite()) || scale.contains(&0.) {
        return Err("polynomial: degenerate control points".into());
    }
    let mut a = DMatrix::zeros(fixed.len(), n);
    for (i, p) in fixed.iter().enumerate() {
        let b = basis(
            [(p[0] - center[0]) / scale[0], (p[1] - center[1]) / scale[1]],
            n,
        );
        for j in 0..n {
            a[(i, j)] = b[j];
        }
    }
    let svd = a.svd(true, true);
    let tol = svd.singular_values.max() * 128. * f64::EPSILON;
    if svd.singular_values.min() <= tol {
        return Err("polynomial: degenerate or rank-deficient control points".into());
    }
    let b = DMatrix::from_fn(moving.len(), 2, |i, k| moving[i][k]);
    let c = svd.solve(&b, tol).map_err(|s| s.to_string())?;
    e.check_cancel()?;
    let coefficients: Vec<[f64; 2]> = (0..n).map(|i| [c[(i, 0)], c[(i, 1)]]).collect();
    let mut raw = vec![[0.; 2]; n];
    for (j, &(px, py)) in POWERS[..n].iter().enumerate() {
        for (i, &(ix, iy)) in POWERS[..n].iter().enumerate() {
            if ix <= px && iy <= py {
                let f = choose(px, ix)
                    * choose(py, iy)
                    * (-center[0]).powi(px - ix)
                    * (-center[1]).powi(py - iy)
                    / scale[0].powi(px)
                    / scale[1].powi(py);
                for k in 0..2 {
                    raw[i][k] += coefficients[j][k] * f;
                }
            }
        }
    }
    if raw.iter().flatten().any(|v| !v.is_finite()) {
        return Err("polynomial: coefficient overflow".into());
    }
    Ok(Polynomial {
        degree,
        center,
        scale,
        coefficients,
        raw,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct Triangle {
    fixed: [[f64; 2]; 3],
    moving: [[f64; 2]; 3],
    fixed_lu: Lu2,
    moving_lu: Lu2,
}
impl Triangle {
    fn new(fixed: [[f64; 2]; 3], moving: [[f64; 2]; 3]) -> Result<Self> {
        let factors = |a: &[[f64; 2]; 3]| {
            Lu2::new(&[
                [a[1][0] - a[0][0], a[2][0] - a[0][0]],
                [a[1][1] - a[0][1], a[2][1] - a[0][1]],
            ])
            .ok_or_else(|| "pwl: degenerate affine triangle".to_string())
        };
        Ok(Self {
            fixed_lu: factors(&fixed)?,
            moving_lu: factors(&moving)?,
            fixed,
            moving,
        })
    }
    fn map(&self, p: [f64; 2], inverse: bool) -> Option<[f64; 2]> {
        let (a, b) = if inverse {
            (&self.fixed, &self.moving)
        } else {
            (&self.moving, &self.fixed)
        };
        let lu = if inverse {
            &self.fixed_lu
        } else {
            &self.moving_lu
        };
        let (v, w) = lu.solve(p[0] - a[0][0], p[1] - a[0][1]);
        if v < -1e-12 || w < -1e-12 || v + w > 1. + 1e-12 {
            return None;
        }
        Some(std::array::from_fn(|k| {
            b[0][k] + v * (b[1][k] - b[0][k]) + w * (b[2][k] - b[0][k])
        }))
    }
}
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    robust::orient2d(
        robust::Coord { x: a[0], y: a[1] },
        robust::Coord { x: b[0], y: b[1] },
        robust::Coord { x: c[0], y: c[1] },
    )
}
fn pwl(e: &Engine, moving: &[[f64; 2]], fixed: &[[f64; 2]]) -> Result<(Nonlinear, Vec<usize>)> {
    if fixed.len() < 4 {
        return Err("pwl: at least 4 point pairs are needed".into());
    }
    let mut used: Vec<usize> = (0..fixed.len()).collect();
    loop {
        e.check_cancel()?;
        let pts: Vec<_> = used.iter().map(|&i| fixed[i]).collect();
        let (_, tris) = e
            .sc2_triangulate(&pts)?
            .ok_or("pwl: degenerate or collinear control points")?;
        if tris.len() < 2 {
            return Err("pwl: at least two nondegenerate triangles are needed".into());
        }
        let signs: Vec<_> = tris
            .iter()
            .map(|t| {
                let a = orient(pts[t[0]], pts[t[1]], pts[t[2]]);
                let b = orient(moving[used[t[0]]], moving[used[t[1]]], moving[used[t[2]]]);
                if a == 0. || b == 0. {
                    0.
                } else if a.is_sign_positive() == b.is_sign_positive() {
                    1.
                } else {
                    -1.
                }
            })
            .collect();
        // A global reflection is valid. Local changes in orientation are folds.
        let majority = if signs.iter().filter(|&&s| s > 0.).count()
            >= signs.iter().filter(|&&s| s < 0.).count()
        {
            1.
        } else {
            -1.
        };
        let mut bad = vec![0usize; used.len()];
        let mut edges = std::collections::BTreeMap::new();
        for (t, &sign) in tris.iter().zip(&signs) {
            for k in 0..3 {
                if sign * majority <= 0. {
                    bad[t[k]] += 1;
                }
                let mut edge = [t[k], t[(k + 1) % 3]];
                edge.sort();
                *edges.entry(edge).or_insert(0usize) += 1;
            }
        }
        if bad.iter().all(|&n| n == 0) {
            let triangles = tris
                .iter()
                .map(|t| Triangle::new(t.map(|i| pts[i]), t.map(|i| moving[used[i]])))
                .collect::<Result<Vec<_>>>()?;
            return Ok((Nonlinear::Pwl(triangles), used));
        }
        let mut hull = vec![false; used.len()];
        for (edge, n) in edges {
            if n == 1 {
                for i in edge {
                    hull[i] = true;
                }
            }
        }
        // Remove the middle (interior) vertex with most folded incident triangles.
        let candidate = (0..used.len())
            .filter(|&i| !hull[i] && bad[i] > 0)
            .max_by_key(|&i| bad[i]);
        if used.len() <= 4 || candidate.is_none() {
            return Err("pwl: degenerate fold-over triangles cannot be resolved".into());
        }
        used.remove(candidate.unwrap());
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct Local {
    center: [f64; 2],
    radius: f64,
    polynomial: Polynomial,
}
#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) enum Nonlinear {
    Polynomial(Polynomial),
    Pwl(Vec<Triangle>),
    Lwm(Vec<Local>),
}
impl Nonlinear {
    pub(super) fn kind(&self) -> Kind {
        match self {
            Self::Polynomial(_) => Kind::Polynomial,
            Self::Pwl(_) => Kind::Pwl,
            Self::Lwm(_) => Kind::Lwm,
        }
    }
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Polynomial(p) => p.raw.len() * 32 + 96,
            Self::Pwl(t) => t.len() * std::mem::size_of::<Triangle>(),
            Self::Lwm(l) => l.len() * (std::mem::size_of::<Local>() + 6 * 32),
        }
    }
    pub(super) fn properties(&self) -> &'static [&'static str] {
        match self {
            Self::Polynomial(_) => &["A", "B", "Degree", "Dimensionality"],
            _ => &["Dimensionality"],
        }
    }
    pub(super) fn property(&self, name: &str) -> Option<(usize, usize, Vec<f64>)> {
        if name == "Dimensionality" {
            return Some((1, 1, vec![2.]));
        }
        if let Self::Polynomial(p) = self {
            return match name {
                "Degree" => Some((1, 1, vec![p.degree as f64])),
                "A" | "B" => Some((
                    1,
                    p.raw.len(),
                    p.raw.iter().map(|c| c[usize::from(name == "B")]).collect(),
                )),
                _ => None,
            };
        }
        None
    }
    pub(super) fn with_property(
        &self,
        name: &str,
        rows: usize,
        cols: usize,
        v: &[f64],
    ) -> Result<Self> {
        if let Self::Polynomial(p) = self
            && matches!(name, "A" | "B")
        {
            if (rows != 1 && cols != 1)
                || v.len() != p.raw.len()
                || v.iter().any(|x| !x.is_finite())
            {
                return Err("PolynomialTransformation2D: coefficients must be finite vectors of unchanged length".into());
            }
            let mut raw = p.raw.clone();
            for (a, &b) in raw.iter_mut().zip(v) {
                a[usize::from(name == "B")] = b;
            }
            return Ok(Self::Polynomial(Polynomial {
                degree: p.degree,
                center: [0.; 2],
                scale: [1.; 2],
                coefficients: raw.clone(),
                raw,
            }));
        }
        Err(format!(
            "You cannot set the read-only or unknown property '{name}' of {}.",
            self.kind().class()
        ))
    }
    fn at(&self, p: [f64; 2]) -> [f64; 2] {
        if p.iter().any(|v| !v.is_finite()) {
            return [f64::NAN; 2];
        }
        match self {
            Self::Polynomial(poly) => poly.at(p),
            Self::Pwl(tris) => tris
                .iter()
                .find_map(|t| t.map(p, true))
                .unwrap_or([f64::NAN; 2]),
            Self::Lwm(local) => {
                let mut total = 0.;
                let mut sum = [0.; 2];
                for l in local {
                    let r = (p[0] - l.center[0]).hypot(p[1] - l.center[1]) / l.radius;
                    if r < 1. {
                        // Goshtasby (1988), compact support, zero slope at 0 and 1.
                        let w = (1. - r).powi(2) * (1. + 2. * r);
                        let q = l.polynomial.at(p);
                        total += w;
                        for k in 0..2 {
                            sum[k] += w * q[k];
                        }
                    }
                }
                if total == 0. {
                    [f64::NAN; 2]
                } else {
                    sum.map(|x| x / total)
                }
            }
        }
    }
    pub(super) fn inverse_points(
        &self,
        x: &mut [f64],
        y: &mut [f64],
        mut poll: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let cost = match self {
            Self::Polynomial(_) => 1,
            Self::Pwl(t) => t.len(),
            Self::Lwm(l) => l.len() * 6,
        }
        .max(1);
        let interval = (32768 / cost).max(1);
        for (i, (x, y)) in x.iter_mut().zip(y).enumerate() {
            if i % interval == 0 {
                poll()?;
            }
            [*x, *y] = self.at([*x, *y]);
        }
        Ok(())
    }
    // Only for approximate output bounds; never advertised as a forward method.
    fn forward_for_limits(&self, p: [f64; 2]) -> [f64; 2] {
        if let Self::Pwl(tris) = self {
            return tris
                .iter()
                .find_map(|t| t.map(p, false))
                .unwrap_or([f64::NAN; 2]);
        }
        let mut x = p;
        for _ in 0..40 {
            let q = self.at(x);
            let r = [q[0] - p[0], q[1] - p[1]];
            if r[0].hypot(r[1]) <= 1e-9 * (1. + p[0].hypot(p[1])) {
                return x;
            }
            let mut j = [[0.; 2]; 2];
            for k in 0..2 {
                let h = 1e-5 * (1. + x[k].abs());
                let mut xp = x;
                let mut xm = x;
                xp[k] += h;
                xm[k] -= h;
                let (a, b) = (self.at(xp), self.at(xm));
                for i in 0..2 {
                    j[i][k] = (a[i] - b[i]) / (2. * h);
                }
            }
            let Some(lu) = Lu2::new(&j) else {
                break;
            };
            let (dx, dy) = lu.solve(r[0], r[1]);
            x[0] -= dx;
            x[1] -= dy;
        }
        [f64::NAN; 2]
    }
    pub(super) fn output_limits(&self, xl: [f64; 2], yl: [f64; 2]) -> ([f64; 2], [f64; 2]) {
        self.output_limits_checked(xl, yl, || Ok(()))
            .unwrap_or(([f64::NAN; 2], [f64::NAN; 2]))
    }
    pub(super) fn output_limits_checked(
        &self,
        xl: [f64; 2],
        yl: [f64; 2],
        mut poll: impl FnMut() -> Result<()>,
    ) -> Result<([f64; 2], [f64; 2])> {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for j in 0..=16 {
            for i in 0..=16 {
                poll()?;
                let q = self.forward_for_limits([
                    xl[0] + (xl[1] - xl[0]) * i as f64 / 16.,
                    yl[0] + (yl[1] - yl[0]) * j as f64 / 16.,
                ]);
                if q.iter().all(|v| v.is_finite()) {
                    for k in 0..2 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
            }
        }
        Ok(([lo[0], hi[0]], [lo[1], hi[1]]))
    }
}

fn parameter(e: &Engine, who: &str, v: &Value, min: usize, max: usize) -> Result<usize> {
    let n = super::numbers(e, who, "parameter", v)?;
    let x = super::scalar(who, "parameter", &n)?;
    if !x.is_finite() || x.fract() != 0. || x < min as f64 || x > max as f64 {
        return Err(format!(
            "{who}: parameter must be an integer in {min}..={max}"
        ));
    }
    Ok(x as usize)
}
fn validate(moving: &[[f64; 2]], fixed: &[[f64; 2]]) -> Result<()> {
    if moving.len() != fixed.len() {
        return Err(
            "nonlinear transform: movingPoints and fixedPoints must have the same number of points"
                .into(),
        );
    }
    if moving.len() > MAX_POINTS {
        return Err(format!(
            "nonlinear transform: at most {MAX_POINTS} point pairs are supported"
        ));
    }
    let mut sorted = fixed.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    if sorted.windows(2).any(|w| w[0] == w[1]) {
        return Err("nonlinear transform: fixed control points must be unique".into());
    }
    Ok(())
}
pub(super) fn fitted(
    e: &Engine,
    who: &str,
    kind: Kind,
    moving: &[[f64; 2]],
    fixed: &[[f64; 2]],
    param: Option<&Value>,
) -> Result<(Tform, Vec<usize>)> {
    validate(moving, fixed)?;
    let result = match kind {
        Kind::Polynomial => {
            let degree = match param {
                Some(v) => parameter(e, who, v, 2, 4)?,
                None if who == "cp2tform" => 3,
                _ => return Err(format!("{who}: polynomial requires degree (2, 3 or 4)")),
            };
            Nonlinear::Polynomial(polynomial(e, moving, fixed, degree)?)
        }
        Kind::Pwl => {
            if param.is_some() {
                return Err(format!("{who}: too many input arguments for pwl"));
            }
            let (n, used) = pwl(e, moving, fixed)?;
            return Ok((Tform::Nonlinear(Arc::new(n)), used));
        }
        Kind::Lwm => {
            let n = match param {
                Some(v) => parameter(e, who, v, 6, MAX_POINTS)?,
                None if who == "cp2tform" => 12,
                _ => return Err(format!("{who}: lwm requires n")),
            };
            if n > fixed.len() {
                return Err(format!(
                    "{who}: n must not exceed the number of control points"
                ));
            }
            if fixed.len().saturating_mul(n).saturating_mul(36) > MAX_FIT_WORK {
                return Err(format!(
                    "{who}: local polynomial workspace/work limit exceeded"
                ));
            }
            let mut local = Vec::with_capacity(fixed.len());
            for &p in fixed {
                e.check_cancel()?;
                let mut order: Vec<_> = (0..fixed.len()).collect();
                let dist = |i: usize| (fixed[i][0] - p[0]).hypot(fixed[i][1] - p[1]);
                order.sort_by(|&i, &j| dist(i).total_cmp(&dist(j)).then(i.cmp(&j)));
                let radius = dist(order[n - 1]);
                let f: Vec<_> = order[..n].iter().map(|&i| fixed[i]).collect();
                let m: Vec<_> = order[..n].iter().map(|&i| moving[i]).collect();
                local.push(Local {
                    center: p,
                    radius,
                    polynomial: polynomial(e, &m, &f, 2)?,
                });
            }
            Nonlinear::Lwm(local)
        }
        _ => unreachable!("nonlinear kind"),
    };
    Ok((
        Tform::Nonlinear(Arc::new(result)),
        (0..fixed.len()).collect(),
    ))
}
pub(super) fn construct(e: &Engine, kind: Kind, args: &[Value]) -> Result<Tform> {
    let who = kind.class();
    if kind == Kind::Polynomial
        && let [a, b] = args
    {
        let a = super::numbers(e, who, "A", a)?;
        let b = super::numbers(e, who, "B", b)?;
        let valid = |a: &(usize, usize, Vec<f64>)| {
            (a.0 == 1 || a.1 == 1) && a.2.iter().all(|v| v.is_finite())
        };
        let degree = match a.2.len() {
            6 => 2,
            10 => 3,
            15 => 4,
            _ => 0,
        };
        if !valid(&a) || !valid(&b) || degree == 0 || a.2.len() != b.2.len() {
            return Err(format!(
                "{who}: A and B must be finite vectors of equal length 6, 10 or 15"
            ));
        }
        let raw: Vec<_> = a.2.iter().zip(&b.2).map(|(&a, &b)| [a, b]).collect();
        return Ok(Tform::Nonlinear(Arc::new(Nonlinear::Polynomial(
            Polynomial {
                degree,
                center: [0.; 2],
                scale: [1.; 2],
                coefficients: raw.clone(),
                raw,
            },
        ))));
    }
    let (m, f, param) = match args {
        [m, f] if kind == Kind::Pwl => (m, f, None),
        [m, f, p] if kind != Kind::Pwl => (m, f, Some(p)),
        _ => {
            return Err(format!(
                "{who}: expected movingPoints, fixedPoints{}",
                if kind == Kind::Pwl {
                    ""
                } else {
                    ", degree or n"
                }
            ));
        }
    };
    let m = fit::points(e, who, "movingPoints", m)?;
    let f = fit::points(e, who, "fixedPoints", f)?;
    fitted(e, who, kind, &m, &f, param).map(|(t, _)| t)
}
pub(super) fn legacy(e: &mut Engine, t: Tform, out: &mut Execution) -> Result<Value> {
    let data = if let Tform::Nonlinear(n) = &t
        && let Nonlinear::Polynomial(p) = n.as_ref()
        && (0..2).all(|k| p.center[k].abs() <= 1000. * p.scale[k])
    {
        Value::Matrix(Matrix::from_column_vec(
            p.raw.len(),
            2,
            (0..2)
                .flat_map(|k| p.raw.iter().map(move |a| a[k]))
                .collect(),
        )?)
    } else {
        new_object(e, Geo::Tform(t))?
    };
    let a = [
        Value::Text("custom".into()),
        Value::Matrix(Matrix::scalar(2.)),
        Value::Matrix(Matrix::scalar(2.)),
        Value::Matrix(Matrix::filled(0, 0, 0.)?),
        Value::Container(Array::Handle(FunctionHandle::named(INVERSE_CALLBACK))),
        data,
    ];
    Ok(maketform::call(e, "maketform", &a, 1, out)?.swap_remove(0))
}
pub(super) fn callback(e: &mut Engine, args: &[Value]) -> Result<Vec<Value>> {
    let [points, t] = args else {
        return Err("nonlinear inverse: expected points and TFORM".into());
    };
    let s = maketform::tstruct(t)?;
    let data = s
        .get(
            s.field_index("tdata")
                .ok_or("nonlinear inverse: missing tdata")?,
            0,
        )?
        .as_ref();
    let t = if let Some(t) = super::tform_of(e, &Value::Container(data.clone())) {
        t
    } else {
        let Array::Numeric(m) = data else {
            return Err("nonlinear inverse: invalid tdata".into());
        };
        if m.cols() != 2 {
            return Err("nonlinear inverse: invalid polynomial tdata".into());
        }
        let n = m.rows();
        construct(
            e,
            Kind::Polynomial,
            &[
                Value::Matrix(Matrix::from_column_slice(1, n, &m.data()[..n])?),
                Value::Matrix(Matrix::from_column_slice(1, n, &m.data()[n..])?),
            ],
        )?
    };
    let (rows, cols, mut data) = super::numbers(e, INVERSE_CALLBACK, "points", points)?;
    if cols != 2 {
        return Err("nonlinear inverse: expected M-by-2 points".into());
    }
    let (x, y) = data.split_at_mut(rows);
    t.inverse_points(x, y, || e.check_cancel())?;
    Ok(vec![Value::Matrix(Matrix::from_column_vec(rows, 2, data)?)])
}
