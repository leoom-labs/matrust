//! Separable volume smoothing and neighborhood median filters.
use super::{Engine, Execution, Value, image_basic as basic, image_color as common};
use crate::{Array, Result};

pub fn handles(name: &str) -> bool {
    matches!(name, "imgaussfilt3" | "imboxfilt3" | "medfilt3")
}

fn triple(name: &str, v: &Value, sizes: bool) -> Result<[f64; 3]> {
    let d = v.dims();
    let x = basic::numbers(v)
        .ok_or_else(|| format!("{name}: expected a numeric scalar or 1-by-3 vector"))?;
    if !(x.len() == 1 || (x.len() == 3 && d.len() == 2 && d[0] == 1)) {
        return Err(format!(
            "{name}: expected a numeric scalar or 1-by-3 vector"
        ));
    }
    let a = if x.len() == 1 {
        [x[0]; 3]
    } else {
        [x[0], x[1], x[2]]
    };
    if a.iter().any(|x| {
        !x.is_finite()
            || *x <= 0.
            || (sizes && (x.fract() != 0. || *x > 4095. || (*x as usize).is_multiple_of(2)))
    }) {
        return Err(format!(
            "{name}: {}",
            if sizes {
                "filter size must contain odd positive integers up to 4095"
            } else {
                "sigma must contain positive finite values"
            }
        ));
    }
    Ok(a)
}

#[derive(Clone, Copy)]
enum Pad {
    Replicate,
    Symmetric,
    Circular,
    Constant(f64, Option<i128>),
}
fn index(i: isize, n: usize, p: Pad) -> Option<usize> {
    if i >= 0 && i < n as isize {
        return Some(i as usize);
    }
    match p {
        Pad::Constant(_, _) => None,
        Pad::Replicate => Some(i.clamp(0, n as isize - 1) as usize),
        Pad::Circular => Some(i.rem_euclid(n as isize) as usize),
        Pad::Symmetric => {
            let j = i.rem_euclid(2 * n as isize) as usize;
            Some(if j >= n { 2 * n - 1 - j } else { j })
        }
    }
}
fn padding(e: &Engine, name: &str, v: &Value, median: bool) -> Result<Pad> {
    if let Some(s) = basic::text(e, v) {
        return match s.to_ascii_lowercase().as_str() {
            "replicate" => Ok(Pad::Replicate),
            "symmetric" => Ok(Pad::Symmetric),
            "circular" if !median => Ok(Pad::Circular),
            "zeros" if median => Ok(Pad::Constant(0., Some(0))),
            _ => Err(format!("{name}: unknown padding '{s}'")),
        };
    }
    if !median {
        let n = basic::numbers(v)
            .filter(|n| n.len() == 1)
            .ok_or_else(|| format!("{name}: Padding must be a numeric scalar"))?;
        let exact = match v {
            Value::Container(Array::Typed(t)) if t.is_integer() => Some(t.int(0)),
            _ if n[0].is_finite() && n[0].fract() == 0. && n[0].abs() <= (1i128 << 53) as f64 => {
                Some(n[0] as i128)
            }
            _ => None,
        };
        return Ok(Pad::Constant(n[0], exact));
    }
    Err(format!("{name}: invalid padding"))
}

/// Exact `x0 + d` rounded half away from zero and saturated into `class`.
fn add_round_saturate(x0: i128, d: f64, class: crate::NumericClass) -> i128 {
    if d.is_nan() {
        return 0;
    }
    if !d.is_finite() || d.abs() >= 1e30 {
        return if d.is_sign_positive() {
            class.max()
        } else {
            class.min()
        };
    }
    let (n, f) = if d.abs() >= (1u128 << 53) as f64 {
        (x0 + d as i128, 0.)
    } else {
        let di = d.trunc() as i128;
        (x0 + di, d - di as f64)
    };
    let non_negative = n > 0 || (n == 0 && f >= 0.);
    let rounded = if non_negative {
        n + if f >= 0.5 {
            1
        } else if f < -0.5 {
            -1
        } else {
            0
        }
    } else {
        n - if f <= -0.5 {
            1
        } else if f > 0.5 {
            -1
        } else {
            0
        }
    };
    class.saturate(rounded)
}

fn median_integer<T: Copy + Ord + Default>(
    e: &Engine,
    data: &[T],
    shape: [usize; 3],
    sz: [usize; 3],
    pad: Pad,
    kernel: usize,
) -> Result<Vec<T>> {
    let strides = [1, shape[0], shape[0] * shape[1]];
    let mut out = vec![T::default(); data.len()];
    let mut window = Vec::with_capacity(kernel);
    let mut steps = 0usize;
    for (i, dst) in out.iter_mut().enumerate() {
        window.clear();
        let c = [i % shape[0], (i / strides[1]) % shape[1], i / strides[2]];
        for z in 0..sz[2] {
            for x in 0..sz[1] {
                for y in 0..sz[0] {
                    basic::poll(e, steps)?;
                    steps += 1;
                    let offsets = [y, x, z];
                    let q = [0, 1, 2].map(|k| {
                        index(
                            c[k] as isize + offsets[k] as isize - (sz[k] / 2) as isize,
                            shape[k],
                            pad,
                        )
                    });
                    window.push(match q {
                        [Some(a), Some(b), Some(c)] => data[a + b * strides[1] + c * strides[2]],
                        _ => T::default(),
                    });
                }
            }
        }
        *dst = *window.select_nth_unstable(kernel / 2).1;
    }
    Ok(out)
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _: &mut Execution,
) -> Result<Vec<Value>> {
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let v = args
        .first()
        .ok_or_else(|| format!("{name}: not enough input arguments"))?;
    let dims = v.dims();
    if dims.len() > 3 || dims.len() < 2 || dims.contains(&0) {
        return Err(format!("{name}: expected a nonempty 2-D or 3-D volume"));
    }
    let logical = matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_)));
    if !matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Typed(_) | Array::Logical(_))
    ) || (logical && name != "medfilt3")
    {
        return Err(format!("{name}: unsupported volume class"));
    }
    let shape = [dims[0], dims[1], *dims.get(2).unwrap_or(&1)];
    let mut sigma = [0.5; 3];
    let mut sz = [3usize; 3];
    let mut p = 1;
    if p < args.len() && basic::text(e, &args[p]).is_none() {
        if name == "medfilt3" && basic::numbers(&args[p]).is_none_or(|v| v.len() != 3) {
            return Err(format!("{name}: expected a 1-by-3 neighborhood size"));
        }
        let x = triple(name, &args[p], name != "imgaussfilt3")?;
        if name == "imgaussfilt3" {
            sigma = x;
        } else {
            sz = x.map(|x| x as usize);
        }
        p += 1;
    }
    let mut explicit_size = false;
    let mut pad = if name == "medfilt3" {
        Pad::Symmetric
    } else {
        Pad::Replicate
    };
    let mut norm = None;
    if name == "medfilt3" {
        if p < args.len() {
            pad = padding(e, name, &args[p], true)?;
            p += 1;
        }
        if p != args.len() {
            return Err(format!("{name}: too many input arguments"));
        }
    } else {
        while p < args.len() {
            let key = basic::text(e, &args[p])
                .ok_or_else(|| format!("{name}: expected name-value pairs"))?
                .to_ascii_lowercase();
            let value = args
                .get(p + 1)
                .ok_or_else(|| format!("{name}: expected name-value pairs"))?;
            match key.as_str() {
                "padding" => pad = padding(e, name, value, false)?,
                "filtersize" if name == "imgaussfilt3" => {
                    sz = triple(name, value, true)?.map(|x| x as usize);
                    explicit_size = true;
                }
                "normalizationfactor" if name == "imboxfilt3" => {
                    norm = Some(common::scalar(name, value)?)
                }
                "filterdomain" if name == "imgaussfilt3" => {
                    let s = common::text(e, name, value)?;
                    if !["auto", "spatial", "frequency"].contains(&s.as_str()) {
                        return Err(format!("{name}: invalid FilterDomain"));
                    }
                }
                _ => return Err(format!("{name}: unknown option '{key}'")),
            }
            p += 2;
        }
    }
    if name == "imgaussfilt3" && !explicit_size {
        for k in 0..3 {
            let s = 2. * (2. * sigma[k]).ceil() + 1.;
            if s > 4095. {
                return Err(format!(
                    "{name}: filter size must contain odd positive integers up to 4095"
                ));
            }
            sz[k] = s as usize;
        }
    }
    let n = shape.iter().product::<usize>();
    let kernel = sz
        .iter()
        .try_fold(1usize, |a, b| a.checked_mul(*b))
        .ok_or_else(|| format!("{name}: work limit exceeded"))?;
    let cost = if name == "medfilt3" {
        kernel
    } else {
        sz.iter().sum()
    };
    if n.checked_mul(cost).is_none_or(|x| x > 200_000_000) || kernel > 1_000_000 {
        return Err(format!("{name}: work limit exceeded"));
    }
    common::bounded(
        e,
        name,
        n.saturating_mul(6)
            .saturating_add(if name == "medfilt3" { kernel } else { 0 }),
        1,
    )?;
    if name == "medfilt3"
        && let Value::Container(Array::Typed(t)) = v
    {
        use crate::typed_array::TypedData;
        let exact: Option<Vec<i128>> = match t.data() {
            TypedData::Int64(x) => Some(
                median_integer(e, x, shape, sz, pad, kernel)?
                    .into_iter()
                    .map(i128::from)
                    .collect(),
            ),
            TypedData::Uint64(x) => Some(
                median_integer(e, x, shape, sz, pad, kernel)?
                    .into_iter()
                    .map(i128::from)
                    .collect(),
            ),
            _ => None,
        };
        if let Some(exact) = exact {
            e.check_cancel()?;
            let output = crate::TypedArray::from_ints(
                t.class(),
                shape[0],
                shape[1] * shape[2],
                exact.into_iter(),
            )?
            .with_dims(&dims)?;
            return Ok(vec![Value::Container(Array::Typed(output))]);
        }
    }
    if name == "imboxfilt3"
        && (norm.is_none() || norm == Some(1. / kernel as f64))
        && let Value::Container(Array::Typed(t)) = v
        && t.is_integer()
        && let Some(pad_c) = match pad {
            Pad::Replicate | Pad::Symmetric | Pad::Circular => Some(0),
            Pad::Constant(_, exact) => exact,
        }
    {
        let strides = [1, shape[0], shape[0] * shape[1]];
        let mut data: Vec<i128> = (0..n).map(|i| t.int(i)).collect();
        let mut steps = 0usize;
        let mut axis_scale: i128 = 1;
        for axis in 0..3 {
            let radius = sz[axis] / 2;
            let scaled_pad = pad_c * axis_scale;
            let mut out = vec![0i128; n];
            for (i, dst) in out.iter_mut().enumerate() {
                let c = (i / strides[axis]) % shape[axis];
                let base = i - c * strides[axis];
                let mut sum = 0i128;
                for j in 0..sz[axis] {
                    basic::poll(e, steps)?;
                    steps += 1;
                    sum += index(c as isize + j as isize - radius as isize, shape[axis], pad)
                        .map_or(scaled_pad, |q| data[base + q * strides[axis]]);
                }
                *dst = sum;
            }
            data = out;
            axis_scale *= sz[axis] as i128;
        }
        e.check_cancel()?;
        let class = t.class();
        let denom = kernel as i128;
        let output = crate::TypedArray::from_ints(
            class,
            shape[0],
            shape[1] * shape[2],
            data.into_iter()
                .map(|sum| crate::typed_array::divide_round(sum, denom, class)),
        )?
        .with_dims(&dims)?;
        return Ok(vec![Value::Container(Array::Typed(output))]);
    }
    let (mut data, constant, gauss_int) = if name == "imgaussfilt3"
        && let Value::Container(Array::Typed(t)) = v
        && matches!(
            t.class(),
            crate::NumericClass::Int64 | crate::NumericClass::Uint64
        )
        && let Some((x0, hi)) = (0..n).map(|i| t.int(i)).fold(None, |m, x| match m {
            None => Some((x, x)),
            Some((a, b)) => Some((x.min(a), x.max(b))),
        })
        // Shifting by the minimum is exact only while the whole range fits f64's 2^53.
        && hi - x0 <= 1 << 53
    {
        let shifted = (0..n).map(|i| (t.int(i) - x0) as f64).collect();
        let c = match pad {
            Pad::Constant(_, Some(ci)) => (ci - x0) as f64,
            Pad::Constant(c, None) => c - x0 as f64,
            _ => 0.,
        };
        (shifted, c, Some((x0, t.class())))
    } else {
        let nums =
            basic::numbers(v).ok_or_else(|| format!("{name}: expected real numeric volume"))?;
        let c = if let Pad::Constant(c, _) = pad { c } else { 0. };
        (nums, c, None)
    };
    let strides = [1, shape[0], shape[0] * shape[1]];
    let mut steps = 0usize;
    if name == "medfilt3" {
        let mut out = vec![0.; n];
        let mut window = Vec::with_capacity(kernel);
        for (i, dst) in out.iter_mut().enumerate() {
            window.clear();
            let coord = [i % shape[0], (i / strides[1]) % shape[1], i / strides[2]];
            for z in 0..sz[2] {
                for x in 0..sz[1] {
                    for y in 0..sz[0] {
                        basic::poll(e, steps)?;
                        steps += 1;
                        let pos = [y, x, z].map(|a| a as isize);
                        let q = [0, 1, 2].map(|k| {
                            index(
                                coord[k] as isize + pos[k] - (sz[k] / 2) as isize,
                                shape[k],
                                pad,
                            )
                        });
                        window.push(match q {
                            [Some(a), Some(b), Some(c)] => {
                                data[a + b * strides[1] + c * strides[2]]
                            }
                            _ => constant,
                        });
                    }
                }
            }
            let (_, median, _) = window.select_nth_unstable_by(kernel / 2, |a, b| {
                if a.is_nan() {
                    if b.is_nan() {
                        std::cmp::Ordering::Equal
                    } else {
                        std::cmp::Ordering::Greater
                    }
                } else if b.is_nan() {
                    std::cmp::Ordering::Less
                } else {
                    a.total_cmp(b)
                }
            });
            *dst = *median;
        }
        data = out;
    } else {
        for axis in 0..3 {
            let radius = sz[axis] / 2;
            let mut weights: Vec<f64> = (0..sz[axis])
                .map(|i| {
                    if name == "imboxfilt3" {
                        1.
                    } else {
                        let x = (i as f64 - radius as f64) / sigma[axis];
                        (-0.5 * x * x).exp()
                    }
                })
                .collect();
            let sum: f64 = weights.iter().sum();
            for w in &mut weights {
                *w /= sum;
            }
            let mut out = vec![0.; n];
            for (i, dst) in out.iter_mut().enumerate() {
                let c = (i / strides[axis]) % shape[axis];
                let base = i - c * strides[axis];
                for (j, &w) in weights.iter().enumerate() {
                    basic::poll(e, steps)?;
                    steps += 1;
                    let value = index(c as isize + j as isize - radius as isize, shape[axis], pad)
                        .map_or(constant, |q| data[base + q * strides[axis]]);
                    *dst += value * w;
                }
            }
            data = out;
        }
        if let Some(f) = norm {
            for x in &mut data {
                *x *= f * kernel as f64;
            }
        }
    }
    e.check_cancel()?;
    if let Some((x0, class)) = gauss_int {
        let output = crate::TypedArray::from_ints(
            class,
            shape[0],
            shape[1] * shape[2],
            data.into_iter().map(|d| add_round_saturate(x0, d, class)),
        )?
        .with_dims(&dims)?;
        return Ok(vec![Value::Container(Array::Typed(output))]);
    }
    Ok(vec![common::store(e, &dims, data, common::kind(v))?])
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_volume_filters` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_volume_filters};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_volume_filters::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        return image_volume_filters::call(engine, name, &values, count, out).map(Some);
    }
    Ok(None)
}
