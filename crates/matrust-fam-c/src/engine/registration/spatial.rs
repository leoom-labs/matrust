//! Engine adapters for the 3-D members of the existing Geo/Tform family.
use super::*;
use super::{imref3d::Imref3d, tform3d::Tform3d};
use nalgebra::{Matrix3, Matrix4};

type Numbers = (usize, usize, Vec<f64>);
fn vector3(who: &str, n: &Numbers) -> Result<[f64; 3]> {
    if n.2.len() != 3 || (n.0 != 1 && n.1 != 1) {
        return Err(format!("{who}: expected a 3-element vector"));
    }
    Ok([n.2[0], n.2[1], n.2[2]])
}
fn matrix4(who: &str, n: &Numbers) -> Result<Matrix4<f64>> {
    if n.1 != 4 || !matches!(n.0, 3 | 4) {
        return Err(format!(
            "{who}: expected a 4-by-4 matrix (or its 3-by-4 top rows)"
        ));
    }
    Ok(Matrix4::from_fn(|i, j| {
        if i < n.0 {
            n.2[i + n.0 * j]
        } else {
            f64::from(u8::from(j == 3))
        }
    }))
}
fn rotation(who: &str, n: &Numbers) -> Result<Matrix3<f64>> {
    if (n.0, n.1) == (3, 3) {
        Ok(Matrix3::from_column_slice(&n.2))
    } else {
        super::tform3d::rotation(vector3(who, n)?)
    }
}
pub(super) fn construct_tform(e: &Engine, kind: Kind, args: &[Value]) -> Result<Tform3d> {
    let who = kind.class();
    if args.is_empty() {
        return Ok(Tform3d::identity(kind));
    }
    if let [arg] = args
        && let Some(g) = geo_of(e, arg)
    {
        return match g.as_ref() {
            Geo::Tform(Tform::ThreeD(t)) if !kind.is_legacy() => {
                Tform3d::from_matrix(kind, t.matrix())
            }
            _ => Err(format!("{who}: expected a 3-D transformation object")),
        };
    }
    let n = args
        .iter()
        .map(|v| numbers(e, who, "each input", v))
        .collect::<Result<Vec<_>>>()?;
    if kind.is_legacy() {
        // Postmultiply: [x y z 1] = [u v w 1] * T, so A = T.'.
        return match n.as_slice() {
            [t] if (t.0, t.1) == (4, 4) => {
                Tform3d::from_matrix(kind, Matrix4::from_column_slice(&t.2).transpose())
            }
            [r, t] if kind == Kind::Rigid3dLegacy => {
                if (r.0, r.1) != (3, 3) {
                    return Err(format!("{who}: rot must be a 3-by-3 rotation matrix"));
                }
                Tform3d::from_parts(
                    kind,
                    1.,
                    Matrix3::from_column_slice(&r.2).transpose(),
                    vector3(who, t)?,
                )
            }
            _ if kind == Kind::Rigid3dLegacy => Err(format!(
                "{who}: expected rigid3d(), rigid3d(T) with T a 4-by-4 matrix, or rigid3d(rot, trans) with rot a 3-by-3 rotation matrix and trans a 3-element vector"
            )),
            _ => Err(format!(
                "{who}: expected affine3d() or affine3d(T) with T a 4-by-4 matrix"
            )),
        };
    }
    match (kind, n.as_slice()) {
        (Kind::Transl3d, [t]) if t.2.len() == 3 => {
            Tform3d::from_parts(kind, 1., Matrix3::identity(), vector3(who, t)?)
        }
        (_, [a]) => Tform3d::from_matrix(kind, matrix4(who, a)?),
        (Kind::Rigid3d, [r, t]) => {
            Tform3d::from_parts(kind, 1., rotation(who, r)?, vector3(who, t)?)
        }
        (Kind::Sim3d, [s, r, t]) => Tform3d::from_parts(
            kind,
            scalar(who, "scale", s)?,
            rotation(who, r)?,
            vector3(who, t)?,
        ),
        (Kind::Transl3d, [x, y, z]) => Tform3d::from_parts(
            kind,
            1.,
            Matrix3::identity(),
            [
                scalar(who, "tx", x)?,
                scalar(who, "ty", y)?,
                scalar(who, "tz", z)?,
            ],
        ),
        _ => Err(format!("{who}: unsupported constructor arguments")),
    }
}
pub(super) fn construct_imref(e: &Engine, args: &[Value]) -> Result<Imref3d> {
    let who = "imref3d";
    if args.is_empty() {
        return Ok(Imref3d::new([2., 2., 2.]));
    }
    let n = args
        .iter()
        .map(|v| numbers(e, who, "each input", v))
        .collect::<Result<Vec<_>>>()?;
    let s = n.first().expect("not empty");
    let size = super::imref3d::image_size(&vector3(who, s)?)?;
    match n.as_slice() {
        [_] => Ok(Imref3d::new(size)),
        [_, x, y, z] if [x, y, z].iter().all(|n| n.2.len() == 1) => Imref3d::with_extents(size, [x.2[0], y.2[0], z.2[0]]),
        [_, x, y, z] => Imref3d::with_limits(size, [vector2(who, "xWorldLimits", x)?, vector2(who, "yWorldLimits", y)?, vector2(who, "zWorldLimits", z)?]),
        _ => Err("imref3d: expected size, optionally followed by three pixel extents or three world limits".into()),
    }
}
fn point_triple(e: &Engine, who: &str, rest: &[Value]) -> Result<[Points; 3]> {
    let [x, y, z] = rest else {
        return Err(format!("{who}: expected three coordinate arrays x, y, z"));
    };
    let p = [points(e, who, x)?, points(e, who, y)?, points(e, who, z)?];
    if p[0].dims != p[1].dims || p[0].dims != p[2].dims {
        return Err(format!(
            "{who}: the three coordinate arrays must be the same size"
        ));
    }
    Ok(p)
}
pub(super) fn tform_method(
    e: &mut Engine,
    t: &Tform3d,
    name: &str,
    rest: &[Value],
    nargout: usize,
) -> Result<Vec<Value>> {
    match name {
        "invert" => {
            max_outputs(nargout, 1)?;
            if !rest.is_empty() {
                return Err("Too many input arguments.".into());
            }
            Ok(vec![new_object(
                e,
                Geo::Tform(Tform::ThreeD(t.inverse()?)),
            )?])
        }
        "outputLimits" => {
            max_outputs(nargout, 3)?;
            if rest.len() != 3 {
                return Err("outputLimits: expected xLimitsIn, yLimitsIn, zLimitsIn".into());
            }
            let mut limits = [[0.; 2]; 3];
            for (j, v) in rest.iter().enumerate() {
                limits[j] = vector2(name, "limits", &numbers(e, name, "limits", v)?)?;
                if limits[j].iter().any(|v| !v.is_finite()) {
                    return Err("outputLimits: limits must be finite".into());
                }
            }
            t.output_limits(limits)
                .iter()
                .take(nargout.max(1))
                .map(|v| points_value(&[1, 2], v.to_vec(), false))
                .collect()
        }
        "transformPointsForward" | "transformPointsInverse" => {
            let inverse = name == "transformPointsInverse";
            if let [xyz] = rest {
                max_outputs(nargout, 1)?;
                let mut p = points(e, name, xyz)?;
                if p.dims.len() != 2 || p.dims[1] != 3 {
                    return Err(format!("{name}: expected an n-by-3 matrix [x y z]"));
                }
                let n = p.dims[0];
                let (x, yz) = p.data.split_at_mut(n);
                let (y, z) = yz.split_at_mut(n);
                t.map(x, y, z, inverse, || e.check_cancel())?;
                return Ok(vec![points_value(&p.dims, p.data, p.single)?]);
            }
            max_outputs(nargout, 3)?;
            let [mut x, mut y, mut z] = point_triple(e, name, rest)?;
            let single = x.single || y.single || z.single;
            t.map(&mut x.data, &mut y.data, &mut z.data, inverse, || {
                e.check_cancel()
            })?;
            [x, y, z]
                .into_iter()
                .take(nargout.max(1))
                .map(|p| points_value(&p.dims, p.data, single))
                .collect()
        }
        "isRigid" | "isSimilarity" | "isTranslation" => {
            max_outputs(nargout, 1)?;
            if !rest.is_empty() {
                return Err("Too many input arguments.".into());
            }
            Ok(vec![logical(match name {
                "isRigid" => t.is_rigid(),
                "isSimilarity" => t.is_similarity(),
                _ => t.is_translation(),
            })])
        }
        _ => unreachable!("checked method listing"),
    }
}
pub(super) fn imref_method(
    e: &mut Engine,
    r: &Imref3d,
    name: &str,
    rest: &[Value],
    nargout: usize,
) -> Result<Vec<Value>> {
    if name == "sizesMatch" {
        max_outputs(nargout, 1)?;
        let [a] = rest else {
            return Err("sizesMatch: expected sizesMatch(R, A)".into());
        };
        let dims = a.dims();
        return Ok(vec![logical(
            dims.len() == 3 && (0..3).all(|j| dims[j] as f64 == r.size[j]),
        )]);
    }
    let [x, y, z] = point_triple(e, name, rest)?;
    if name == "contains" {
        max_outputs(nargout, 1)?;
        let mut flags = Vec::with_capacity(x.data.len());
        for i in 0..x.data.len() {
            if i % 65536 == 65535 {
                e.check_cancel()?;
            }
            flags.push(u8::from(r.contains([x.data[i], y.data[i], z.data[i]])));
        }
        let m = LogicalMatrix::from_column_vec(
            x.dims[0],
            x.dims[1..].iter().product(),
            flags,
            &e.cancel,
        )?;
        return Ok(vec![Value::Logical(if x.dims.len() > 2 {
            m.with_dims(&x.dims)?
        } else {
            m
        })]);
    }
    max_outputs(nargout, 3)?;
    let single = (x.single || y.single || z.single) && name != "worldToSubscript";
    let dims = x.dims;
    let mut data = [x.data, y.data, z.data];
    for i in 0..data[0].len() {
        if i % 65536 == 65535 {
            e.check_cancel()?;
        }
        let p = [data[0][i], data[1][i], data[2][i]];
        let q = match name {
            "worldToIntrinsic" => r.world_to_intrinsic(p),
            "intrinsicToWorld" => r.intrinsic_to_world(p),
            _ => r.world_to_subscript(p),
        };
        for j in 0..3 {
            data[j][i] = q[j];
        }
    }
    data.into_iter()
        .take(nargout.max(1))
        .map(|v| points_value(&dims, v, single))
        .collect()
}
