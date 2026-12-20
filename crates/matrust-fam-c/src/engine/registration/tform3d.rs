//! Premultiply 3-D value objects. Behaviour from MathWorks' public class docs;
//! reference values are generated independently by NumPy and SciPy.
use super::tform::{Kind, TOL, cosd, sind};
use crate::Result;
use nalgebra::{Matrix3, Matrix4, Vector3};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::engine) struct Tform3d {
    pub kind: Kind,
    a: Matrix4<f64>,
}

impl Tform3d {
    pub fn identity(kind: Kind) -> Self {
        Self {
            kind,
            a: Matrix4::identity(),
        }
    }
    pub fn matrix(&self) -> Matrix4<f64> {
        self.a
    }
    fn linear(&self) -> Matrix3<f64> {
        self.a.fixed_view::<3, 3>(0, 0).into_owned()
    }
    fn translation(&self) -> Vector3<f64> {
        self.a.fixed_view::<3, 1>(0, 3).into_owned()
    }
    fn scale(&self) -> f64 {
        // hypot avoids premature overflow/underflow in the squared norm.
        self.a[(0, 0)].hypot(self.a[(1, 0)]).hypot(self.a[(2, 0)])
    }
    pub fn from_matrix(kind: Kind, mut a: Matrix4<f64>) -> Result<Self> {
        let who = kind.class();
        if a.iter().any(|v| !v.is_finite()) {
            return Err(format!("{who}: the matrix must be finite"));
        }
        let name = if kind.is_legacy() { "T" } else { "A" };
        if (0..4).any(|j| (a[(3, j)] - f64::from(u8::from(j == 3))).abs() > TOL) {
            return Err(if kind.is_legacy() {
                format!("{who}: the last column of T must be [0; 0; 0; 1]")
            } else {
                format!("{who}: the last row must be [0 0 0 1]")
            });
        }
        for j in 0..4 {
            a[(3, j)] = f64::from(u8::from(j == 3));
        }
        let mut t = Self { kind, a };
        let m = t.linear();
        if !m.lu().is_invertible() {
            return Err(format!("{who}: {name} must be invertible (nonsingular)"));
        }
        match kind {
            Kind::Rigid3d | Kind::Rigid3dLegacy => check_rotation(who, &m)?,
            Kind::Sim3d => {
                let scale = t.scale();
                if !scale.is_finite() || scale <= 0. {
                    return Err(format!("{who}: the scale must be positive and finite"));
                }
                check_rotation(who, &(m / scale))?;
            }
            Kind::Transl3d => {
                if (m - Matrix3::identity()).iter().any(|v| v.abs() > TOL) {
                    return Err(format!(
                        "{who}: the linear part must be the identity for a translation"
                    ));
                }
                // Canonical translation, just as in the 2-D object.
                t.a.fixed_view_mut::<3, 3>(0, 0)
                    .copy_from(&Matrix3::identity());
            }
            Kind::Affine3d | Kind::Affine3dLegacy => (),
            _ => unreachable!("3-D kind required"),
        }
        Ok(t)
    }
    pub fn from_parts(kind: Kind, scale: f64, r: Matrix3<f64>, t: [f64; 3]) -> Result<Self> {
        let who = kind.class();
        if !scale.is_finite() || scale <= 0. {
            return Err(format!("{who}: the scale must be positive and finite"));
        }
        check_rotation(who, &r)?;
        let mut a = Matrix4::identity();
        a.fixed_view_mut::<3, 3>(0, 0).copy_from(&(r * scale));
        a.fixed_view_mut::<3, 1>(0, 3).copy_from(&Vector3::from(t));
        Self::from_matrix(kind, a)
    }
    /// Inverse mapping factors once per call, never forms an inverse to solve.
    pub fn map(
        &self,
        x: &mut [f64],
        y: &mut [f64],
        z: &mut [f64],
        inverse: bool,
        mut poll: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let m = self.linear();
        let t = self.translation();
        let lu = inverse.then(|| m.lu());
        for (i, ((x, y), z)) in x.iter_mut().zip(y).zip(z).enumerate() {
            if i % 65536 == 65535 {
                poll()?;
            }
            let p = Vector3::new(*x, *y, *z);
            let q = match &lu {
                Some(lu) => lu
                    .solve(&(p - t))
                    .ok_or("transformPointsInverse: singular transformation")?,
                None => m * p + t,
            };
            (*x, *y, *z) = (q[0], q[1], q[2]);
        }
        Ok(())
    }
    pub fn inverse(&self) -> Result<Self> {
        let lu = self.linear().lu();
        let m = lu
            .solve(&Matrix3::identity())
            .ok_or("invert: singular transformation")?;
        let t = lu
            .solve(&(-self.translation()))
            .ok_or("invert: singular transformation")?;
        let mut a = Matrix4::identity();
        a.fixed_view_mut::<3, 3>(0, 0).copy_from(&m);
        a.fixed_view_mut::<3, 1>(0, 3).copy_from(&t);
        Self::from_matrix(self.kind, a)
    }
    pub fn output_limits(&self, limits: [[f64; 2]; 3]) -> [[f64; 2]; 3] {
        let mut out = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
        for corner in 0..8 {
            let p = Vector3::from_fn(|j, _| limits[j][(corner >> j) & 1]);
            let q = self.linear() * p + self.translation();
            for j in 0..3 {
                out[j][0] = out[j][0].min(q[j]);
                out[j][1] = out[j][1].max(q[j]);
            }
        }
        out
    }
    /// Rotation and translation only, within [`TOL`].
    pub fn is_rigid(&self) -> bool {
        let m = self.linear();
        (m.transpose() * m - Matrix3::identity())
            .iter()
            .all(|v| v.abs() <= TOL)
            && m.determinant() > 0.
    }
    /// Rotation, isotropic scaling, reflection and translation, within
    /// [`TOL`] relative to the squared scale.
    pub fn is_similarity(&self) -> bool {
        let m = self.linear();
        let g = m.transpose() * m;
        let s2 = g.trace() / 3.;
        s2.is_finite()
            && s2 > 0.
            && (g - Matrix3::identity() * s2)
                .iter()
                .all(|v| v.abs() <= TOL * s2)
    }
    /// Translation only, within [`TOL`].
    pub fn is_translation(&self) -> bool {
        (self.linear() - Matrix3::identity())
            .iter()
            .all(|v| v.abs() <= TOL)
    }
    pub fn property_names(&self) -> &'static [&'static str] {
        match self.kind {
            Kind::Affine3d => &["Dimensionality", "A"],
            Kind::Rigid3d => &["Dimensionality", "Translation", "R", "A"],
            Kind::Sim3d => &["Dimensionality", "Scale", "Translation", "R", "A"],
            Kind::Transl3d => &["Dimensionality", "Translation", "A"],
            Kind::Affine3dLegacy => &["T", "Dimensionality"],
            Kind::Rigid3dLegacy => &["Rotation", "Translation", "T", "Dimensionality"],
            _ => unreachable!(),
        }
    }
    pub fn property(&self, name: &str) -> Option<(usize, usize, Vec<f64>)> {
        if !self.property_names().contains(&name) {
            return None;
        }
        Some(match name {
            "Dimensionality" => (1, 1, vec![3.]),
            "A" => (4, 4, self.a.as_slice().to_vec()),
            "T" => (4, 4, self.a.transpose().as_slice().to_vec()),
            "Rotation" => (3, 3, self.linear().transpose().as_slice().to_vec()),
            "R" => (
                3,
                3,
                (self.linear()
                    / if self.kind == Kind::Sim3d {
                        self.scale()
                    } else {
                        1.
                    })
                .as_slice()
                .to_vec(),
            ),
            "Translation" => (1, 3, self.translation().as_slice().to_vec()),
            "Scale" => (1, 1, vec![self.scale()]),
            _ => return None,
        })
    }
    pub fn with_property(
        &self,
        name: &str,
        rows: usize,
        cols: usize,
        data: &[f64],
    ) -> Result<Self> {
        let who = self.kind.class();
        if !self.property_names().contains(&name) {
            return Err(format!("Unrecognized property '{name}' for class '{who}'."));
        }
        let mut a = self.a;
        match name {
            "T" => {
                if (rows, cols) != (4, 4) {
                    return Err(format!("{who}: T must be a 4-by-4 matrix"));
                }
                a = Matrix4::from_column_slice(data).transpose();
            }
            "Rotation" => {
                if (rows, cols) != (3, 3) {
                    return Err(format!("{who}: Rotation must be a 3-by-3 rotation matrix"));
                }
                let r = Matrix3::from_column_slice(data);
                check_rotation(who, &r)?;
                a.fixed_view_mut::<3, 3>(0, 0).copy_from(&r.transpose());
            }
            "Dimensionality" => {
                return Err(format!(
                    "You cannot set the read-only property 'Dimensionality' of {who}."
                ));
            }
            "A" => {
                if (rows, cols) != (4, 4) {
                    return Err(format!("{who}: A must be a 4-by-4 matrix"));
                }
                a = Matrix4::from_column_slice(data);
            }
            "Translation" if self.kind != Kind::Affine3d => {
                if data.len() != 3 || (rows != 1 && cols != 1) {
                    return Err(format!("{who}: Translation must be a 3-element vector"));
                }
                for j in 0..3 {
                    a[(j, 3)] = data[j];
                }
            }
            "R" if matches!(self.kind, Kind::Rigid3d | Kind::Sim3d) => {
                if (rows, cols) != (3, 3) {
                    return Err(format!("{who}: R must be a 3-by-3 rotation matrix"));
                }
                let r = Matrix3::from_column_slice(data);
                check_rotation(who, &r)?;
                let scale = if self.kind == Kind::Sim3d {
                    self.scale()
                } else {
                    1.
                };
                a.fixed_view_mut::<3, 3>(0, 0).copy_from(&(r * scale));
            }
            "Scale" if self.kind == Kind::Sim3d => {
                if data.len() != 1 || !data[0].is_finite() || data[0] <= 0. {
                    return Err(format!("{who}: Scale must be a positive finite scalar"));
                }
                a.fixed_view_mut::<3, 3>(0, 0)
                    .copy_from(&((self.linear() / self.scale()) * data[0]));
            }
            _ => return Err(format!("Unrecognized property '{name}' for class '{who}'.")),
        }
        Self::from_matrix(self.kind, a)
    }
}

fn check_rotation(who: &str, r: &Matrix3<f64>) -> Result<()> {
    if r.iter().any(|v| !v.is_finite())
        || (r.transpose() * r - Matrix3::identity())
            .iter()
            .any(|v| v.abs() > TOL)
        || (r.determinant() - 1.).abs() > TOL
    {
        let name = if who == "rigid3d" { "Rotation" } else { "R" };
        return Err(format!(
            "{who}: {name} must be a rotation matrix (orthonormal with determinant 1; nonreflective)"
        ));
    }
    Ok(())
}

/// Extrinsic xyz Euler angles in degrees: apply x, then y, then z.
/// Expanded from the axis-angle definition; independently checked with SciPy.
pub(super) fn rotation(angles: [f64; 3]) -> Result<Matrix3<f64>> {
    if angles.iter().any(|a| !a.is_finite()) {
        return Err("Euler angles must be finite".into());
    }
    let [x, y, z] = angles;
    let (sx, cx, sy, cy, sz, cz) = (sind(x), cosd(x), sind(y), cosd(y), sind(z), cosd(z));
    Ok(Matrix3::new(
        cz * cy,
        cz * sy * sx - sz * cx,
        cz * sy * cx + sz * sx,
        sz * cy,
        sz * sy * sx + cz * cx,
        sz * sy * cx - cz * sx,
        -sy,
        cy * sx,
        cy * cx,
    ))
}
