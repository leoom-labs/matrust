//! Image quality metrics. Numerical references: tool/refs/image/image_metrics.py.
use super::{Engine, Execution, Value, image_basic as basic};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};
use std::sync::Arc;

pub fn handles(name: &str) -> bool {
    matches!(name, "immse" | "psnr" | "ssim" | "multissim" | "multissim3")
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Double,
    Logical,
    Typed(NumericClass),
}
#[derive(Clone, Copy)]
enum DataRef<'a> {
    Double(&'a [f64]),
    Logical(&'a [u8]),
    Typed(&'a TypedArray),
}

struct Source<'a> {
    dims: Vec<usize>,
    class: Class,
    len: usize,
    data: DataRef<'a>,
}

impl Source<'_> {
    #[inline]
    fn get_f64(&self, i: usize) -> f64 {
        match self.data {
            DataRef::Double(d) => d[i],
            DataRef::Logical(d) => f64::from(d[i]),
            DataRef::Typed(t) => t.real(i),
        }
    }
}

fn read<'a>(name: &str, v: &'a Value) -> Result<Source<'a>> {
    let dims = v.dims().into_owned();
    let len = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or_else(|| format!("{name}: image size overflow"))?;
    let (class, data) = match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            (Class::Double, DataRef::Double(m.data()))
        }
        Value::Logical(m) | Value::Container(Array::Logical(m)) => {
            (Class::Logical, DataRef::Logical(m.data()))
        }
        Value::Container(Array::Typed(m)) => (Class::Typed(m.class()), DataRef::Typed(m)),
        _ => {
            return Err(format!(
                "{name}: inputs must be real full numeric or logical arrays"
            ));
        }
    };
    Ok(Source {
        dims,
        class,
        len,
        data,
    })
}

fn admit_scratch(e: &Engine, name: &str, bytes: usize) -> Result<()> {
    if bytes > super::limits::memory_bytes(&e.limits) {
        return Err(super::limits::memory_error(
            &format!("{name}: workspace"),
            &e.limits,
        ));
    }
    e.preflight_elements(bytes.div_ceil(8))
}
fn store(class: Class, dims: &[usize], data: Vec<f64>) -> Result<Value> {
    let rows = dims[0];
    let cols = dims.iter().skip(1).product();
    if class == Class::Typed(NumericClass::Single) {
        Ok(Value::Container(Array::Typed(
            TypedArray::from_reals(NumericClass::Single, rows, cols, data.into_iter())?
                .with_dims(dims)?,
        )))
    } else {
        Ok(Value::Matrix(
            Matrix::from_column_vec(rows, cols, data)?.with_dims(dims)?,
        ))
    }
}
fn range(class: Class) -> f64 {
    match class {
        Class::Double | Class::Logical | Class::Typed(NumericClass::Single) => 1.,
        Class::Typed(c) => match c {
            NumericClass::Int8 | NumericClass::Uint8 => 255.,
            NumericClass::Int16 | NumericClass::Uint16 => 65535.,
            NumericClass::Int32 | NumericClass::Uint32 => 4294967295.,
            _ => 18446744073709551615.,
        },
    }
}
fn number(name: &str, key: &str, v: &Value, n: usize, positive: bool) -> Result<Vec<f64>> {
    let x = basic::numbers(v).ok_or_else(|| format!("{name}: {key} must be numeric"))?;
    if x.len() != n
        || x.iter()
            .any(|x| !x.is_finite() || if positive { *x <= 0. } else { *x < 0. })
    {
        return Err(format!("{name}: invalid {key}"));
    }
    Ok(x)
}
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    if a.len() < 2 {
        return Err(format!("{name}: not enough input arguments"));
    }
    if count > if name == "immse" { 1 } else { 2 } {
        return Err(format!("{name}: too many output arguments"));
    }
    let x = read(name, &a[0])?;
    let y = read(name, &a[1])?;
    if x.dims != y.dims {
        return Err(format!("{name}: inputs must have the same size"));
    }
    if x.class != y.class {
        return Err(format!("{name}: inputs must have the same class"));
    }
    if x.len == 0 {
        return Err(format!("{name}: inputs must not be empty"));
    }
    if name == "ssim" {
        return ssim(e, &x, &y, &a[2..], count);
    }
    if name == "multissim" || name == "multissim3" {
        return multissim(e, name, &x, &y, &a[2..], count);
    }
    if name == "immse" && a.len() != 2 {
        return Err("immse: too many input arguments".into());
    }
    if name == "psnr" && a.len() > 3 {
        return Err("psnr: DataFormat is not supported".into());
    }
    let peak = if a.len() == 3 {
        if basic::text(e, &a[2]).is_some() {
            return Err("psnr: DataFormat is not supported".into());
        }
        number(name, "peakval", &a[2], 1, false)?[0]
    } else {
        range(x.class)
    };
    let mut err = 0.;
    let mut signal = 0.;
    match (x.data, y.data) {
        (DataRef::Typed(tx), DataRef::Typed(ty))
            if matches!(tx.class(), NumericClass::Int64 | NumericClass::Uint64) =>
        {
            for i in 0..x.len {
                basic::poll(e, i)?;
                let d = (tx.int(i) - ty.int(i)) as f64;
                let v = ty.real(i);
                err += d * d;
                signal += v * v;
            }
        }
        _ => {
            for i in 0..x.len {
                basic::poll(e, i)?;
                let u = x.get_f64(i);
                let v = y.get_f64(i);
                let d = u - v;
                err += d * d;
                signal += v * v;
            }
        }
    }
    let mse = err / x.len as f64;
    let result = if name == "immse" {
        mse
    } else if err == 0. {
        f64::INFINITY
    } else {
        10. * (peak * peak / mse).log10()
    };
    let mut result = vec![store(x.class, &[1, 1], vec![result])?];
    if count > 1 {
        result.push(store(
            x.class,
            &[1, 1],
            vec![if err == 0. {
                f64::INFINITY
            } else {
                10. * (signal / err).log10()
            }],
        )?);
    }
    Ok(result)
}

// scipy.ndimage's reflect mode is half-sample symmetric.
fn reflect(i: isize, n: usize) -> usize {
    let p = (2 * n) as isize;
    let j = i.rem_euclid(p);
    if j < n as isize {
        j as usize
    } else {
        (p - 1 - j) as usize
    }
}

const TILE_ELEMS: usize = 524_288;

struct TilePlan {
    axis: usize,
    width: usize,
    tiled: bool,
    max_elems: usize,
    max_line: usize,
}

fn plan_tiles(spatial_dims: &[usize], radius: usize) -> Option<TilePlan> {
    let (axis, &axis_len) = spatial_dims.iter().enumerate().max_by_key(|&(_, &d)| d)?;
    let plane = spatial_dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))?;
    let other = plane / axis_len.max(1);
    let halo2 = radius.checked_mul(2)?;
    let width = (TILE_ELEMS / other.max(1))
        .saturating_sub(halo2)
        .max(1)
        .min(axis_len);
    let tiled = width < axis_len;
    let max_axis_tile = if tiled {
        width.checked_add(halo2)?
    } else {
        axis_len
    };
    let max_elems = other.checked_mul(max_axis_tile)?;
    let max_line = spatial_dims
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(max_axis_tile);
    Some(TilePlan {
        axis,
        width,
        tiled,
        max_elems,
        max_line,
    })
}

fn gaussian_axis_inplace(
    e: &Engine,
    data: &mut [f64],
    dims: &[usize],
    axis: usize,
    kernel: &[f64],
    line: &mut [f64],
) -> Result<()> {
    let radius = kernel.len() / 2;
    let r_isize = radius as isize;
    let stride = dims[..axis].iter().product::<usize>();
    let len = dims[axis];
    if len == 0 {
        return Ok(());
    }
    let outer = data.len() / (stride * len);
    let left_end = radius.min(len);
    let inner_end = len.saturating_sub(radius).max(left_end);
    let right_start = inner_end;
    let mut ops = 0usize;
    if stride == 1 {
        for o in 0..outer {
            let base = o * len;
            line[..len].copy_from_slice(&data[base..base + len]);
            let dst = &mut data[base..base + len];
            for (c, out) in dst[..left_end].iter_mut().enumerate() {
                let mut acc = 0.;
                for (k, &w) in kernel.iter().enumerate() {
                    acc += w * line[reflect(c as isize + k as isize - r_isize, len)];
                }
                *out = acc;
            }
            for (c, out) in dst[left_end..inner_end].iter_mut().enumerate() {
                let mut acc = 0.;
                for (k, &w) in kernel.iter().enumerate() {
                    acc += w * line[c + k];
                }
                *out = acc;
            }
            for (offset, out) in dst[right_start..len].iter_mut().enumerate() {
                let c = right_start + offset;
                let mut acc = 0.;
                for (k, &w) in kernel.iter().enumerate() {
                    acc += w * line[reflect(c as isize + k as isize - r_isize, len)];
                }
                *out = acc;
            }
            ops += len;
            if ops >= 8192 {
                e.check_cancel()?;
                ops = 0;
            }
        }
    } else {
        for o in 0..outer {
            let obase = o * stride * len;
            for s in 0..stride {
                let base = obase + s;
                for (c, slot) in line[..len].iter_mut().enumerate() {
                    *slot = data[base + c * stride];
                }
                for c in 0..left_end {
                    let mut acc = 0.;
                    for (k, &w) in kernel.iter().enumerate() {
                        acc += w * line[reflect(c as isize + k as isize - r_isize, len)];
                    }
                    data[base + c * stride] = acc;
                }
                for c in left_end..inner_end {
                    let mut acc = 0.;
                    let start = c - radius;
                    for (k, &w) in kernel.iter().enumerate() {
                        acc += w * line[start + k];
                    }
                    data[base + c * stride] = acc;
                }
                for c in right_start..len {
                    let mut acc = 0.;
                    for (k, &w) in kernel.iter().enumerate() {
                        acc += w * line[reflect(c as isize + k as isize - r_isize, len)];
                    }
                    data[base + c * stride] = acc;
                }
                ops += len;
                if ops >= 8192 {
                    e.check_cancel()?;
                    ops = 0;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn filter_tile_inplace(
    e: &Engine,
    data: &mut [f64],
    tile_dims: &[usize],
    ti: usize,
    tiled: bool,
    core_len: usize,
    kernel: &[f64],
    line: &mut [f64],
) -> Result<()> {
    for ax in 0..tile_dims.len() {
        if !tiled || ax != ti {
            gaussian_axis_inplace(e, data, tile_dims, ax, kernel, line)?;
        }
    }
    if !tiled {
        return Ok(());
    }
    let radius = kernel.len() / 2;
    let stride = tile_dims[..ti].iter().product::<usize>();
    let len = tile_dims[ti];
    let outer = data.len() / (stride * len);
    let mut ops = 0usize;
    if stride == 1 {
        for o in 0..outer {
            let base = o * len;
            line[..len].copy_from_slice(&data[base..base + len]);
            let dst = &mut data[base + radius..base + radius + core_len];
            for (c, out) in dst.iter_mut().enumerate() {
                let mut acc = 0.;
                for (k, &w) in kernel.iter().enumerate() {
                    acc += w * line[c + k];
                }
                *out = acc;
            }
            ops += core_len;
            if ops >= 8192 {
                e.check_cancel()?;
                ops = 0;
            }
        }
    } else {
        for o in 0..outer {
            let obase = o * stride * len;
            for s in 0..stride {
                let base = obase + s;
                for (c, slot) in line[..len].iter_mut().enumerate() {
                    *slot = data[base + c * stride];
                }
                for c in 0..core_len {
                    let mut acc = 0.;
                    for (k, &w) in kernel.iter().enumerate() {
                        acc += w * line[c + k];
                    }
                    data[base + (c + radius) * stride] = acc;
                }
                ops += core_len;
                if ops >= 8192 {
                    e.check_cancel()?;
                    ops = 0;
                }
            }
        }
    }
    Ok(())
}

struct TileBufs {
    mx: Vec<f64>,
    my: Vec<f64>,
    xx: Vec<f64>,
    yy: Vec<f64>,
    xy: Vec<f64>,
    line: Vec<f64>,
}

impl TileBufs {
    fn new(max_elems: usize, max_line: usize) -> Self {
        Self {
            mx: Vec::with_capacity(max_elems),
            my: Vec::with_capacity(max_elems),
            xx: Vec::with_capacity(max_elems),
            yy: Vec::with_capacity(max_elems),
            xy: Vec::with_capacity(max_elems),
            line: vec![0.; max_line],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_tiled_slice(
    e: &Engine,
    spatial_dims: &[usize],
    spatial_strides: &[usize],
    slice_base: usize,
    kernel: &[f64],
    plan: &TilePlan,
    bufs: &mut TileBufs,
    mut read_pair: impl FnMut(usize) -> (f64, f64),
    mut emit: impl FnMut(usize, f64, f64, f64, f64, f64),
) -> Result<()> {
    let m = spatial_dims.len();
    debug_assert!(m == 2 || m == 3);
    let r = kernel.len() / 2;
    let r_isize = r as isize;
    let ti = plan.axis;
    let axis_len = spatial_dims[ti];
    let halo = if plan.tiled { r } else { 0 };
    let mut s = [0usize; 3];
    s[..m].copy_from_slice(&spatial_strides[..m]);
    for c0 in (0..axis_len).step_by(plan.width) {
        let c1 = (c0 + plan.width).min(axis_len);
        let core_len = c1 - c0;
        let halo_len = core_len + 2 * halo;
        let mut tdims = [1usize; 3];
        for j in 0..m {
            tdims[j] = if j == ti { halo_len } else { spatial_dims[j] };
        }
        let tile_elems = tdims[0] * tdims[1] * tdims[2];
        bufs.mx.clear();
        bufs.my.clear();
        bufs.xx.clear();
        bufs.yy.clear();
        bufs.xy.clear();
        let mut ops = 0usize;
        for i2 in 0..tdims[2] {
            let g2 = if plan.tiled && ti == 2 {
                reflect(c0 as isize + i2 as isize - r_isize, axis_len)
            } else {
                i2
            };
            let base2 = slice_base + g2 * s[2];
            for i1 in 0..tdims[1] {
                let g1 = if plan.tiled && ti == 1 {
                    reflect(c0 as isize + i1 as isize - r_isize, axis_len)
                } else {
                    i1
                };
                let base1 = base2 + g1 * s[1];
                for i0 in 0..tdims[0] {
                    let g0 = if plan.tiled && ti == 0 {
                        reflect(c0 as isize + i0 as isize - r_isize, axis_len)
                    } else {
                        i0
                    };
                    let (u, v) = read_pair(base1 + g0 * s[0]);
                    bufs.mx.push(u);
                    bufs.my.push(v);
                    bufs.xx.push(u * u);
                    bufs.yy.push(v * v);
                    bufs.xy.push(u * v);
                }
                ops += tdims[0];
                if ops >= 8192 {
                    e.check_cancel()?;
                    ops = 0;
                }
            }
        }
        debug_assert_eq!(bufs.mx.len(), tile_elems);
        for buf in [
            &mut bufs.mx,
            &mut bufs.my,
            &mut bufs.xx,
            &mut bufs.yy,
            &mut bufs.xy,
        ] {
            filter_tile_inplace(
                e,
                buf,
                &tdims[..m],
                ti,
                plan.tiled,
                core_len,
                kernel,
                &mut bufs.line,
            )?;
        }
        let r0 = if ti == 0 {
            halo..halo + core_len
        } else {
            0..tdims[0]
        };
        let r1 = if ti == 1 {
            halo..halo + core_len
        } else {
            0..tdims[1]
        };
        let r2 = if ti == 2 {
            halo..halo + core_len
        } else {
            0..tdims[2]
        };
        for i2 in r2.clone() {
            let g2 = if ti == 2 { c0 + (i2 - halo) } else { i2 };
            let out2 = slice_base + g2 * s[2];
            for i1 in r1.clone() {
                let g1 = if ti == 1 { c0 + (i1 - halo) } else { i1 };
                let out1 = out2 + g1 * s[1];
                let row_base = tdims[0] * (i1 + tdims[1] * i2);
                for i0 in r0.clone() {
                    let g0 = if ti == 0 { c0 + (i0 - halo) } else { i0 };
                    let idx = row_base + i0;
                    emit(
                        out1 + g0 * s[0],
                        bufs.mx[idx],
                        bufs.my[idx],
                        bufs.xx[idx],
                        bufs.yy[idx],
                        bufs.xy[idx],
                    );
                }
                ops += r0.len();
                if ops >= 8192 {
                    e.check_cancel()?;
                    ops = 0;
                }
            }
        }
    }
    Ok(())
}

fn ssim(
    e: &Engine,
    x: &Source<'_>,
    y: &Source<'_>,
    opts: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    if x.class == Class::Logical {
        return Err("ssim: inputs must be numeric".into());
    }
    if !opts.len().is_multiple_of(2) {
        return Err("ssim: name-value arguments must be paired".into());
    }
    let mut sigma = 1.5;
    let mut l = range(x.class);
    let mut constants = None;
    let mut exp = vec![1., 1., 1.];
    let mut format = None;
    for pair in opts.chunks(2) {
        let key = basic::text(e, &pair[0])
            .ok_or("ssim: option name must be text")?
            .to_ascii_lowercase();
        match key.as_str() {
            "radius" => sigma = number("ssim", "Radius", &pair[1], 1, true)?[0],
            "dynamicrange" => l = number("ssim", "DynamicRange", &pair[1], 1, true)?[0],
            "regularizationconstants" => {
                constants = Some(number(
                    "ssim",
                    "RegularizationConstants",
                    &pair[1],
                    3,
                    false,
                )?)
            }
            "exponents" => exp = number("ssim", "Exponents", &pair[1], 3, false)?,
            "dataformat" => {
                format = Some(
                    basic::text(e, &pair[1])
                        .ok_or("ssim: DataFormat must be text")?
                        .to_ascii_uppercase(),
                )
            }
            _ => return Err(format!("ssim: unknown option {key}")),
        }
    }
    let mut dims = x.dims.clone();
    while dims.len() < 2 {
        dims.push(1);
    }
    let axes: Vec<usize> = if let Some(f) = format.as_deref() {
        let labels: Vec<char> = f.chars().collect();
        if labels.len() != dims.len()
            || labels.iter().any(|c| !matches!(c, 'S' | 'C' | 'B'))
            || labels.iter().filter(|&&c| c == 'C').count() > 1
            || labels.iter().filter(|&&c| c == 'B').count() > 1
        {
            return Err("ssim: invalid DataFormat".into());
        }
        let a: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter_map(|(i, &c)| if c == 'S' { Some(i) } else { None })
            .collect();
        if a.len() < 2 || a.len() > 3 {
            return Err("ssim: DataFormat requires two or three spatial dimensions".into());
        }
        a
    } else if dims.len() <= 3 {
        (0..dims.len()).collect()
    } else {
        return Err("ssim: unsupported image dimensions without DataFormat".into());
    };
    let radius = (3.5 * sigma + 0.5).floor();
    if radius > 100. {
        return Err("ssim: Radius exceeds work limit".into());
    }
    let radius_u = radius as usize;
    let radius = radius as isize;
    let spatial_dims: Vec<usize> = axes.iter().map(|&ax| dims[ax]).collect();
    let plan = plan_tiles(&spatial_dims, radius_u).ok_or("ssim: workspace overflow")?;
    let mut sdims = dims.clone();
    for &axis in &axes {
        sdims[axis] = 1;
    }
    let num_slices: usize = sdims.iter().product();
    let map_elems = if count > 1 { x.len } else { 0 };
    let scratch_elems = plan
        .max_elems
        .checked_mul(5)
        .and_then(|n| n.checked_add(plan.max_line))
        .and_then(|n| n.checked_add(map_elems))
        .and_then(|n| n.checked_add(num_slices))
        .ok_or("ssim: workspace overflow")?;
    let scratch_bytes = scratch_elems
        .checked_mul(8)
        .ok_or("ssim: workspace overflow")?;
    admit_scratch(e, "ssim", scratch_bytes)?;

    let mut k: Vec<f64> = (-radius..=radius)
        .map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp())
        .collect();
    let sum: f64 = k.iter().sum();
    for v in &mut k {
        *v /= sum;
    }
    let c = constants.unwrap_or_else(|| {
        vec![
            (0.01 * l).powi(2),
            (0.03 * l).powi(2),
            (0.03 * l).powi(2) / 2.,
        ]
    });
    let frac_exp = exp.iter().any(|v| v.fract() != 0.);
    let mut strides = Vec::with_capacity(dims.len());
    let mut acc_stride = 1usize;
    for &d in &dims {
        strides.push(acc_stride);
        acc_stride *= d;
    }
    let spatial_strides: Vec<usize> = axes.iter().map(|&ax| strides[ax]).collect();
    let non_spatial: Vec<usize> = (0..dims.len()).filter(|d| !axes.contains(d)).collect();
    let plane: usize = spatial_dims.iter().product();
    let mut scores = vec![0.; num_slices];
    let mut map = if count > 1 {
        vec![0.; x.len]
    } else {
        Vec::new()
    };
    let mut bufs = TileBufs::new(plan.max_elems, plan.max_line);
    for (slice_idx, score_slot) in scores.iter_mut().enumerate() {
        let mut rem = slice_idx;
        let mut slice_base = 0usize;
        for &d in &non_spatial {
            let coord = rem % dims[d];
            rem /= dims[d];
            slice_base += coord * strides[d];
        }
        let mut sum_val = 0.;
        run_tiled_slice(
            e,
            &spatial_dims,
            &spatial_strides,
            slice_base,
            &k,
            &plan,
            &mut bufs,
            |idx| (x.get_f64(idx), y.get_f64(idx)),
            |out_idx, mx, my, xx, yy, xy| {
                let vx = (xx - mx * mx).max(0.);
                let vy = (yy - my * my).max(0.);
                let cov = xy - mx * my;
                let terms = [
                    (2. * mx * my + c[0]) / (mx * mx + my * my + c[0]),
                    (2. * (vx * vy).sqrt() + c[1]) / (vx + vy + c[1]),
                    (cov + c[2]) / ((vx * vy).sqrt() + c[2]),
                ];
                let mut v = 1.;
                for j in 0..3 {
                    let t = if frac_exp { terms[j].max(0.) } else { terms[j] };
                    v *= t.powf(exp[j]);
                }
                sum_val += v;
                if count > 1 {
                    map[out_idx] = v;
                }
            },
        )?;
        *score_slot = sum_val / plane as f64;
    }
    let mut out = vec![store(x.class, &sdims, scores)?];
    if count > 1 {
        out.push(store(x.class, &dims, map)?);
    }
    Ok(out)
}

// MS-SSIM after Wang, Simoncelli and Bovik (2003), eq. 7 with C3 = C2/2: the contrast-structure
// mean of every scale and the luminance only at the coarsest one. Per-scale means below zero
// count as 0 so fractional weights stay real.
fn multissim(
    e: &Engine,
    name: &str,
    x: &Source<'_>,
    y: &Source<'_>,
    opts: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    let out_class = match x.class {
        Class::Double => Class::Double,
        Class::Typed(
            NumericClass::Single | NumericClass::Int16 | NumericClass::Uint8 | NumericClass::Uint16,
        ) => Class::Typed(NumericClass::Single),
        _ => {
            return Err(format!(
                "{name}: inputs must be single, double, int16, uint8 or uint16"
            ));
        }
    };
    if !opts.len().is_multiple_of(2) {
        return Err(format!("{name}: name-value arguments must be paired"));
    }
    let mut scales = 5usize;
    let mut weights = None;
    let mut sigma = 1.5;
    let mut size = None;
    let mut l = range(x.class);
    let mut k = vec![0.01, 0.03];
    for pair in opts.chunks(2) {
        let key = basic::text(e, &pair[0])
            .ok_or_else(|| format!("{name}: option name must be text"))?
            .to_ascii_lowercase();
        match key.as_str() {
            "numscales" => {
                let v = number(name, "NumScales", &pair[1], 1, true)?[0];
                if v.fract() != 0. || v > 64. {
                    return Err(format!("{name}: NumScales must be a positive integer"));
                }
                scales = v as usize;
            }
            "scaleweights" => {
                let w = basic::numbers(&pair[1])
                    .ok_or_else(|| format!("{name}: ScaleWeights must be numeric"))?;
                if w.is_empty() || w.iter().any(|v| !v.is_finite() || *v <= 0.) {
                    return Err(format!(
                        "{name}: ScaleWeights must be a vector of positive numbers"
                    ));
                }
                weights = Some(w);
            }
            "sigma" => sigma = number(name, "Sigma", &pair[1], 1, true)?[0],
            "filtersize" => {
                let v = number(name, "FilterSize", &pair[1], 1, true)?[0];
                if v.fract() != 0. || v % 2. != 1. {
                    return Err(format!("{name}: FilterSize must be a positive odd integer"));
                }
                size = Some(v);
            }
            "dynamicrange" => l = number(name, "DynamicRange", &pair[1], 1, true)?[0],
            "k" => k = number(name, "K", &pair[1], 2, false)?,
            _ => return Err(format!("{name}: unknown option {key}")),
        }
    }
    // fspecial('gaussian',[1 NumScales],1), normalized to sum 1.
    let mut w = weights.unwrap_or_else(|| {
        let centre = (scales as f64 - 1.) / 2.;
        let mut h: Vec<f64> = (0..scales)
            .map(|i| (-0.5 * (i as f64 - centre).powi(2)).exp())
            .collect();
        let peak = h.iter().cloned().fold(0., f64::max);
        for v in &mut h {
            if *v < f64::EPSILON * peak {
                *v = 0.;
            }
        }
        h
    });
    if w.len() != scales {
        return Err(format!(
            "{name}: ScaleWeights must have NumScales ({scales}) elements"
        ));
    }
    let peak = w.iter().copied().fold(0., f64::max);
    if peak > 0. {
        for v in &mut w {
            *v /= peak;
        }
    }
    let total: f64 = w.iter().sum();
    for v in &mut w {
        *v /= total;
    }
    let spatial = if name == "multissim" { 2 } else { 3 };
    let axes: Vec<usize> = (0..spatial).collect();
    let mut dims = x.dims.clone();
    while dims.len() < spatial {
        dims.push(1);
    }
    for &axis in &axes {
        if scales > usize::BITS as usize || dims[axis] < 1usize << (scales - 1) {
            return Err(format!(
                "{name}: image is too small for {scales} scales; each spatial dimension must be at least 2^(NumScales-1)"
            ));
        }
    }
    let radius = match size {
        Some(s) => (s - 1.) / 2.,
        None => (3.5 * sigma + 0.5).floor(),
    };
    if radius > 100. {
        return Err(format!("{name}: filter size exceeds work limit"));
    }
    let radius_u = radius as usize;
    let radius = radius as isize;
    let mut kernel: Vec<f64> = (-radius..=radius)
        .map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp())
        .collect();
    let sum: f64 = kernel.iter().sum();
    for v in &mut kernel {
        *v /= sum;
    }
    let mut level = dims.clone();
    let mut level_dims = Vec::with_capacity(scales);
    let mut pyramid_elems = 0usize;
    for _ in 0..scales {
        level_dims.push(level.clone());
        let n = level
            .iter()
            .try_fold(1usize, |a, &b| a.checked_mul(b))
            .ok_or_else(|| format!("{name}: workspace overflow"))?;
        pyramid_elems = pyramid_elems
            .checked_add(n)
            .ok_or_else(|| format!("{name}: workspace overflow"))?;
        for &axis in &axes {
            level[axis] = level[axis].div_ceil(2);
        }
    }
    let plane: usize = dims[..spatial].iter().product();
    let slices: usize = dims[spatial..].iter().product();
    let plan0 = plan_tiles(&dims[..spatial], radius_u)
        .ok_or_else(|| format!("{name}: workspace overflow"))?;
    let maps_elems = if count > 1 { pyramid_elems } else { 0 };
    // `halve` builds its first-axis output while its input is still live.
    let halve_elems = if scales > 1 {
        plane / dims[0].max(1) * dims[0].div_ceil(2)
    } else {
        0
    };
    let scratch_elems = plane
        .checked_mul(2)
        .and_then(|n| n.checked_add(halve_elems))
        .and_then(|n| n.checked_add(plan0.max_elems.checked_mul(5)?))
        .and_then(|n| n.checked_add(plan0.max_line))
        .and_then(|n| n.checked_add(slices))
        .and_then(|n| n.checked_add(maps_elems))
        .ok_or_else(|| format!("{name}: workspace overflow"))?;
    let scratch_bytes = scratch_elems
        .checked_mul(8)
        .ok_or_else(|| format!("{name}: workspace overflow"))?;
    admit_scratch(e, name, scratch_bytes)?;

    let c = [(k[0] * l).powi(2), (k[1] * l).powi(2)];
    let mut score = vec![1.; slices];
    let mut map_bufs: Vec<Vec<f64>> = if count > 1 {
        level_dims
            .iter()
            .map(|d| vec![0.; d.iter().product::<usize>()])
            .collect()
    } else {
        Vec::new()
    };
    let mut bufs = TileBufs::new(plan0.max_elems, plan0.max_line);
    for (s, score_slot) in score.iter_mut().enumerate() {
        let base = s * plane;
        let mut a = Vec::with_capacity(plane);
        let mut b = Vec::with_capacity(plane);
        for i in 0..plane {
            basic::poll(e, i)?;
            a.push(x.get_f64(base + i));
            b.push(y.get_f64(base + i));
        }
        let mut cur_dims = dims[..spatial].to_vec();
        for (j, &weight) in w.iter().enumerate() {
            let last = j + 1 == scales;
            let cur_plane: usize = cur_dims.iter().product();
            let mut cur_strides = Vec::with_capacity(spatial);
            let mut acc_stride = 1usize;
            for &d in &cur_dims {
                cur_strides.push(acc_stride);
                acc_stride *= d;
            }
            let plan = plan_tiles(&cur_dims, radius_u)
                .ok_or_else(|| format!("{name}: workspace overflow"))?;
            let mut sum_val = 0.;
            let map_slice = if count > 1 {
                Some(&mut map_bufs[j][s * cur_plane..(s + 1) * cur_plane])
            } else {
                None
            };
            let mut map_slice = map_slice;
            run_tiled_slice(
                e,
                &cur_dims,
                &cur_strides,
                0,
                &kernel,
                &plan,
                &mut bufs,
                |idx| (a[idx], b[idx]),
                |out_idx, mx, my, xx, yy, xy| {
                    let vx = (xx - mx * mx).max(0.);
                    let vy = (yy - my * my).max(0.);
                    let cov = xy - mx * my;
                    let mut v = (2. * cov + c[1]) / (vx + vy + c[1]);
                    if last {
                        v *= (2. * mx * my + c[0]) / (mx * mx + my * my + c[0]);
                    }
                    sum_val += v;
                    if let Some(dst) = map_slice.as_deref_mut() {
                        dst[out_idx] = v;
                    }
                },
            )?;
            let mean = sum_val / cur_plane as f64;
            let mean = if mean < 0. { 0. } else { mean };
            *score_slot *= mean.powf(weight);
            if !last {
                a = halve(e, a, &cur_dims, &axes)?;
                b = halve(e, b, &cur_dims, &axes)?;
                for d in &mut cur_dims {
                    *d = d.div_ceil(2);
                }
            }
        }
    }
    let mut sdims = dims.clone();
    for d in &mut sdims[..spatial] {
        *d = 1;
    }
    let mut out = vec![store(out_class, &sdims, score)?];
    if count > 1 {
        let mut maps = Vec::with_capacity(scales);
        for (d, buf) in level_dims.iter().zip(map_bufs) {
            maps.push(Arc::new(store(out_class, d, buf)?.array(&e.cancel)?));
        }
        out.push(Value::Container(Array::Cell(
            crate::CellArray::from_shared(1, maps.len(), maps, &e.cancel)?,
        )));
    }
    Ok(out)
}
// Low-pass and factor-2 downsampling: mean of each pair along every spatial axis, the last
// sample repeated when the length is odd (2x2 or 2x2x2 block mean).
fn halve(e: &Engine, mut data: Vec<f64>, dims: &[usize], axes: &[usize]) -> Result<Vec<f64>> {
    let mut dims = dims.to_vec();
    for &axis in axes {
        let stride = dims[..axis].iter().product::<usize>();
        let len = dims[axis];
        let half = len.div_ceil(2);
        let outer = data.len() / (stride * len);
        let mut out = Vec::with_capacity(stride * half * outer);
        for o in 0..outer {
            for p in 0..half {
                let base = o * stride * len;
                let i0 = base + 2 * p * stride;
                let i1 = base + (2 * p + 1).min(len - 1) * stride;
                for s in 0..stride {
                    basic::poll(e, out.len())?;
                    out.push((data[i0 + s] + data[i1 + s]) / 2.);
                }
            }
        }
        dims[axis] = half;
        data = out;
    }
    Ok(data)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_metrics` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_metrics, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_metrics::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_metrics::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
