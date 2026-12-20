//! Guided filtering (He, Sun and Tang, 2013) and non-local means
//! (Buades, Coll and Morel, 2005). Boundary choices are documented in help.
use super::{Img, Kind, image, numbers, poll, text, to_value};
use crate::engine::Value;
use crate::{Engine, Matrix, NumericClass, Result};

const MAX_WORK: usize = 256_000_000;
fn input(e: &Engine, name: &str, v: &Value, logical: bool) -> Result<Img> {
    let a = image(e, name, v)?;
    if a.h == 0 || a.w == 0 || ![1, 3].contains(&a.c) || (!logical && a.kind == Kind::Logical) {
        return Err(format!(
            "{name}: expected a nonempty grayscale or RGB numeric image"
        ));
    }
    if matches!(
        a.kind,
        Kind::Typed(NumericClass::Int64 | NumericClass::Uint64)
    ) {
        return Err(format!("{name}: unsupported image class"));
    }
    if a.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: image must be finite"));
    }
    Ok(a)
}
fn positive(v: &Value, name: &str, key: &str) -> Result<f64> {
    let x = numbers(v)
        .filter(|v| v.len() == 1 && v[0].is_finite() && v[0] > 0.)
        .ok_or_else(|| format!("{name}: {key} must be a positive finite scalar"))?;
    Ok(x[0])
}
pub(super) fn range(k: Kind) -> f64 {
    match k {
        Kind::Double | Kind::Logical | Kind::Typed(NumericClass::Single) => 1.,
        Kind::Typed(c) => c.max() as f64 - c.min() as f64,
    }
}
// Integral-image box averages with replicated boundaries and an anchor at floor(size/2).
pub(super) fn means(
    e: &Engine,
    a: &[f64],
    h: usize,
    w: usize,
    kh: usize,
    kw: usize,
) -> Result<Vec<f64>> {
    let ph = h + kh - 1;
    let pw = w + kw - 1;
    let mut sat = vec![0.; (ph + 1) * (pw + 1)];
    for x in 0..pw {
        for y in 0..ph {
            poll(e, x * ph + y)?;
            let yy = (y as isize - (kh / 2) as isize).clamp(0, h as isize - 1) as usize;
            let xx = (x as isize - (kw / 2) as isize).clamp(0, w as isize - 1) as usize;
            let i = (x + 1) * (ph + 1) + y + 1;
            sat[i] = a[xx * h + yy] + sat[i - 1] + sat[i - (ph + 1)] - sat[i - (ph + 2)];
        }
    }
    let mut out = vec![0.; h * w];
    for x in 0..w {
        for y in 0..h {
            let s = ph + 1;
            out[x * h + y] =
                (sat[(x + kw) * s + y + kh] - sat[x * s + y + kh] - sat[(x + kw) * s + y]
                    + sat[x * s + y])
                    / (kh * kw) as f64;
        }
    }
    Ok(out)
}
pub(super) fn product(a: &[f64], b: &[f64]) -> Vec<f64> {
    a.iter().zip(b).map(|(x, y)| x * y).collect()
}
// Pivoted elimination, not a matrix inverse.
// index drives rows a[i]/a[k] of one matrix plus b
#[allow(clippy::needless_range_loop)]
pub(super) fn solve(mut a: [[f64; 3]; 3], mut b: [f64; 3], n: usize) -> [f64; 3] {
    for k in 0..n {
        let mut pivot = k;
        for i in k + 1..n {
            if a[i][k].abs() > a[pivot][k].abs() {
                pivot = i;
            }
        }
        a.swap(k, pivot);
        b.swap(k, pivot);
        if a[k][k].abs() < f64::MIN_POSITIVE {
            return [0.; 3];
        }
        for i in k + 1..n {
            let t = a[i][k] / a[k][k];
            for j in k..n {
                a[i][j] -= t * a[k][j];
            }
            b[i] -= t * b[k];
        }
    }
    let mut x = [0.; 3];
    for i in (0..n).rev() {
        let mut v = b[i];
        for j in i + 1..n {
            v -= a[i][j] * x[j];
        }
        x[i] = v / a[i][i];
    }
    x
}
pub(super) fn guided(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "imguidedfilter";
    let a = input(
        e,
        name,
        args.first()
            .ok_or("imguidedfilter: not enough input arguments")?,
        true,
    )?;
    let mut p = 1;
    let g = if p < args.len() && text(e, &args[p]).is_none() {
        p += 1;
        input(e, name, &args[1], true)?
    } else {
        a.clone()
    };
    if a.h != g.h || a.w != g.w {
        return Err("imguidedfilter: guide must match image dimensions".into());
    }
    let mut dims = vec![5., 5.];
    let mut degree = 0.01 * range(g.kind).powi(2);
    while p < args.len() {
        let k = text(e, &args[p])
            .ok_or("imguidedfilter: expected name-value pairs")?
            .to_lowercase();
        let v = args
            .get(p + 1)
            .ok_or("imguidedfilter: option needs a value")?;
        p += 2;
        match k.as_str() {
            "neighborhoodsize" => {
                dims = numbers(v).ok_or("imguidedfilter: invalid NeighborhoodSize")?;
                if dims.len() == 1 {
                    dims.push(dims[0]);
                }
            }
            "degreeofsmoothing" => degree = positive(v, name, "DegreeOfSmoothing")?,
            _ => return Err(format!("imguidedfilter: unknown option '{k}'")),
        }
    }
    if dims.len() != 2
        || dims
            .iter()
            .any(|v| !v.is_finite() || *v < 1. || v.fract() != 0.)
        || dims[0] > a.h as f64
        || dims[1] > a.w as f64
    {
        return Err(
            "imguidedfilter: NeighborhoodSize must be positive integers no larger than the image"
                .into(),
        );
    }
    let (h, w, n) = (a.h, a.w, a.h * a.w);
    let (kh, kw) = (dims[0] as usize, dims[1] as usize);
    let workspace = (h + kh)
        .saturating_mul(w + kw)
        .saturating_add(n.saturating_mul(32));
    if workspace > super::super::limits::memory_units(&e.limits) || workspace > MAX_WORK {
        return Err("imguidedfilter: workspace or work limit exceeded".into());
    }
    let mut output = vec![0.; a.data.len()];
    for channel in 0..a.c {
        let ng = if a.c == 1 { g.c } else { 1 };
        let guides: Vec<&[f64]> = (0..ng)
            .map(|j| {
                let c = if g.c == 1 {
                    0
                } else if a.c == 3 {
                    channel
                } else {
                    j
                };
                &g.data[c * n..(c + 1) * n]
            })
            .collect();
        let src = &a.data[channel * n..(channel + 1) * n];
        let mp = means(e, src, h, w, kh, kw)?;
        let mg: Vec<Vec<f64>> = guides
            .iter()
            .map(|v| means(e, v, h, w, kh, kw))
            .collect::<Result<_>>()?;
        let mut cov = vec![vec![Vec::new(); ng]; ng];
        for j in 0..ng {
            for k in 0..ng {
                cov[j][k] = means(e, &product(guides[j], guides[k]), h, w, kh, kw)?;
            }
        }
        let cross: Vec<Vec<f64>> = guides
            .iter()
            .map(|v| means(e, &product(v, src), h, w, kh, kw))
            .collect::<Result<_>>()?;
        let mut coeff = vec![vec![0.; n]; ng];
        let mut intercept = vec![0.; n];
        for i in 0..n {
            poll(e, i)?;
            let mut mat = [[0.; 3]; 3];
            let mut rhs = [0.; 3];
            for j in 0..ng {
                rhs[j] = cross[j][i] - mg[j][i] * mp[i];
                for k in 0..ng {
                    mat[j][k] =
                        cov[j][k][i] - mg[j][i] * mg[k][i] + if j == k { degree } else { 0. };
                }
            }
            let x = solve(mat, rhs, ng);
            intercept[i] = mp[i];
            for j in 0..ng {
                coeff[j][i] = x[j];
                intercept[i] -= x[j] * mg[j][i];
            }
        }
        let mb = means(e, &intercept, h, w, kh, kw)?;
        let ma: Vec<Vec<f64>> = coeff
            .iter()
            .map(|v| means(e, v, h, w, kh, kw))
            .collect::<Result<_>>()?;
        for i in 0..n {
            let mut q = mb[i];
            for j in 0..ng {
                q += ma[j][i] * guides[j][i];
            }
            output[channel * n + i] = q;
        }
    }
    to_value(e, Img { data: output, ..a })
}
fn clamp(i: isize, n: usize) -> usize {
    i.clamp(0, n as isize - 1) as usize
}
// index drives kernel k[dx][dy] with pixel offsets; sums[z] with plane offsets
#[allow(clippy::needless_range_loop)]
pub(in crate::engine) fn nlm(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "imnlmfilt";
    if count > 2 {
        return Err("imnlmfilt: too many output arguments".into());
    }
    let a = input(
        e,
        name,
        args.first()
            .ok_or("imnlmfilt: not enough input arguments")?,
        false,
    )?;
    let mut search = 21.;
    let mut comp = 5.;
    let mut degree = None;
    let mut p = 1;
    while p < args.len() {
        let k = text(e, &args[p])
            .ok_or("imnlmfilt: expected name-value pairs")?
            .to_lowercase();
        let v = args.get(p + 1).ok_or("imnlmfilt: option needs a value")?;
        p += 2;
        match k.as_str() {
            "degreeofsmoothing" => degree = Some(positive(v, name, "DegreeOfSmoothing")?),
            "searchwindowsize" => search = positive(v, name, "SearchWindowSize")?,
            "comparisonwindowsize" => comp = positive(v, name, "ComparisonWindowSize")?,
            _ => return Err(format!("imnlmfilt: unknown option '{k}'")),
        }
    }
    if search.fract() != 0. || search > a.h.min(a.w) as f64 || (search as usize).is_multiple_of(2) {
        return Err("imnlmfilt: SearchWindowSize must be odd and no larger than the image".into());
    }
    if comp.fract() != 0. || comp > search || (comp as usize).is_multiple_of(2) {
        return Err(
            "imnlmfilt: ComparisonWindowSize must be odd and no larger than SearchWindowSize"
                .into(),
        );
    }
    let (s, c) = (search as usize, comp as usize);
    let n = a.h * a.w;
    if n.saturating_mul(s)
        .saturating_mul(s)
        .saturating_mul(c)
        .saturating_mul(c)
        .saturating_mul(a.c)
        > MAX_WORK
        || n.saturating_mul(a.c).saturating_mul(4) > super::super::limits::memory_units(&e.limits)
    {
        return Err("imnlmfilt: workspace or work limit exceeded".into());
    }
    // Immerkær's 3x3 high-pass estimator over the valid interior.
    let dos = if let Some(d) = degree {
        d
    } else {
        (|| -> Result<f64> {
            let mut total = 0.;
            if a.h < 3 || a.w < 3 {
                return Ok(0.);
            }
            let k = [[1., -2., 1.], [-2., 4., -2.], [1., -2., 1.]];
            for z in 0..a.c {
                let mut sum = 0.;
                for x in 1..a.w - 1 {
                    for y in 1..a.h - 1 {
                        poll(e, z * n + x * a.h + y)?;
                        let mut v = 0.;
                        for dx in 0..3 {
                            for dy in 0..3 {
                                v += k[dx][dy] * a.data[z * n + (x + dx - 1) * a.h + y + dy - 1];
                            }
                        }
                        sum += v.abs();
                    }
                }
                total += sum * (std::f64::consts::PI / 2.).sqrt()
                    / (6. * ((a.h - 2) * (a.w - 2)) as f64);
            }
            Ok(total / a.c as f64)
        })()?
    };
    let mut out = vec![0.; a.data.len()];
    let mut steps = 0usize;
    let sr = (s / 2) as isize;
    let cr = (c / 2) as isize;
    for x in 0..a.w {
        for y in 0..a.h {
            let mut sums = [0.; 3];
            let mut weight = 0.;
            for dx in -sr..=sr {
                for dy in -sr..=sr {
                    let qx = x as isize + dx;
                    let qy = y as isize + dy;
                    if qx < 0 || qy < 0 || qx >= a.w as isize || qy >= a.h as isize {
                        continue;
                    }
                    let mut dist = 0.;
                    for cx in -cr..=cr {
                        for cy in -cr..=cr {
                            for z in 0..a.c {
                                poll(e, steps)?;
                                steps += 1;
                                let i = z * n
                                    + clamp(x as isize + cx, a.w) * a.h
                                    + clamp(y as isize + cy, a.h);
                                let j = z * n + clamp(qx + cx, a.w) * a.h + clamp(qy + cy, a.h);
                                dist += (a.data[i] - a.data[j]).powi(2);
                            }
                        }
                    }
                    let wt = if dos == 0. {
                        if dist == 0. { 1. } else { 0. }
                    } else {
                        (-dist / ((c * c * a.c) as f64 * dos * dos)).exp()
                    };
                    weight += wt;
                    for z in 0..a.c {
                        sums[z] += wt * a.data[z * n + qx as usize * a.h + qy as usize];
                    }
                }
            }
            for z in 0..a.c {
                out[z * n + x * a.h + y] = sums[z] / weight;
            }
        }
    }
    let mut result = vec![to_value(e, Img { data: out, ..a })?];
    if count > 1 {
        result.push(Value::Matrix(Matrix::scalar(dos)));
    }
    Ok(result)
}
