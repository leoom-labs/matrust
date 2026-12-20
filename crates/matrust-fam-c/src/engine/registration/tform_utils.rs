//! Clean-room bounds utilities: public MathWorks API text supplies contracts;
//! NumPy, SciPy and Octave image supply independent numerical references.
use super::super::{Engine, Execution, Value};
use super::{Geo, Imref2d, Tform, geo_of, imref3d::Imref3d, maketform, new_object};
use crate::{Array, Matrix, Result, StructArray};
use std::sync::Arc;

const MAX_GRID: usize = 65_536;
const MAX_EVAL: usize = 1_000_000;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "findbounds" | "fliptform" | "affineOutputView")
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    super::max_outputs(count, 1)?;
    let v = match (name, a) {
        ("findbounds", [t, b]) => {
            let (ni, _) = maketform::metadata(maketform::tstruct(t)?)?;
            let b = numeric(b)?;
            if b.is_nd() || b.rows() != 2 || b.cols() != ni {
                return Err("findbounds: inbounds must be 2-by-ndims_in".into());
            }
            let bounds: Vec<_> = b
                .data()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| [v[0], v[1]])
                .collect();
            if bounds
                .iter()
                .any(|b| !b[0].is_finite() || !b[1].is_finite() || b[0] > b[1])
            {
                return Err("findbounds: bounds must be finite and ordered min <= max".into());
            }
            let result = legacy_bounds(e, t, &bounds, true, out)?
                .ok_or("findbounds: no finite transformed bounding box")?;
            Value::Matrix(Matrix::from_column_vec(
                2,
                result.len(),
                result.into_iter().flatten().collect(),
            )?)
        }
        ("fliptform", [t]) => flip(e, t)?,
        ("affineOutputView", _) => output_view(e, a)?,
        _ => return Err(format!("{name}: incorrect number of input arguments")),
    };
    e.check_cancel()?;
    Ok(vec![v])
}

fn numeric(v: &Value) -> Result<Matrix> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.clone()),
        _ => Err("transform bounds: expected real double parameters".into()),
    }
}

fn field<'a>(s: &'a StructArray, name: &str) -> Result<&'a Arc<Array>> {
    s.get(
        s.field_index(name)
            .ok_or_else(|| format!("legacy transform: missing field {name}"))?,
        0,
    )
}

fn flip(e: &Engine, t: &Value) -> Result<Value> {
    let s = maketform::tstruct(t)?;
    maketform::metadata(s)?;
    // Only slots change: tdata and any user extension fields stay shared.
    let names = s.field_names().to_vec();
    let slots = names
        .iter()
        .map(|name| {
            field(
                s,
                match name.as_str() {
                    "ndims_in" => "ndims_out",
                    "ndims_out" => "ndims_in",
                    "forward_fcn" => "inverse_fcn",
                    "inverse_fcn" => "forward_fcn",
                    _ => name,
                },
            )
            .cloned()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(
        StructArray::from_slots(1, 1, names, slots, &e.cancel)?.into(),
    ))
}

/// Shared with imtransform. Preserve its point order and arithmetic exactly.
/// `inverse_fallback=false` retains imtransform's existing forward-only rule.
/// `None` means a mapped sample was not finite; each caller words that error.
pub(super) fn legacy_bounds(
    e: &mut Engine,
    t: &Value,
    bounds: &[[f64; 2]],
    inverse_fallback: bool,
    out: &mut Execution,
) -> Result<Option<Vec<[f64; 2]>>> {
    let s = maketform::tstruct(t)?;
    let (ni, no) = maketform::metadata(s)?;
    if bounds.len() != ni {
        return Err("findbounds: input dimension mismatch".into());
    }
    let rows = (0..ni)
        .try_fold(1usize, |n, _| n.checked_mul(3))
        .filter(|n| *n <= MAX_GRID)
        .ok_or("findbounds: sampling grid limit exceeded (65536 points)")?;
    let bytes = rows.checked_mul(ni + no).and_then(|n| n.checked_mul(32));
    if bytes.is_none_or(|n| {
        n > super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
    }) {
        return Err("findbounds: workspace memory limit exceeded".into());
    }
    let mut q = Vec::with_capacity(rows * ni);
    let mut stride = 1;
    for axis in bounds {
        for r in 0..rows {
            if r.is_multiple_of(4096) {
                e.check_cancel()?;
            }
            let k = (r / stride) % 3;
            q.push(axis[0] + (axis[1] - axis[0]) * k as f64 / 2.);
        }
        stride *= 3;
    }
    if q.iter().any(|v| !v.is_finite()) {
        return Err("findbounds: sampling coordinates overflow".into());
    }
    let forward = matches!(field(s, "forward_fcn")?.as_ref(), Array::Handle(_));
    let mapped = if forward || !inverse_fallback {
        maketform::apply(e, t, Matrix::from_column_vec(rows, ni, q)?, true, out)?
    } else {
        if !matches!(field(s, "inverse_fcn")?.as_ref(), Array::Handle(_)) {
            return Err("findbounds: TFORM must have a forward or inverse function".into());
        }
        let mut mapped = vec![0.; rows * no];
        let mut budget = MAX_EVAL;
        for r in 0..rows {
            let target: Vec<_> = (0..ni).map(|c| q[r + c * rows]).collect();
            let point = inverse_point(e, t, &target, no, &mut budget, out)?;
            for c in 0..no {
                mapped[r + c * rows] = point[c];
            }
        }
        Matrix::from_column_vec(rows, no, mapped)?
    };
    if mapped.data().iter().any(|x| !x.is_finite()) {
        return Ok(None);
    }
    Ok(Some(
        mapped
            .data()
            .chunks_exact(rows)
            .map(|c| {
                [
                    c.iter().copied().fold(f64::INFINITY, f64::min),
                    c.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                ]
            })
            .collect(),
    ))
}

/// Nelder-Mead inversion of one sampled point. Explicit work and residual
/// limits prevent a failed inverse search from silently inventing bounds.
fn inverse_point(
    e: &mut Engine,
    t: &Value,
    target: &[f64],
    n: usize,
    budget: &mut usize,
    out: &mut Execution,
) -> Result<Vec<f64>> {
    let scale = target.iter().map(|v| v.abs()).fold(1., f64::max);
    let mut objective = |p: &[f64]| -> Result<f64> {
        e.check_cancel()?;
        if *budget == 0 {
            return Err("findbounds: inverse search evaluation limit exceeded".into());
        }
        *budget -= 1;
        let q = maketform::apply(e, t, Matrix::from_column_vec(1, n, p.to_vec())?, false, out)?;
        let value = q
            .data()
            .iter()
            .zip(target)
            .map(|(q, p)| ((q - p) / scale).powi(2))
            .sum::<f64>();
        Ok(if value.is_finite() {
            value
        } else {
            f64::INFINITY
        })
    };
    let initial: Vec<_> = (0..n)
        .map(|j| target.get(j).copied().unwrap_or(0.))
        .collect();
    let mut simplex = vec![initial.clone(); n + 1];
    for j in 0..n {
        simplex[j + 1][j] += 0.05 * initial[j].abs().max(1.);
    }
    let mut values = simplex
        .iter()
        .map(|p| objective(p))
        .collect::<Result<Vec<_>>>()?;
    for _ in 0..(800 * n) {
        let mut order: Vec<_> = (0..=n).collect();
        order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
        let (best, worst) = (order[0], order[n]);
        let diameter = simplex
            .iter()
            .flat_map(|p| {
                p.iter()
                    .zip(&simplex[best])
                    .map(|(a, b)| (a - b).abs() / b.abs().max(1.))
            })
            .fold(0., f64::max);
        // Residual tolerance 1e-10 relative to the larger of the target and
        // the preimage: a preimage far from the target (large world offset)
        // can only be resolved to its own ULP, so target size alone is
        // unreachable there.
        let magnitude = simplex[best].iter().map(|v| v.abs()).fold(scale, f64::max);
        if values[best].sqrt() * scale <= 1e-10 * magnitude && diameter <= 1e-9 {
            return Ok(simplex[best].clone());
        }
        let center: Vec<_> = (0..n)
            .map(|j| {
                order[..n]
                    .iter()
                    .map(|&k| simplex[k][j] / n as f64)
                    .sum::<f64>()
            })
            .collect();
        let trial = |factor: f64| {
            center
                .iter()
                .zip(&simplex[worst])
                .map(|(c, w)| c + factor * (c - w))
                .collect::<Vec<_>>()
        };
        let reflected = trial(1.);
        let fr = objective(&reflected)?;
        if fr < values[best] {
            let expanded = trial(2.);
            let fe = objective(&expanded)?;
            (simplex[worst], values[worst]) = if fe < fr {
                (expanded, fe)
            } else {
                (reflected, fr)
            };
        } else if fr < values[order[n - 1]] {
            simplex[worst] = reflected;
            values[worst] = fr;
        } else {
            let outside = fr < values[worst];
            let contracted = trial(if outside { 0.5 } else { -0.5 });
            let fc = objective(&contracted)?;
            if fc < if outside { fr } else { values[worst] } {
                simplex[worst] = contracted;
                values[worst] = fc;
            } else {
                let best_point = simplex[best].clone();
                for &k in &order[1..] {
                    for (value, best_value) in simplex[k].iter_mut().zip(&best_point).take(n) {
                        *value = *best_value + 0.5 * (*value - *best_value);
                    }
                    values[k] = objective(&simplex[k])?;
                }
            }
        }
    }
    Err("findbounds: inverse search failed to converge to a valid preimage".into())
}

fn output_view(e: &mut Engine, a: &[Value]) -> Result<Value> {
    if !matches!(a.len(), 2 | 4) {
        return Err("affineOutputView: expected sizeA, tform and optional BoundsStyle pair".into());
    }
    let style = if a.len() == 4 {
        if !super::text_arg(e, &a[2]).is_some_and(|s| s.eq_ignore_ascii_case("BoundsStyle")) {
            return Err("affineOutputView: unknown option; expected BoundsStyle".into());
        }
        super::text_arg(e, &a[3])
            .ok_or("affineOutputView: BoundsStyle must be text")?
            .to_ascii_lowercase()
    } else {
        "centeroutput".into()
    };
    if !["centeroutput", "followoutput", "sameasinput"].contains(&style.as_str()) {
        return Err(
            "affineOutputView: BoundsStyle must be CenterOutput, FollowOutput or SameAsInput"
                .into(),
        );
    }
    let g = geo_of(e, &a[1])
        .ok_or("affineOutputView: expected an affine geometric transformation object")?;
    let Geo::Tform(t) = g.as_ref() else {
        return Err("affineOutputView: expected an affine geometric transformation object".into());
    };
    if matches!(t, Tform::Projective { .. }) {
        return Err("affineOutputView: projective transformations are unsupported".into());
    }
    if matches!(t, Tform::Nonlinear(_)) {
        return Err("affineOutputView: nonlinear transformations are unsupported".into());
    }
    let n = if matches!(t, Tform::ThreeD(_)) { 3 } else { 2 };
    let shape = a[0].dims();
    // 2-D also takes size(RGB): the third element is ignored, as in imref2d.
    let count = shape.iter().product::<usize>();
    if shape.len() != 2
        || (shape[0] != 1 && shape[1] != 1)
        || !(count == n || (n == 2 && count == 3))
    {
        return Err(if n == 2 {
            "affineOutputView: sizeA must be a 2-element vector (a third element is ignored)".into()
        } else {
            "affineOutputView: sizeA must be a 3-element vector".into()
        });
    }
    let (_, _, size) = super::numbers(e, "affineOutputView", "sizeA", &a[0])?;
    if size.iter().any(|v| {
        !v.is_finite() || *v < 1. || v.fract() != 0. || *v > crate::matrix::MAX_ELEMENTS as f64
    }) {
        return Err(format!(
            "affineOutputView: sizeA must be a {n}-element vector of bounded positive integers"
        ));
    }
    let size = &size[..n];
    let lengths = if n == 3 {
        vec![size[1], size[0], size[2]]
    } else {
        vec![size[1], size[0]]
    };
    let mut limits: Vec<_> = lengths.iter().map(|v| [0.5, v + 0.5]).collect();
    let mut result_size = size.to_vec();
    if style == "followoutput" {
        limits = match t {
            Tform::ThreeD(t) => t.output_limits([limits[0], limits[1], limits[2]]).to_vec(),
            t => {
                let (x, y) = t.output_limits(limits[0], limits[1]);
                vec![x, y]
            }
        };
        for (j, l) in limits.iter_mut().enumerate() {
            let span = l[1] - l[0];
            // Unit spacing; expand equally to contain the continuous bounds.
            // Same rounding as imwarp: ignore sub-1e-9 rounding noise.
            let count = (span - 1e-9).ceil().max(1.);
            if !span.is_finite() || count > crate::matrix::MAX_ELEMENTS as f64 {
                return Err("affineOutputView: output dimension limit exceeded".into());
            }
            let pad = (count - span) / 2.;
            *l = [l[0] - pad, l[1] + pad];
            result_size[if j < 2 { 1 - j } else { j }] = count;
        }
    } else if style == "centeroutput" {
        let center: Vec<_> = lengths.iter().map(|n| (n + 1.) / 2.).collect();
        for j in 0..n {
            // Multiply only the linear block: translation is deliberately ignored.
            let c: f64 = match t {
                Tform::ThreeD(t) => (0..n).map(|k| t.matrix()[(j, k)] * center[k]).sum(),
                t => (0..n).map(|k| t.matrix()[j][k] * center[k]).sum(),
            };
            limits[j] = [c - lengths[j] / 2., c + lengths[j] / 2.];
        }
    }
    if limits.iter().any(|l| {
        !l[0].is_finite() || !l[1].is_finite() || l[1] <= l[0] || !(l[1] - l[0]).is_finite()
    }) {
        return Err("affineOutputView: output limits must be finite and increasing".into());
    }
    if n == 2 {
        new_object(
            e,
            Geo::Imref(Imref2d::with_limits(
                [result_size[0], result_size[1]],
                &limits[0],
                &limits[1],
            )?),
        )
    } else {
        new_object(
            e,
            Geo::Imref3d(Imref3d::with_limits(
                [result_size[0], result_size[1], result_size[2]],
                [limits[0], limits[1], limits[2]],
            )?),
        )
    }
}
