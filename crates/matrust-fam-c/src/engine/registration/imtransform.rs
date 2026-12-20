//! Legacy array/image inverse resampling, clean-room from public API text.
//! Pixel centres are one based. Cubic is Keys convolution (a=-1/2), rather
//! than SciPy's prefiltered cubic B-spline; see the independent reference.
use super::super::{Engine, Execution, Value};
use crate::{
    Array, Complex64 as C, ComplexMatrix, FunctionHandle, LogicalMatrix, Matrix, Result,
    StructArray, TypedArray,
};

const MAX_DIMS: usize = 32;
const MAX_TAPS: usize = 4096;
const MAX_WORK: usize = 256 * 1024 * 1024;
const BLOCK: usize = 4096;

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "imtransform" | "tformarray" | "matrustResampleSeparable"
    )
}
pub(super) fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    n: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    super::max_outputs(n, if name == "imtransform" { 3 } else { 1 })?;
    if name == "imtransform" {
        return image(e, a, out);
    }
    Ok(vec![if name == "tformarray" {
        array(e, a, out)?
    } else {
        separable(e, a, out)?
    }])
}
fn num(v: &Value) -> Result<Matrix> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.clone()),
        _ => Err("legacy resampling: expected real double parameters".into()),
    }
}
fn numeric(e: &Engine, v: &Value) -> Result<Array> {
    let a = v.clone().array(&e.cancel)?;
    if !matches!(
        a,
        Array::Numeric(_) | Array::Complex(_) | Array::Typed(_) | Array::Logical(_)
    ) {
        return Err("legacy resampling: expected a dense numeric or logical array".into());
    }
    Ok(a)
}
fn at(a: &Array, i: usize) -> C {
    match a {
        Array::Numeric(m) => C::new(m.data()[i], 0.),
        Array::Complex(m) => m.data()[i],
        Array::Typed(m) => C::new(m.real(i), 0.),
        Array::Logical(m) => C::new(f64::from(m.data()[i]), 0.),
        _ => unreachable!(),
    }
}
fn structure(v: &Value) -> Result<&StructArray> {
    match v {
        Value::Container(Array::Struct(s)) if s.len() == 1 => Ok(s),
        _ => Err("legacy resampling: expected a scalar RESAMPLER struct".into()),
    }
}
fn field<'a>(s: &'a StructArray, name: &str) -> Result<&'a Array> {
    Ok(s.get(
        s.field_index(name)
            .ok_or_else(|| format!("legacy resampling: missing field {name}"))?,
        0,
    )?
    .as_ref())
}
fn text(e: &Engine, v: &Value) -> Result<String> {
    super::text_arg(e, v)
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| "legacy resampling: expected text".into())
}
fn ints(v: &Value, what: &str, max: usize) -> Result<Vec<usize>> {
    let m = num(v)?;
    if m.is_nd()
        || m.rows() != 1
        || m.is_empty()
        || m.len() > MAX_DIMS
        || m.data()
            .iter()
            .any(|x| !x.is_finite() || *x < 1. || *x > max as f64 || x.fract() != 0.)
    {
        return Err(format!(
            "legacy resampling: {what} must be a row vector of bounded positive integers"
        ));
    }
    Ok(m.data().iter().map(|x| *x as usize).collect())
}
fn dims(v: &Value, what: &str) -> Result<Vec<usize>> {
    let d = ints(v, what, MAX_DIMS)?;
    if d.iter().enumerate().any(|(i, x)| d[..i].contains(x)) {
        return Err(format!(
            "legacy resampling: {what} dimensions must be unique"
        ));
    }
    Ok(d.into_iter().map(|x| x - 1).collect())
}
fn vector(v: &[usize]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        v.len(),
        v.iter().map(|x| *x as f64).collect(),
    )?))
}
fn empty_arg(v: &Value) -> bool {
    matches!(v, Value::Matrix(m) | Value::Container(Array::Numeric(m)) if m.is_empty())
}
fn empty() -> Result<Value> {
    Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?))
}
fn len(d: &[usize]) -> Result<usize> {
    if d.len() > MAX_DIMS || d.iter().any(|x| *x > crate::matrix::MAX_ELEMENTS) {
        return Err("legacy resampling: dimension limit exceeded".into());
    }
    let n = d
        .iter()
        .try_fold(1usize, |n, x| n.checked_mul(*x))
        .ok_or("legacy resampling: dimensions overflow")?;
    if n > crate::matrix::MAX_ELEMENTS {
        return Err("legacy resampling: output or map element limit exceeded".into());
    }
    Ok(n)
}
fn admit(e: &Engine, elements: usize, map: usize) -> Result<()> {
    let bytes = elements
        .checked_mul(48)
        .and_then(|n| map.checked_mul(16).and_then(|m| n.checked_add(m)))
        .and_then(|n| n.checked_add(BLOCK * MAX_DIMS * 32));
    if bytes.is_none_or(|n| {
        n > super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
    }) {
        return Err("legacy resampling: output or workspace memory limit exceeded".into());
    }
    Ok(())
}
fn strides(d: &[usize]) -> Vec<usize> {
    let mut n = 1;
    d.iter()
        .map(|x| {
            let s = n;
            n *= x;
            s
        })
        .collect()
}
fn sub(mut i: usize, d: &[usize]) -> Vec<usize> {
    d.iter()
        .map(|x| {
            let c = if *x == 0 { 0 } else { i % x };
            i = if *x == 0 { 0 } else { i / x };
            c
        })
        .collect()
}
/// Nontransform dimensions retain their order while transform dimensions may
/// move, disappear, or be introduced (dimension-changing custom TFORMs).
fn layout(
    ad: &[usize],
    ta: &[usize],
    tb: &[usize],
    size: &[usize],
) -> Result<(Vec<usize>, Vec<usize>, Vec<usize>)> {
    if size.len() != tb.len() {
        return Err("tformarray: tsize_B length must match tdims_B".into());
    }
    let na = ad.len().max(ta.iter().max().map_or(0, |d| d + 1));
    let rest: Vec<_> = (0..na).filter(|d| !ta.contains(d)).collect();
    let nb = (rest.len() + tb.len())
        .max(tb.iter().max().map_or(0, |d| d + 1))
        .max(2);
    if nb > MAX_DIMS {
        return Err("tformarray: output dimension limit exceeded".into());
    }
    let free: Vec<_> = (0..nb)
        .filter(|d| !tb.contains(d))
        .take(rest.len())
        .collect();
    let mut bd = vec![1; nb];
    for (&d, &n) in tb.iter().zip(size) {
        bd[d] = n;
    }
    for (&d, &b) in rest.iter().zip(&free) {
        bd[b] = ad.get(d).copied().unwrap_or(1);
    }
    len(&bd)?;
    Ok((bd, rest, free))
}
fn resampler(r: &Value, n: usize) -> Result<FunctionHandle> {
    let r = structure(r)?;
    let nd = num(&Value::Container(field(r, "ndims")?.clone()))?;
    if nd.len() != 1 || (nd.data()[0] != f64::INFINITY && nd.data()[0] != n as f64) {
        return Err(
            "legacy resampling: RESAMPLER ndims must match input transform dimensions".into(),
        );
    }
    match field(r, "resamp_fcn")? {
        Array::Handle(h) => Ok(h.clone()),
        _ => Err("legacy resampling: resamp_fcn must be a function handle".into()),
    }
}
/// Build input-coordinate map in bounded callback batches; invoke R through
/// its ordinary function handle so its public resamp_fcn is executable.
fn array(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let [input, t, r, ta, tb, size, map, fill] = a else {
        return Err("tformarray: expected eight arguments".into());
    };
    let input = numeric(e, input)?;
    if input.is_empty() {
        return Err("tformarray: input array must be nonempty".into());
    }
    let (ta, tb) = (dims(ta, "tdims_A")?, dims(tb, "tdims_B")?);
    let transform = !empty_arg(t);
    if transform {
        let (ni, no) = super::maketform::metadata(super::maketform::tstruct(t)?)?;
        if ni != ta.len() || no != tb.len() {
            return Err("tformarray: TFORM dimensions must match tdims_A and tdims_B".into());
        }
    } else if empty_arg(map) && ta.len() != tb.len() {
        return Err(
            "tformarray: empty T requires matching transform dimensions without tmap_B".into(),
        );
    }
    let h = resampler(r, ta.len())?;
    let (size, map) = if empty_arg(map) {
        (ints(size, "tsize_B", crate::matrix::MAX_ELEMENTS)?, None)
    } else {
        if !empty_arg(size) {
            return Err("tformarray: tsize_B must be [] when tmap_B is supplied".into());
        }
        let m = num(map)?;
        let mut md = m.dims().into_owned();
        let nc = if transform { tb.len() } else { ta.len() };
        // Trailing singleton coordinate axes can be elided by array storage.
        md.resize(tb.len() + 1, 1);
        if m.dims().len() > tb.len() + 1 || md[tb.len()] != nc {
            return Err("tformarray: tmap_B coordinate dimension mismatch".into());
        }
        let sz = md[..tb.len()].to_vec();
        if sz.contains(&0) {
            return Err("tformarray: tmap_B grid must be nonempty".into());
        }
        (sz, Some(m))
    };
    let (bd, _, _) = layout(input.dims().as_ref(), &ta, &tb, &size)?;
    let points = len(&size)?;
    let map_len = points
        .checked_mul(ta.len())
        .ok_or("tformarray: map overflow")?;
    Matrix::checked_len(points, ta.len())?;
    admit(e, len(&bd)?, map_len)?;
    let mut mapped = vec![0.; map_len];
    for start in (0..points).step_by(BLOCK) {
        e.check_cancel()?;
        let n = (points - start).min(BLOCK);
        let nc = if transform { tb.len() } else { ta.len() };
        let mut q = vec![0.; n * nc];
        for p in 0..n {
            let c = sub(start + p, &size);
            for k in 0..nc {
                q[p + k * n] = if let Some(m) = &map {
                    m.data()[start + p + k * points]
                } else {
                    c[k] as f64 + 1.
                };
            }
        }
        let q = Matrix::from_column_vec(n, nc, q)?;
        let q = if transform {
            super::maketform::apply(e, t, q, false, out)?
        } else {
            q
        };
        for k in 0..ta.len() {
            mapped[start + k * points..start + n + k * points]
                .copy_from_slice(&q.data()[k * n..(k + 1) * n]);
        }
    }
    let map = Value::Matrix(Matrix::from_column_vec(points, ta.len(), mapped)?);
    let args = vec![
        Value::Container(input.clone()),
        map,
        vector(&ta.iter().map(|x| x + 1).collect::<Vec<_>>())?,
        vector(&tb.iter().map(|x| x + 1).collect::<Vec<_>>())?,
        vector(input.dims().as_ref())?,
        vector(&bd)?,
        fill.clone(),
        r.clone(),
    ];
    let mut result = e.call_handle(&h, args, 1, None, out)?;
    if result.len() != 1 {
        return Err("tformarray: resampler must return one array".into());
    }
    let result = result.remove(0);
    let mut expected = bd;
    while expected.len() > 2 && expected.last() == Some(&1) {
        expected.pop();
    }
    if result.dims().as_ref() != expected {
        return Err("tformarray: resampler returned wrong output shape".into());
    }
    Ok(result)
}

#[derive(Clone)]
enum Kernel {
    Nearest,
    Linear,
    Cubic,
    Table(f64, Matrix),
    Callback(f64, FunctionHandle),
}
impl Kernel {
    fn width(&self) -> f64 {
        match self {
            Self::Nearest => 0.5,
            Self::Linear => 1.,
            Self::Cubic => 2.,
            Self::Table(w, _) | Self::Callback(w, _) => *w,
        }
    }
    fn taps(&self) -> usize {
        if matches!(self, Self::Nearest) {
            1
        } else {
            (2. * self.width()).ceil() as usize + 1
        }
    }
}
fn kernel(e: &Engine, a: &Array) -> Result<Kernel> {
    if let Ok(s) = text(e, &Value::Container(a.clone())) {
        return match s.as_str() {
            "nearest" => Ok(Kernel::Nearest),
            "linear" => Ok(Kernel::Linear),
            "cubic" => Ok(Kernel::Cubic),
            _ => Err("legacy resampling: unknown interpolant".into()),
        };
    }
    if let Array::Cell(c) = a
        && c.len() == 2
        && let Array::Numeric(w) = c.get_linear(0)?.as_ref()
    {
        if w.len() != 1 || !w.data()[0].is_finite() || w.data()[0] <= 0. || w.data()[0] > 32. {
            return Err("legacy resampling: custom kernel half width must be in (0,32]".into());
        }
        return match c.get_linear(1)?.as_ref() {
            Array::Handle(h) => Ok(Kernel::Callback(w.data()[0], h.clone())),
            Array::Numeric(m)
                if !m.is_nd()
                    && (m.rows() == 1 || m.cols() == 1)
                    && m.len() >= 2
                    && m.data().iter().all(|x| x.is_finite()) =>
            {
                Ok(Kernel::Table(w.data()[0], m.clone()))
            }
            _ => Err("legacy resampling: invalid custom kernel".into()),
        };
    }
    Err("legacy resampling: invalid interpolant".into())
}
fn kernels(e: &Engine, r: &Value, n: usize) -> Result<(Vec<Kernel>, String)> {
    resampler(r, n)?;
    let s = structure(r)?;
    let pad = text(e, &Value::Container(field(s, "padmethod")?.clone()))?;
    if !["bound", "fill", "replicate", "circular", "symmetric"].contains(&pad.as_str()) {
        return Err("legacy resampling: unknown padmethod".into());
    }
    let data = structure(&Value::Container(field(s, "rdata")?.clone()))?.clone();
    let spec = field(&data, "interpolant")?;
    if let Ok(k) = kernel(e, spec) {
        return Ok((vec![k; n], pad));
    }
    if let Array::Cell(c) = spec
        && c.len() == n
        && (c.rows() == 1 || c.cols() == 1)
    {
        return Ok((
            (0..n)
                .map(|i| kernel(e, c.get_linear(i)?.as_ref()))
                .collect::<Result<Vec<_>>>()?,
            pad,
        ));
    }
    Err("legacy resampling: interpolant count must match transform dimensions (custom half width at most 32)".into())
}
fn weights(e: &mut Engine, k: &Kernel, x: f64, out: &mut Execution) -> Result<Vec<(f64, f64)>> {
    if matches!(k, Kernel::Nearest) {
        return Ok(vec![((x + 0.5).floor(), 1.)]);
    }
    let w = k.width();
    let first = (x - w).ceil();
    let count = ((x + w).floor() - first + 1.).max(0.) as usize;
    let mut distances = Vec::with_capacity(count);
    for i in 0..count {
        distances.push((x - (first + i as f64)).abs());
    }
    let values = match k {
        Kernel::Callback(_, h) => {
            let result = e.call_handle(
                h,
                vec![Value::Matrix(Matrix::from_column_vec(
                    1,
                    count,
                    distances.clone(),
                )?)],
                1,
                None,
                out,
            )?;
            let m = num(result
                .first()
                .ok_or("legacy resampling: kernel callback returned no result")?)?;
            if m.len() != count || m.data().iter().any(|x| !x.is_finite()) {
                return Err("legacy resampling: kernel callback must return finite weights of the same size".into());
            }
            m.data().to_vec()
        }
        _ => distances
            .iter()
            .map(|&d| match k {
                Kernel::Linear => (1. - d).max(0.),
                Kernel::Cubic => {
                    if d <= 1. {
                        (1.5 * d - 2.5) * d * d + 1.
                    } else if d < 2. {
                        ((-0.5 * d + 2.5) * d - 4.) * d + 2.
                    } else {
                        0.
                    }
                }
                Kernel::Table(w, m) => {
                    let u = (d / w * (m.len() - 1) as f64).clamp(0., (m.len() - 1) as f64);
                    let i = (u.floor() as usize).min(m.len() - 2);
                    m.data()[i] + (u - i as f64) * (m.data()[i + 1] - m.data()[i])
                }
                _ => unreachable!(),
            })
            .collect(),
    };
    Ok(values
        .into_iter()
        .enumerate()
        .filter_map(|(i, w)| (w != 0.).then_some((first + i as f64, w)))
        .collect())
}
fn index(i: f64, n: usize, pad: &str) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let z = i - 1.;
    if z >= 0. && z < n as f64 {
        return Some(z as usize);
    }
    match pad {
        "replicate" | "bound" => Some(if z < 0. { 0 } else { n - 1 }),
        "circular" => Some(z.rem_euclid(n as f64) as usize),
        "symmetric" => {
            let j = z.rem_euclid(2. * n as f64) as usize;
            Some(if j < n { j } else { 2 * n - 1 - j })
        }
        _ => None,
    }
}
fn store(e: &Engine, input: &Array, d: &[usize], data: Vec<C>) -> Result<Value> {
    let (rows, cols) = (d[0], d[1..].iter().product());
    Ok(match input {
        Array::Complex(m) => {
            let z = ComplexMatrix::from_column_vec(rows, cols, data, &e.cancel)?.with_dims(d)?;
            Value::Complex(if m.is_single() {
                z.cast_single(&e.cancel)?
            } else {
                z
            })
        }
        Array::Numeric(_) => Value::Matrix(
            Matrix::from_column_vec(rows, cols, data.into_iter().map(|x| x.re).collect())?
                .with_dims(d)?,
        ),
        Array::Typed(t) => Value::Container(Array::Typed(
            TypedArray::from_reals(t.class(), rows, cols, data.into_iter().map(|x| x.re))?
                .with_dims(d)?,
        )),
        Array::Logical(_) => Value::Logical(
            LogicalMatrix::from_column_vec(
                rows,
                cols,
                data.into_iter().map(|x| u8::from(x.re >= 0.5)).collect(),
                &e.cancel,
            )?
            .with_dims(d)?,
        ),
        _ => unreachable!(),
    })
}
/// Executable RESAMPLER callback: B=f(A,M,tdims_A,tdims_B,fsize_A,fsize_B,F,R).
fn separable(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let [input, map, ta, tb, fa, fb, fill, r] = a else {
        return Err(
            "matrustResampleSeparable: expected A,M,tdims_A,tdims_B,fsize_A,fsize_B,F,R".into(),
        );
    };
    let input = numeric(e, input)?;
    let map = num(map)?;
    let (ta, tb) = (dims(ta, "tdims_A")?, dims(tb, "tdims_B")?);
    let fa = ints(fa, "fsize_A", crate::matrix::MAX_ELEMENTS)?;
    let mut bd = ints(fb, "fsize_B", crate::matrix::MAX_ELEMENTS)?;
    bd.resize(bd.len().max(2), 1);
    let mut ad = input.dims().into_owned();
    ad.resize(ad.len().max(ta.iter().max().unwrap() + 1), 1);
    if fa.len() > ad.len() && fa[ad.len()..].iter().any(|n| *n != 1) {
        return Err("legacy resampling: full array sizes do not match dimensions".into());
    }
    let mut declared = fa;
    declared.resize(ad.len(), 1);
    if declared != ad || tb.iter().any(|d| *d >= bd.len()) {
        return Err("legacy resampling: full array sizes do not match dimensions".into());
    }
    let size: Vec<_> = tb.iter().map(|d| bd[*d]).collect();
    let (expected, rest, free) = layout(&ad, &ta, &tb, &size)?;
    let mut actual = bd.clone();
    let mut expected = expected;
    let nd = actual.len().max(expected.len());
    actual.resize(nd, 1);
    expected.resize(nd, 1);
    if actual != expected {
        return Err("legacy resampling: nontransform dimensions must be carried through".into());
    }
    let points = len(&size)?;
    if map.len() != points * ta.len() {
        return Err("legacy resampling: map coordinate count mismatch".into());
    }
    let total = len(&bd)?;
    admit(e, total, map.len())?;
    let (ks, pad) = kernels(e, r, ta.len())?;
    let work = ks
        .iter()
        .try_fold(1usize, |v, k| v.checked_mul(k.taps()))
        .ok_or("legacy resampling: kernel work overflow")?;
    if work > MAX_TAPS || total.checked_mul(work).is_none_or(|v| v > MAX_WORK) {
        return Err("legacy resampling: interpolation work limit exceeded".into());
    }
    let f = numeric(e, fill)?;
    let fd = f.dims();
    if !matches!(input, Array::Complex(_)) && matches!(f, Array::Complex(_)) {
        return Err("legacy resampling: complex fill requires a complex input".into());
    }
    if f.len() > 1
        && (0..fd.len().max(rest.len())).any(|j| {
            let dim = fd.get(j).copied().unwrap_or(1);
            dim != 1 && dim != rest.get(j).map_or(1, |k| ad[*k])
        })
    {
        return Err(
            "legacy resampling: fill shape must broadcast across nontransform dimensions".into(),
        );
    }
    let ast = strides(&ad);
    let bst = strides(&bd);
    let fst = strides(&fd);
    let channels: Vec<_> = rest.iter().map(|d| ad[*d]).collect();
    let planes = len(&channels)?;
    let mut result = vec![C::new(0., 0.); total];
    for p in 0..points {
        if p % 256 == 0 {
            e.check_cancel()?;
        }
        let bc = sub(p, &size);
        let base_b: usize = tb.iter().zip(&bc).map(|(d, c)| bst[*d] * c).sum();
        let q: Vec<_> = (0..ta.len()).map(|k| map.data()[p + k * points]).collect();
        let outside = q.iter().zip(&ta).any(|(x, d)| {
            !x.is_finite()
                || ad[*d] == 0
                || (pad == "bound" && (*x < 0.5 || *x >= ad[*d] as f64 + 0.5))
        });
        let mut taps = vec![(Some(0usize), 1.)];
        if !outside {
            for k in 0..ta.len() {
                // Reduce huge periodic coordinates before enumerating taps.
                let x = match pad.as_str() {
                    "circular" => 1. + (q[k] - 1.).rem_euclid(ad[ta[k]] as f64),
                    "symmetric" => 1. + (q[k] - 1.).rem_euclid(2. * ad[ta[k]] as f64),
                    "replicate" => q[k].clamp(1. - ks[k].width(), ad[ta[k]] as f64 + ks[k].width()),
                    _ => q[k],
                };
                if pad == "fill" && (x < 1. - ks[k].width() || x > ad[ta[k]] as f64 + ks[k].width())
                {
                    taps = vec![(None, 1.)];
                    break;
                }
                let w = weights(e, &ks[k], x, out)?;
                let mut next = Vec::with_capacity(taps.len() * w.len());
                for &(base, wt) in &taps {
                    for &(i, v) in &w {
                        next.push((
                            base.and_then(|b| {
                                index(i, ad[ta[k]], &pad).map(|j| b + j * ast[ta[k]])
                            }),
                            wt * v,
                        ));
                    }
                }
                taps = next;
            }
        }
        for plane in 0..planes {
            if plane % 1024 == 0 {
                e.check_cancel()?;
            }
            let c = sub(plane, &channels);
            let abase: usize = rest.iter().zip(&c).map(|(d, c)| ast[*d] * c).sum();
            let bbase: usize = free.iter().zip(&c).map(|(d, c)| bst[*d] * c).sum();
            let fi: usize = c
                .iter()
                .enumerate()
                .map(|(j, c)| {
                    if fd.get(j).copied().unwrap_or(1) == 1 {
                        0
                    } else {
                        fst[j] * c
                    }
                })
                .sum();
            let fv = if f.is_empty() {
                C::new(0., 0.)
            } else {
                at(&f, fi)
            };
            let value = if outside {
                fv
            } else {
                taps.iter().fold(C::new(0., 0.), |sum, (i, w)| {
                    sum + if *w == 0. {
                        C::new(0., 0.)
                    } else {
                        i.map_or(fv, |i| at(&input, abase + i)) * w
                    }
                })
            };
            result[base_b + bbase] = value;
        }
    }
    store(e, &input, &bd, result)
}

fn pair(v: &Value, what: &str) -> Result<[f64; 2]> {
    let m = num(v)?;
    if m.is_nd()
        || m.len() != 2
        || (m.rows() != 1 && m.cols() != 1)
        || m.data().iter().any(|x| !x.is_finite())
    {
        return Err(format!(
            "imtransform: {what} must be a finite two-element vector"
        ));
    }
    Ok([m.data()[0], m.data()[1]])
}
fn image(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    if a.len() < 2 {
        return Err("imtransform: expected image and TFORM".into());
    }
    let input = numeric(e, &a[0])?;
    if input.is_empty() || matches!(input, Array::Complex(_)) {
        return Err("imtransform: expected a nonempty real image".into());
    }
    if super::maketform::metadata(super::maketform::tstruct(&a[1])?)? != (2, 2) {
        return Err("imtransform: TFORM must be two dimensional".into());
    }
    let ad = input.dims();
    let mut u = [1., ad[1] as f64];
    let mut v = [1., ad[0] as f64];
    let (mut x, mut y, mut size, mut scale) = (None, None, None, None);
    let mut fill = empty()?;
    let mut pos = 2;
    let mut r = None;
    let mut interp = "linear".to_owned();
    if let Some(arg) = a.get(pos) {
        if structure(arg).is_ok() {
            r = Some(arg.clone());
            pos += 1;
        } else if let Ok(s) = text(e, arg)
            && ["nearest", "bilinear", "linear", "bicubic", "cubic"].contains(&s.as_str())
        {
            interp = match s.as_str() {
                "bilinear" => "linear",
                "bicubic" => "cubic",
                _ => &s,
            }
            .to_owned();
            pos += 1;
        }
    }
    if !(a.len() - pos).is_multiple_of(2) {
        return Err("imtransform: expected name-value pairs or a supported interpolant".into());
    }
    let mut seen = Vec::new();
    for pair_args in a[pos..].as_chunks::<2>().0 {
        let key = text(e, &pair_args[0])?;
        let options = [
            "udata",
            "vdata",
            "xdata",
            "ydata",
            "size",
            "xyscale",
            "fillvalues",
        ];
        let matches: Vec<_> = options
            .iter()
            .filter(|s| !key.is_empty() && s.starts_with(&key))
            .collect();
        if matches.len() != 1 {
            return Err(format!("imtransform: unknown or ambiguous option {key}"));
        }
        let key = *matches[0];
        if seen.contains(&key) {
            return Err(format!("imtransform: duplicate option {key}"));
        }
        seen.push(key);
        let val = &pair_args[1];
        match key {
            "udata" => u = pair(val, key)?,
            "vdata" => v = pair(val, key)?,
            "xdata" => x = Some(pair(val, key)?),
            "ydata" => y = Some(pair(val, key)?),
            "size" => {
                let z = num(val)?;
                if z.is_nd() || z.len() != 2 || (z.rows() != 1 && z.cols() != 1) {
                    return Err("imtransform: Size must contain rows and columns".into());
                }
                if z.data().iter().any(|n| {
                    !n.is_finite()
                        || *n < 1.
                        || n.fract() != 0.
                        || *n > crate::matrix::MAX_ELEMENTS as f64
                }) {
                    return Err("imtransform: Size must contain bounded positive integers".into());
                }
                size = Some([z.data()[0] as usize, z.data()[1] as usize]);
            }
            "xyscale" => {
                let m = num(val)?;
                let s = if m.len() == 1 {
                    [m.data()[0]; 2]
                } else {
                    pair(val, key)?
                };
                if s.iter().any(|x| !x.is_finite() || *x <= 0.) {
                    return Err("imtransform: XYScale must be positive and finite".into());
                }
                scale = Some(s);
            }
            "fillvalues" => fill = val.clone(),
            _ => unreachable!(),
        }
    }
    if (ad[1] > 1 && u[0] == u[1]) || (ad[0] > 1 && v[0] == v[1]) {
        return Err(
            "imtransform: input world limits must be distinct for nonsingleton dimensions".into(),
        );
    }
    if x.is_none() || y.is_none() {
        let bounds = super::tform_utils::legacy_bounds(e, &a[1], &[u, v], false, out)?
            .ok_or("imtransform: no finite forward bounding box; specify XData and YData")?;
        x.get_or_insert(bounds[0]);
        y.get_or_insert(bounds[1]);
    }
    let mut x = x.unwrap();
    let mut y = y.unwrap();
    let input_scale = |a: [f64; 2], n: usize| {
        if n > 1 {
            (a[1] - a[0]).abs() / (n - 1) as f64
        } else {
            1.
        }
    };
    let mut s = scale.unwrap_or([input_scale(u, ad[1]), input_scale(v, ad[0])]);
    let count = |a: [f64; 2], s: f64| -> Result<usize> {
        let z = ((a[1] - a[0]).abs() / s - 1e-12).ceil().max(0.) + 1.;
        if !z.is_finite() || z > crate::matrix::MAX_ELEMENTS as f64 {
            return Err(
                "imtransform: output dimension limit exceeded; specify Size or XYScale".into(),
            );
        }
        Ok(z as usize)
    };
    // The automatic scale guard is based on the actual workspace budget.
    if size.is_none() && scale.is_none() {
        let max_pixels = (super::super::limits::memory_bytes(&e.limits)
            .saturating_sub(e.workspace_bytes())
            / 128
            / ad[2..].iter().product::<usize>().max(1))
        .clamp(1, crate::matrix::MAX_ELEMENTS / 4);
        let estimate = ((x[1] - x[0]).abs() / s[0] + 1.) * ((y[1] - y[0]).abs() / s[1] + 1.);
        if estimate > max_pixels as f64 {
            let f = (estimate / max_pixels as f64).sqrt() * 1.01;
            s[0] *= f;
            s[1] *= f;
        }
    }
    let size = match size {
        Some(z) => z,
        None => [count(y, s[1])?, count(x, s[0])?],
    };
    for (axis, n, k) in [(&mut x, size[1], 0), (&mut y, size[0], 1)] {
        if scale.is_some() || !seen.contains(&"size") {
            axis[1] = axis[0] + (axis[1] - axis[0]).signum() * (n - 1) as f64 * s[k];
        } else if n == 1 {
            axis[1] = axis[0];
        }
    }
    let mut bd = ad.to_vec();
    bd[0] = size[0];
    bd[1] = size[1];
    let total = len(&bd)?;
    let points = len(&size)?;
    Matrix::checked_len(points, 2)?;
    admit(e, total, points * 2)?;
    let r = match r {
        Some(r) => r,
        None => super::maketform::call(
            e,
            "makeresampler",
            &[Value::Text(interp), Value::Text("bound".into())],
            1,
            out,
        )?
        .remove(0),
    };
    let h = resampler(&r, 2)?;
    let mut map = vec![0.; 2 * points];
    for start in (0..points).step_by(BLOCK) {
        e.check_cancel()?;
        let n = (points - start).min(BLOCK);
        let mut q = vec![0.; n * 2];
        for p in 0..n {
            let i = start + p;
            let (row, col) = (i / size[1], i % size[1]);
            q[p] = x[0]
                + if size[1] > 1 {
                    (x[1] - x[0]) * col as f64 / (size[1] - 1) as f64
                } else {
                    0.
                };
            q[p + n] = y[0]
                + if size[0] > 1 {
                    (y[1] - y[0]) * row as f64 / (size[0] - 1) as f64
                } else {
                    0.
                };
        }
        let q = super::maketform::apply(e, &a[1], Matrix::from_column_vec(n, 2, q)?, false, out)?;
        for k in 0..2 {
            let (limits, dim) = if k == 0 { (u, ad[1]) } else { (v, ad[0]) };
            for p in 0..n {
                map[start + p + k * points] = if dim == 1 {
                    1. + q.data()[p + k * n] - limits[0]
                } else {
                    1. + (q.data()[p + k * n] - limits[0]) * (dim - 1) as f64
                        / (limits[1] - limits[0])
                };
            }
        }
    }
    let args = vec![
        Value::Container(input.clone()),
        Value::Matrix(Matrix::from_column_vec(points, 2, map)?),
        vector(&[2, 1])?,
        vector(&[2, 1])?,
        vector(&ad)?,
        vector(&bd)?,
        fill,
        r,
    ];
    let mut b = e.call_handle(&h, args, 1, None, out)?;
    if b.len() != 1 || b[0].dims().as_ref() != bd {
        return Err("imtransform: resampler returned wrong output shape".into());
    }
    e.check_cancel()?;
    Ok(vec![
        b.remove(0),
        Value::Matrix(Matrix::from_column_vec(1, 2, x.to_vec())?),
        Value::Matrix(Matrix::from_column_vec(1, 2, y.to_vec())?),
    ])
}
