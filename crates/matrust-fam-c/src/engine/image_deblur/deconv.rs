//! Clean-room iterative and regularized deconvolution: deconvreg, deconvlucy,
//! deconvblind. Behavior: public MathWorks function documentation; algorithms
//! from the cited literature (Biggs & Andrews 1997 acceleration, White 1994
//! damping, Holmes 1992 blind multiplicative PSF update, constrained least
//! squares). Every equation is restated in tool/refs/image/image_deconv.py,
//! the independent NumPy oracle.
use super::{
    array, bounded, ensure_fit, extend_dims, fft_nd, numeric, poll, product, psf_image, real_at,
    restoration_image, store_real,
};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, CellArray, Complex64 as C, Matrix, Result};
use std::sync::Arc;

// Simultaneous live f64/complex buffers per pixel in the iterative loops.
const ITER_BYTES: usize = 320;
const MAX_ITERATIONS: f64 = 1e6;

fn present(a: &[Value], i: usize) -> Option<&Value> {
    a.get(i).filter(|v| v.dims().iter().product::<usize>() != 0)
}
fn scalar(e: &Engine, name: &str, v: &Value, what: &str) -> Result<f64> {
    let a = numeric(e, name, v, true)?;
    if a.len() != 1 {
        return Err(format!("{name}: {what} must be a real scalar"));
    }
    Ok(real_at(&a, 0))
}
fn iterations(e: &Engine, name: &str, v: Option<&Value>) -> Result<usize> {
    let Some(v) = v else { return Ok(10) };
    let x = scalar(e, name, v, "NUMIT")?;
    if x < 1. || x.fract() != 0. || x > MAX_ITERATIONS {
        return Err(format!("{name}: NUMIT must be a positive integer"));
    }
    Ok(x as usize)
}
fn value_of(a: &Array) -> Value {
    match a {
        Array::Numeric(m) => Value::Matrix(m.clone()),
        Array::Logical(m) => Value::Logical(m.clone()),
        Array::Complex(m) => Value::Complex(m.clone()),
        other => Value::Container(other.clone()),
    }
}
fn array_of(v: Value) -> Array {
    match v {
        Value::Matrix(m) => Array::Numeric(m),
        Value::Logical(m) => Array::Logical(m),
        Value::Complex(m) => Array::Complex(m),
        Value::Container(a) => a,
        _ => unreachable!(),
    }
}
/// Image in normalized units: integer classes map their range onto [0,1].
struct Scaled {
    source: Array,
    dims: Vec<usize>,
    data: Vec<f64>,
    offset: f64,
    scale: f64,
}
fn scaled(e: &Engine, name: &str, v: &Value) -> Result<Scaled> {
    let source = restoration_image(e, name, v)?;
    let (offset, scale) = match &source {
        Array::Typed(t) if t.is_integer() => (
            t.class().min() as f64,
            (t.class().max() - t.class().min()) as f64,
        ),
        _ => (0., 1.),
    };
    let mut data = Vec::with_capacity(source.len());
    for i in 0..source.len() {
        poll(e, i)?;
        data.push((real_at(&source, i) - offset) / scale);
    }
    Ok(Scaled {
        dims: source.dims().into_owned(),
        source,
        data,
        offset,
        scale,
    })
}
impl Scaled {
    fn store(&self, e: &Engine, d: &[usize], v: &[f64]) -> Result<Value> {
        store_real(
            e,
            d,
            v.iter().map(|x| x * self.scale + self.offset).collect(),
            &self.source,
        )
    }
}
/// Real array of the given size or a scalar broadcast to it (`what` names it).
fn field(e: &Engine, name: &str, v: &Value, d: &[usize], what: &str) -> Result<Vec<f64>> {
    let a = numeric(e, name, v, true)?;
    let n = product(d)?;
    if a.len() != 1 && extend_dims(&a.dims(), d.len()) != d {
        return Err(format!(
            "{name}: {what} must be a scalar or an array the size of the image"
        ));
    }
    (0..n)
        .map(|i| {
            poll(e, i)?;
            Ok(real_at(&a, if a.len() == 1 { 0 } else { i }))
        })
        .collect()
}
fn real_data(e: &Engine, a: &Array) -> Result<Vec<f64>> {
    (0..a.len())
        .map(|i| {
            poll(e, i)?;
            Ok(real_at(a, i))
        })
        .collect()
}

// ------------------------------------------------------- FFT building blocks
fn fft_real(e: &Engine, x: &[f64], d: &[usize]) -> Result<Vec<C>> {
    let mut v: Vec<C> = x.iter().map(|&r| C::new(r, 0.)).collect();
    fft_nd(e, &mut v, d, false)?;
    Ok(v)
}
/// real(ifftn(X .* H)) or real(ifftn(X .* conj(H))).
fn filter(e: &Engine, x: &[C], h: &[C], conj: bool, d: &[usize]) -> Result<Vec<f64>> {
    let mut v: Vec<C> = x
        .iter()
        .zip(h)
        .map(|(a, b)| a * if conj { b.conj() } else { *b })
        .collect();
    fft_nd(e, &mut v, d, true)?;
    Ok(v.into_iter().map(|z| z.re).collect())
}
/// Grid position of each PSF element in the circularly centered OTF layout
/// (the same placement psf2otf uses: shift by -floor(size/2)).
fn placement(pd: &[usize], out: &[usize]) -> Result<Vec<usize>> {
    let n = product(pd)?;
    let mut map = Vec::with_capacity(n);
    for i in 0..n {
        let mut q = i;
        let mut at = 0;
        let mut stride = 1;
        for k in 0..out.len() {
            let x = q % pd[k];
            q /= pd[k];
            at += ((x + out[k] - pd[k] / 2) % out[k]) * stride;
            stride *= out[k];
        }
        map.push(at);
    }
    Ok(map)
}
fn otf_of(e: &Engine, p: &[f64], map: &[usize], out: &[usize]) -> Result<Vec<C>> {
    let mut v = vec![C::new(0., 0.); product(out)?];
    for (i, &at) in map.iter().enumerate() {
        poll(e, i)?;
        v[at] += C::new(p[i], 0.);
    }
    fft_nd(e, &mut v, out, false)?;
    Ok(v)
}
fn normalized_psf(
    e: &Engine,
    name: &str,
    v: &Value,
    d: &[usize],
) -> Result<(Vec<usize>, Vec<f64>)> {
    let p = psf_image(e, name, v, d, false)?;
    let pd = extend_dims(&p.dims(), d.len());
    let mut data = real_data(e, &p)?;
    let sum: f64 = data.iter().sum();
    for x in &mut data {
        *x /= sum;
    }
    Ok((pd, data))
}

// ------------------------------------------------------------------ deconvreg
fn laplacian(axes: &[usize], rank: usize) -> (Vec<usize>, Vec<f64>) {
    let d: Vec<usize> = (0..rank)
        .map(|k| if axes.contains(&k) { 3 } else { 1 })
        .collect();
    let n: usize = d.iter().product();
    let mut v = vec![0.; n];
    let mut strides = vec![1; rank];
    for k in 1..rank {
        strides[k] = strides[k - 1] * d[k - 1];
    }
    let centre: usize = axes.iter().map(|&k| strides[k]).sum();
    v[centre] = -2. * axes.len() as f64;
    for &k in axes {
        v[centre - strides[k]] = 1.;
        v[centre + strides[k]] = 1.;
    }
    (d, v)
}
pub(super) fn deconvreg(e: &Engine, a: &[Value]) -> Result<(Value, f64)> {
    let name = "deconvreg";
    let image = scaled(e, name, &a[0])?;
    let d = image.dims.clone();
    let n = bounded(e, name, &d, ITER_BYTES)?;
    let psf = psf_image(e, name, &a[1], &d, false)?;
    let pd = extend_dims(&psf.dims(), d.len());
    let noise = match present(a, 2) {
        Some(v) => {
            let x = scalar(e, name, v, "NOISEPOWER")?;
            if x < 0. {
                return Err("deconvreg: NOISEPOWER must be nonnegative".into());
            }
            x
        }
        None => 0.,
    };
    let range = match present(a, 3) {
        Some(v) => {
            let r = numeric(e, name, v, true)?;
            let r = real_data(e, &r)?;
            match r.as_slice() {
                [x] if *x >= 0. => (*x, *x),
                [lo, hi] if *lo > 0. && lo <= hi => (*lo, *hi),
                _ => {
                    return Err(
                        "deconvreg: LRANGE must be a nonnegative scalar or a positive \
                                range [min max]"
                            .into(),
                    );
                }
            }
        }
        None => (1e-9, 1e9),
    };
    let (rd, regop) = match present(a, 4) {
        Some(v) => {
            let r = numeric(e, name, v, true)?;
            if !matches!(r, Array::Numeric(_)) || r.dims().len() > d.len() {
                return Err(
                    "deconvreg: REGOP must be a double array no larger than the image".into(),
                );
            }
            let rd = extend_dims(&r.dims(), d.len());
            ensure_fit(name, &rd, &d)?;
            if rd.iter().zip(&pd).any(|(&r, &p)| r > 1 && p == 1) {
                return Err(
                    "deconvreg: REGOP nonsingleton dimensions must be PSF nonsingleton \
                            dimensions"
                        .into(),
                );
            }
            (rd, real_data(e, &r)?)
        }
        None => {
            let mut axes: Vec<usize> = (0..d.len()).filter(|&k| pd[k] > 1).collect();
            if axes.is_empty() {
                axes = (0..d.len()).filter(|&k| d[k] > 1).collect();
            }
            let rd: Vec<usize> = (0..d.len())
                .map(|k| if axes.contains(&k) { 3 } else { 1 })
                .collect();
            let rn = product(&rd)?;
            let bytes = n
                .checked_mul(ITER_BYTES)
                .and_then(|b| rn.checked_mul(16).and_then(|r| b.checked_add(r)))
                .ok_or("deconvreg: workspace overflow")?;
            if bytes
                > super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
            {
                return Err("deconvreg: output or workspace memory limit exceeded".into());
            }
            bounded(e, name, &rd, 16)?;
            laplacian(&axes, d.len())
        }
    };
    let h = super::otf(e, &psf, &d)?;
    let r = otf_of(e, &regop, &placement(&rd, &d)?, &d)?;
    let g = fft_real(e, &image.data, &d)?;
    let h2: Vec<f64> = h.iter().map(|z| z.norm_sqr()).collect();
    let r2: Vec<f64> = r.iter().map(|z| z.norm_sqr()).collect();
    let g2: Vec<f64> = g.iter().map(|z| z.norm_sqr()).collect();
    // Residual power ||I - PSF*J||^2 via Parseval; increasing in the multiplier.
    let residual = |l: f64| -> Result<f64> {
        let mut s = 0.;
        for i in 0..n {
            poll(e, i)?;
            let den = h2[i] + l * r2[i];
            s += if den == 0. {
                g2[i]
            } else {
                g2[i] * (l * r2[i] / den).powi(2)
            };
        }
        Ok(s / n as f64)
    };
    let lagra = if range.0 == range.1 || residual(range.0)? >= noise {
        range.0
    } else if residual(range.1)? <= noise {
        range.1
    } else {
        let (mut lo, mut hi) = (range.0.log10(), range.1.log10());
        for _ in 0..200 {
            e.check_cancel()?;
            let mid = 0.5 * (lo + hi);
            if mid <= lo || mid >= hi {
                break;
            }
            if residual(10f64.powf(mid))? < noise {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        10f64.powf(0.5 * (lo + hi))
    };
    let mut f: Vec<C> = Vec::with_capacity(n);
    for i in 0..n {
        poll(e, i)?;
        let den = h2[i] + lagra * r2[i];
        f.push(if den == 0. {
            C::new(0., 0.)
        } else {
            h[i].conj() * g[i] / den
        });
    }
    fft_nd(e, &mut f, &d, true)?;
    let j: Vec<f64> = f.into_iter().map(|z| z.re).collect();
    Ok((image.store(e, &d, &j)?, lagra))
}

// ------------------------------------------------------ Lucy-Richardson core
/// Ratio data/model, damped per White (1994) with N = 10 when DAMPAR > 0.
fn ratio(data: f64, model: f64, dampar: f64) -> f64 {
    if model <= 0. {
        return 0.;
    }
    if dampar <= 0. {
        return data / model;
    }
    let log = if data > 0. {
        data * (data / model).ln()
    } else {
        0.
    };
    let u = (2. / (dampar * dampar) * (log - data + model)).min(1.);
    1. + u.powi(9) * (10. - 9. * u) * (data - model) / model
}
fn alpha(pairs: &[(&[f64], &[f64])]) -> f64 {
    let mut num = 0.;
    let mut den = 0.;
    for (g1, g2) in pairs {
        num += g1.iter().zip(g2.iter()).map(|(a, b)| a * b).sum::<f64>();
        den += g2.iter().map(|b| b * b).sum::<f64>();
    }
    (num / (den + f64::EPSILON)).clamp(0., 1.)
}
fn predict(x: &[f64], xp: &[f64], al: f64) -> Vec<f64> {
    x.iter()
        .zip(xp)
        .map(|(a, b)| (a + al * (a - b)).max(0.))
        .collect()
}
/// Resumable state: previous two estimates and the last two LR changes.
struct State {
    x: Vec<f64>,
    xp: Vec<f64>,
    g1: Vec<f64>,
    g2: Vec<f64>,
}
impl State {
    fn new(x: Vec<f64>) -> Self {
        let n = x.len();
        Self {
            xp: x.clone(),
            x,
            g1: vec![0.; n],
            g2: vec![0.; n],
        }
    }
}
/// Common options of deconvlucy/deconvblind in normalized image units.
struct Options {
    numit: usize,
    dampar: f64,
    weight: Vec<f64>,
    readout: Vec<f64>,
}
fn options(e: &Engine, name: &str, a: &[Value], image: &Scaled) -> Result<Options> {
    let d = &image.dims;
    let numit = iterations(e, name, present(a, 0))?;
    let dampar = match present(a, 1) {
        Some(v) => {
            let x = scalar(e, name, v, "DAMPAR")?;
            if x < 0. {
                return Err(format!("{name}: DAMPAR must be nonnegative"));
            }
            x / image.scale
        }
        None => 0.,
    };
    let weight = match present(a, 2) {
        Some(v) => {
            let w = field(e, name, v, d, "WEIGHT")?;
            if w.iter().any(|&x| x < 0.) {
                return Err(format!("{name}: WEIGHT must be nonnegative"));
            }
            w
        }
        None => vec![1.; product(d)?],
    };
    let readout = match present(a, 3) {
        Some(v) => field(e, name, v, d, "READOUT")?
            .into_iter()
            .map(|x| x / image.scale)
            .collect(),
        None => vec![0.; product(d)?],
    };
    Ok(Options {
        numit,
        dampar,
        weight,
        readout,
    })
}
type Resume = [Arc<Array>; 3];
/// Image and state from I or the documented cell form {I, J, J_prev, internal}.
fn restore_input(e: &Engine, name: &str, v: &Value) -> Result<(Scaled, Option<Resume>, bool)> {
    let Value::Container(Array::Cell(cell)) = v else {
        return Ok((scaled(e, name, v)?, None, false));
    };
    let item = |i| cell.get_linear(i).cloned();
    let image = scaled(e, name, &value_of(item(0)?.as_ref()))?;
    match cell.len() {
        1 => Ok((image, None, true)),
        4 => Ok((image, Some([item(1)?, item(2)?, item(3)?]), true)),
        _ => Err(format!(
            "{name}: cell input must hold {{I}} or {{I, J, J_prev, internal}} (1 or 4 cells)"
        )),
    }
}
fn resume(
    e: &Engine,
    name: &str,
    parts: &[Arc<Array>; 3],
    d: &[usize],
    image: &Scaled,
) -> Result<State> {
    let n = product(d)?;
    let estimate = |a: &Array| -> Result<Vec<f64>> {
        let a = numeric(e, name, &value_of(a), true)?;
        if extend_dims(&a.dims(), d.len()) != d {
            return Err(format!(
                "{name}: resumed estimates must match the restored size"
            ));
        }
        Ok(real_data(e, &a)?
            .into_iter()
            .map(|x| (x - image.offset) / image.scale)
            .collect())
    };
    let x = estimate(&parts[0])?;
    let xp = estimate(&parts[1])?;
    let g = numeric(e, name, &value_of(&parts[2]), true)?;
    let (g1, g2) = if g.is_empty() {
        (vec![0.; n], vec![0.; n])
    } else if matches!(g, Array::Numeric(_)) && *g.dims() == [n, 2] {
        let v = real_data(e, &g)?;
        (v[..n].to_vec(), v[n..].to_vec())
    } else {
        return Err(format!(
            "{name}: the internal cell must be a numel(J)-by-2 double array"
        ));
    };
    Ok(State { x, xp, g1, g2 })
}
fn state_cell(
    e: &Engine,
    original: &Value,
    items: [Value; 3],
    g: (&[f64], &[f64]),
) -> Result<Value> {
    let mut gv = g.0.to_vec();
    gv.extend_from_slice(g.1);
    let n = g.0.len();
    let [j, jp, _] = items;
    let slots = vec![
        Arc::new(array_of(original.clone())),
        Arc::new(array_of(j)),
        Arc::new(array_of(jp)),
        Arc::new(Array::Numeric(Matrix::from_column_vec(n, 2, gv)?)),
    ];
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        1, 4, slots, &e.cancel,
    )?)))
}

// ----------------------------------------------------------------- deconvlucy
pub(super) fn deconvlucy(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "deconvlucy";
    let (image, parts, cell) = restore_input(e, name, &a[0])?;
    let d = image.dims.clone();
    let opts = options(e, name, &a[2..], &image)?;
    let s = match present(a, 6) {
        Some(v) => {
            let x = scalar(e, name, v, "SUBSMPL")?;
            if x < 1. || x.fract() != 0. || x > 64. {
                return Err("deconvlucy: SUBSMPL must be a positive integer".into());
            }
            x as usize
        }
        None => 1,
    };
    let sub: Vec<usize> = d.iter().map(|&n| if n > 1 { s } else { 1 }).collect();
    let fine: Vec<usize> = d
        .iter()
        .zip(&sub)
        .map(|(&n, &k)| {
            n.checked_mul(k)
                .ok_or_else(|| "deconvlucy: dimension overflow".to_string())
        })
        .collect::<Result<_>>()?;
    let nf = bounded(e, name, &fine, ITER_BYTES)?;
    let n = image.data.len();
    // Fine-grid pixel -> image pixel (block replication / block mean).
    let coarse: Vec<usize> = (0..nf)
        .map(|i| {
            let mut q = i;
            let mut at = 0;
            let mut stride = 1;
            for k in 0..fine.len() {
                at += (q % fine[k]) / sub[k] * stride;
                q /= fine[k];
                stride *= d[k];
            }
            at
        })
        .collect();
    let block = (nf / n) as f64;
    let (pd, psf) = normalized_psf(e, name, &a[1], &fine)?;
    let h = otf_of(e, &psf, &placement(&pd, &fine)?, &fine)?;
    let data: Vec<f64> = image
        .data
        .iter()
        .zip(&opts.readout)
        .map(|(g, r)| g + r)
        .collect();
    let wf: Vec<f64> = coarse.iter().map(|&c| opts.weight[c]).collect();
    let den = filter(e, &fft_real(e, &wf, &fine)?, &h, true, &fine)?;
    let mut st = match &parts {
        Some(p) => resume(e, name, p, &fine, &image)?,
        None => State::new(coarse.iter().map(|&c| image.data[c]).collect()),
    };
    for _ in 0..opts.numit {
        e.check_cancel()?;
        let al = alpha(&[(&st.g1, &st.g2)]);
        let y = predict(&st.x, &st.xp, al);
        let yf = fft_real(e, &y, &fine)?;
        let model_fine = filter(e, &yf, &h, false, &fine)?;
        let mut model = vec![0.; n];
        for (i, &c) in coarse.iter().enumerate() {
            model[c] += model_fine[i];
        }
        let mut rf = vec![0.; nf];
        let mut rc = vec![0.; n];
        for i in 0..n {
            poll(e, i)?;
            rc[i] =
                opts.weight[i] * ratio(data[i], model[i] / block + opts.readout[i], opts.dampar);
        }
        for (i, &c) in coarse.iter().enumerate() {
            rf[i] = rc[c];
        }
        let back = filter(e, &fft_real(e, &rf, &fine)?, &h, true, &fine)?;
        let xn: Vec<f64> = (0..nf)
            .map(|i| {
                if den[i] > 0. {
                    y[i] * back[i] / den[i]
                } else {
                    0.
                }
            })
            .collect();
        let g: Vec<f64> = xn.iter().zip(&y).map(|(a, b)| a - b).collect();
        st.g2 = std::mem::replace(&mut st.g1, g);
        st.xp = std::mem::replace(&mut st.x, xn);
    }
    let j = image.store(e, &fine, &st.x)?;
    if cell {
        let jp = image.store(e, &fine, &st.xp)?;
        state_cell(
            e,
            &cell_first(&a[0])?,
            [j, jp, Value::Void],
            (&st.g1, &st.g2),
        )
    } else {
        Ok(j)
    }
}
fn cell_first(v: &Value) -> Result<Value> {
    let Value::Container(Array::Cell(c)) = v else {
        unreachable!()
    };
    Ok(value_of(c.get_linear(0)?.as_ref()))
}

// ---------------------------------------------------------------- deconvblind
pub(super) fn deconvblind(
    e: &mut Engine,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let name = "deconvblind";
    let fun_at = a
        .iter()
        .skip(2)
        .position(|v| matches!(v, Value::Container(Array::Handle(_))))
        .map(|i| i + 2);
    let numeric_end = fun_at.unwrap_or(a.len());
    if numeric_end > 6 {
        return Err("deconvblind: too many input arguments".into());
    }
    let (image, parts, cell) = restore_input(e, name, &a[0])?;
    let d = image.dims.clone();
    let n = bounded(e, name, &d, ITER_BYTES)?;
    let opts = options(e, name, &a[2..numeric_end], &image)?;
    let (psf_value, psf_parts, psf_cell) = match &a[1] {
        Value::Container(Array::Cell(c)) => {
            let item = |i| c.get_linear(i).cloned();
            let first = value_of(item(0)?.as_ref());
            match c.len() {
                1 => (first, None, true),
                4 => (first, Some([item(1)?, item(2)?, item(3)?]), true),
                _ => {
                    return Err("deconvblind: INITPSF cell must hold 1 or 4 cells".into());
                }
            }
        }
        v => (v.clone(), None, false),
    };
    let (pd, p0) = normalized_psf(e, name, &psf_value, &d)?;
    let map = placement(&pd, &d)?;
    let unit = Scaled {
        source: Array::Numeric(Matrix::scalar(0.)),
        dims: pd.clone(),
        data: Vec::new(),
        offset: 0.,
        scale: 1.,
    };
    let mut st = match &parts {
        Some(p) => resume(e, name, p, &d, &image)?,
        None => State::new(image.data.clone()),
    };
    let mut ps = match &psf_parts {
        Some(p) => resume(e, name, p, &pd, &unit)?,
        None => State::new(p0),
    };
    let data: Vec<f64> = image
        .data
        .iter()
        .zip(&opts.readout)
        .map(|(g, r)| g + r)
        .collect();
    let wf = fft_real(e, &opts.weight, &d)?;
    let (handle, extras) = match fun_at {
        Some(i) => match &a[i] {
            Value::Container(Array::Handle(h)) => (Some(h.clone()), a[i + 1..].to_vec()),
            _ => unreachable!(),
        },
        None => (None, Vec::new()),
    };
    for _ in 0..opts.numit {
        e.check_cancel()?;
        let al = alpha(&[(&st.g1, &st.g2), (&ps.g1, &ps.g2)]);
        let y = predict(&st.x, &st.xp, al);
        let b = predict(&ps.x, &ps.xp, al);
        let h = otf_of(e, &b, &map, &d)?;
        let yf = fft_real(e, &y, &d)?;
        let model = filter(e, &yf, &h, false, &d)?;
        let mut rc = vec![0.; n];
        for i in 0..n {
            poll(e, i)?;
            rc[i] = opts.weight[i] * ratio(data[i], model[i] + opts.readout[i], opts.dampar);
        }
        let rf = fft_real(e, &rc, &d)?;
        let back = filter(e, &rf, &h, true, &d)?;
        let den = filter(e, &wf, &h, true, &d)?;
        let xn: Vec<f64> = (0..n)
            .map(|i| {
                if den[i] > 0. {
                    y[i] * back[i] / den[i]
                } else {
                    0.
                }
            })
            .collect();
        let pnum = filter(e, &rf, &yf, true, &d)?;
        let pden = filter(e, &wf, &yf, true, &d)?;
        let mut pn: Vec<f64> = map
            .iter()
            .zip(&b)
            .map(|(&t, &bt)| {
                if pden[t] > 0. {
                    (bt * pnum[t] / pden[t]).max(0.)
                } else {
                    0.
                }
            })
            .collect();
        let total: f64 = pn.iter().sum();
        if total > 0. && total.is_finite() {
            for x in &mut pn {
                *x /= total;
            }
        } else {
            pn = b.clone();
        }
        if let Some(h) = &handle {
            let mut args = vec![store_real(e, &pd, pn, &unit.source)?];
            args.extend(extras.iter().cloned());
            let result = e.call_handle(h, args, 1, None, out)?;
            let er: &Engine = e;
            pn = result
                .first()
                .and_then(|v| array(er, name, v).ok())
                .filter(|r| {
                    matches!(r, Array::Numeric(_) | Array::Typed(_) | Array::Logical(_))
                        && extend_dims(&r.dims(), pd.len()) == pd
                })
                .map(|r| (0..r.len()).map(|i| real_at(&r, i)).collect::<Vec<f64>>())
                .filter(|v| v.iter().all(|x| x.is_finite()))
                .ok_or("deconvblind: FUN must return a finite real PSF of the same size")?;
        }
        let gx: Vec<f64> = xn.iter().zip(&y).map(|(a, b)| a - b).collect();
        let gp: Vec<f64> = pn.iter().zip(&b).map(|(a, b)| a - b).collect();
        st.g2 = std::mem::replace(&mut st.g1, gx);
        st.xp = std::mem::replace(&mut st.x, xn);
        ps.g2 = std::mem::replace(&mut ps.g1, gp);
        ps.xp = std::mem::replace(&mut ps.x, pn);
    }
    let e: &Engine = e;
    let j = image.store(e, &d, &st.x)?;
    let j = if cell {
        let jp = image.store(e, &d, &st.xp)?;
        state_cell(
            e,
            &cell_first(&a[0])?,
            [j, jp, Value::Void],
            (&st.g1, &st.g2),
        )?
    } else {
        j
    };
    let mut result = vec![j];
    if count > 1 {
        let p = unit.store(e, &pd, &ps.x)?;
        result.push(if psf_cell {
            let pp = unit.store(e, &pd, &ps.xp)?;
            let first = match &a[1] {
                Value::Container(Array::Cell(c)) => value_of(c.get_linear(0)?.as_ref()),
                _ => unreachable!(),
            };
            state_cell(e, &first, [p, pp, Value::Void], (&ps.g1, &ps.g2))?
        } else {
            p
        });
    }
    Ok(result)
}
