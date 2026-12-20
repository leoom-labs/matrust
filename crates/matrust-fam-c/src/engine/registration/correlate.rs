//! Clean-room correlation registration. Behaviour: MathWorks function docs;
//! independent numerical oracles: tool/refs/image/registration_correlate.py.
use super::{Engine, Value};
use crate::{Array, Complex64 as C, Matrix, Result, StructArray};
use rustfft::FftPlanner;
use std::collections::{HashMap, HashSet};

// Serial RustFFT kernels: no pool creation or nested parallelism. Keep the
// direct path for small templates; compare both paths in the fixture suite.
const DIRECT_WORK: usize = 1_000_000;
const MAX_FFT_POINTS: usize = 4 * 1024 * 1024;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "normxcorr2" | "cpcorr" | "cpstruct2pairs")
}

pub(super) fn call(e: &Engine, name: &str, args: &[Value], nout: usize) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if nout > if name == "cpstruct2pairs" { 2 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    let want = match name {
        "normxcorr2" => 2,
        "cpcorr" => 4,
        _ => 1,
    };
    if args.len() != want {
        return Err(format!("{name}: expected {want} input arguments"));
    }
    match name {
        "normxcorr2" => {
            let t = image(e, name, &args[0])?;
            let a = image(e, name, &args[1])?;
            if t.h > a.h || t.w > a.w || (t.h == a.h && t.w == a.w) {
                return Err("normxcorr2: template must be smaller than A".into());
            }
            if t.v.iter().chain(&a.v).any(|x| !x.is_finite()) {
                return Err("normxcorr2: inputs must contain finite values".into());
            }
            let (h, w, data) = ncc(e, &t, &a)?;
            Ok(vec![Value::Matrix(Matrix::from_column_vec(h, w, data)?)])
        }
        "cpcorr" => Ok(vec![Value::Matrix(refine(e, args)?)]),
        _ => pairs(e, &args[0]),
    }
}

struct Image {
    h: usize,
    w: usize,
    v: Vec<f64>,
}

fn bounded(e: &Engine, who: &str, h: usize, w: usize, bytes: usize) -> Result<usize> {
    let n = Matrix::checked_len(h, w)?;
    if n.checked_mul(bytes).is_none_or(|b| {
        b > super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
    }) {
        return Err(format!("{who}: workspace memory limit exceeded"));
    }
    if e.limits
        .evaluation_units
        .is_some_and(|b| n > b.saturating_sub(e.evaluated_elements))
    {
        return Err(format!("{who}: evaluation budget exceeded"));
    }
    e.check_cancel()?;
    Ok(n)
}

fn image_array(e: &Engine, who: &str, a: &Array) -> Result<Image> {
    if a.is_nd() {
        return Err(format!(
            "{who}: input must be a real 2-D numeric or logical matrix"
        ));
    }
    let (h, w) = (a.rows(), a.cols());
    bounded(e, who, h, w, 16)?;
    let v = match a {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Typed(m) => m.to_f64_vec()?,
        Array::Logical(m) => m
            .data()
            .iter()
            .map(|&x| if x != 0 { 1. } else { 0. })
            .collect(),
        _ => {
            return Err(format!(
                "{who}: input must be a real 2-D numeric or logical matrix"
            ));
        }
    };
    Ok(Image { h, w, v })
}
fn image(e: &Engine, who: &str, v: &Value) -> Result<Image> {
    let a = v.clone().array(&e.cancel)?;
    let img = image_array(e, who, &a)?;
    if img.v.is_empty() {
        return Err(format!("{who}: image must be nonempty"));
    }
    Ok(img)
}
fn points(e: &Engine, who: &str, v: &Value) -> Result<Image> {
    let a = v.clone().array(&e.cancel)?;
    if !matches!(a, Array::Numeric(_)) {
        return Err(format!("{who}: points must be double M-by-2 matrices"));
    }
    let p = image_array(e, who, &a)?;
    if p.w != 2 || p.v.iter().any(|x| !x.is_finite()) {
        return Err(format!("{who}: points must be finite M-by-2 matrices"));
    }
    Ok(p)
}
fn poll(e: &Engine, i: usize) -> Result<()> {
    if i.is_multiple_of(4096) {
        e.check_cancel()?;
    }
    Ok(())
}
fn scale(v: &[f64]) -> f64 {
    v.iter()
        .fold(0f64, |s, x| s.max(x.abs()))
        .max(f64::MIN_POSITIVE)
}

fn fft2(e: &Engine, v: &mut [C], h: usize, w: usize, inverse: bool) -> Result<()> {
    let mut planner = FftPlanner::<f64>::new();
    for (n, lanes, stride) in [(h, w, 1), (w, h, h)] {
        let plan = if inverse {
            planner.plan_fft_inverse(n)
        } else {
            planner.plan_fft_forward(n)
        };
        let mut lane = vec![C::new(0., 0.); n];
        let mut scratch = vec![C::new(0., 0.); plan.get_inplace_scratch_len()];
        for i in 0..lanes {
            e.check_cancel()?;
            let base = if stride == 1 { i * h } else { i };
            for (j, x) in lane.iter_mut().enumerate() {
                *x = v[base + j * stride];
            }
            plan.process_with_scratch(&mut lane, &mut scratch);
            for (j, &x) in lane.iter().enumerate() {
                v[base + j * stride] = if inverse { x / n as f64 } else { x };
            }
        }
    }
    Ok(())
}

fn ncc(e: &Engine, t: &Image, a: &Image) -> Result<(usize, usize, Vec<f64>)> {
    let who = "normxcorr2";
    let h =
        a.h.checked_add(t.h - 1)
            .ok_or("normxcorr2: size overflow")?;
    let w =
        a.w.checked_add(t.w - 1)
            .ok_or("normxcorr2: size overflow")?;
    let nout = bounded(e, who, h, w, 80)?;
    let nt = t.v.len() as f64;
    if t.v.iter().all(|x| *x == t.v[0]) {
        return Err("normxcorr2: template must be non-constant".into());
    }
    let ts = scale(&t.v);
    let tm = t.v.iter().map(|x| x / ts).sum::<f64>() / nt;
    let mut tv: Vec<_> = t.v.iter().map(|x| x / ts - tm).collect();
    let te = tv.iter().map(|x| x * x).sum::<f64>();
    if te == 0. {
        return Err("normxcorr2: template must be non-constant".into());
    }
    let norm = te.sqrt();
    for x in &mut tv {
        *x /= norm;
    }
    let tsum = tv.iter().sum::<f64>();
    let asc = scale(&a.v);
    let av: Vec<_> = a.v.iter().map(|x| x / asc).collect();
    // Center the summed-area tables to retain precision for high-DC images.
    // Outside the image the centered padding is -anchor, corresponding to 0.
    let anchor = av.iter().sum::<f64>() / av.len() as f64;
    let ih = a.h + 1;
    let ilen = Matrix::checked_len(ih, a.w + 1)?;
    let mut sums = vec![0.; ilen];
    let mut squares = vec![0.; ilen];
    for c in 0..a.w {
        e.check_cancel()?;
        let (mut s, mut q) = (0., 0.);
        for r in 0..a.h {
            poll(e, r)?;
            let v = av[c * a.h + r] - anchor;
            s += v;
            q += v * v;
            sums[(c + 1) * ih + r + 1] = sums[c * ih + r + 1] + s;
            squares[(c + 1) * ih + r + 1] = squares[c * ih + r + 1] + q;
        }
    }
    let rect = |v: &[f64], r0: usize, r1: usize, c0: usize, c1: usize| {
        (v[c1 * ih + r1] - v[c1 * ih + r0]) - (v[c0 * ih + r1] - v[c0 * ih + r0])
    };
    let mut result = vec![0.; nout];
    let fft = nout.saturating_mul(t.v.len()) > DIRECT_WORK;
    if fft {
        let fh = h
            .checked_next_power_of_two()
            .ok_or("normxcorr2: FFT size overflow")?;
        let fw = w
            .checked_next_power_of_two()
            .ok_or("normxcorr2: FFT size overflow")?;
        let nf = bounded(e, who, fh, fw, 128)?;
        if nf > MAX_FFT_POINTS || fh > crate::dsp::MAX_FFT_LENGTH || fw > crate::dsp::MAX_FFT_LENGTH
        {
            return Err("normxcorr2: FFT workspace exceeds 4194304-point limit".into());
        }
        // A constant background makes circular convolution equivalent to the
        // zero-padded original image with anchor subtracted from every pixel.
        let mut x = vec![C::new(-anchor, 0.); nf];
        let mut y = vec![C::new(0., 0.); nf];
        for c in 0..a.w {
            for r in 0..a.h {
                x[c * fh + r].re = av[c * a.h + r] - anchor;
            }
        }
        for c in 0..t.w {
            for r in 0..t.h {
                y[c * fh + r].re = tv[(t.w - 1 - c) * t.h + t.h - 1 - r];
            }
        }
        fft2(e, &mut x, fh, fw, false)?;
        fft2(e, &mut y, fh, fw, false)?;
        for (i, (x, y)) in x.iter_mut().zip(&y).enumerate() {
            poll(e, i)?;
            *x *= *y;
        }
        drop(y);
        fft2(e, &mut x, fh, fw, true)?;
        for c in 0..w {
            for r in 0..h {
                result[c * h + r] = x[c * fh + r].re;
            }
        }
    }
    for c in 0..w {
        e.check_cancel()?;
        for r in 0..h {
            poll(e, r)?;
            let r0 = (r + 1).saturating_sub(t.h);
            let r1 = (r + 1).min(a.h);
            let c0 = (c + 1).saturating_sub(t.w);
            let c1 = (c + 1).min(a.w);
            let outside = nt - ((r1 - r0) * (c1 - c0)) as f64;
            let s = rect(&sums, r0, r1, c0, c1) - outside * anchor;
            let q = rect(&squares, r0, r1, c0, c1) + outside * anchor * anchor;
            let variance = (q - s * s / nt).max(0.);
            if variance <= 64. * f64::EPSILON * q.abs() {
                result[c * h + r] = 0.;
                continue;
            }
            if !fft {
                let mut cross = 0.;
                for tc in 0..t.w {
                    for tr in 0..t.h {
                        let ar = r as isize + tr as isize + 1 - t.h as isize;
                        let ac = c as isize + tc as isize + 1 - t.w as isize;
                        let z = if ar >= 0 && ac >= 0 && ar < a.h as isize && ac < a.w as isize {
                            av[ac as usize * a.h + ar as usize] - anchor
                        } else {
                            -anchor
                        };
                        cross += z * tv[tc * t.h + tr];
                    }
                }
                result[c * h + r] = cross;
            }
            result[c * h + r] =
                ((result[c * h + r] - s / nt * tsum) / variance.sqrt()).clamp(-1., 1.);
        }
    }
    Ok((h, w, result))
}

fn patch(img: &Image, x: f64, y: f64, radius: usize) -> Option<Image> {
    if x < (radius + 1) as f64
        || y < (radius + 1) as f64
        || x > (img.w.saturating_sub(radius)) as f64
        || y > (img.h.saturating_sub(radius)) as f64
    {
        return None;
    }
    let (x, y) = (x as usize - 1, y as usize - 1);
    let side = 2 * radius + 1;
    let mut v = Vec::with_capacity(side * side);
    for c in x - radius..=x + radius {
        for r in y - radius..=y + radius {
            let z = img.v[c * img.h + r];
            if !z.is_finite() {
                return None;
            }
            v.push(z);
        }
    }
    Some(Image {
        h: side,
        w: side,
        v,
    })
}

// Least-squares quadratic z = a*x^2+b*y^2+c*x*y+d*x+e*y+f
// over the 3-by-3 peak neighborhood. Solve its 2-by-2 Hessian system.
fn quadratic(v: &[f64], h: usize, r: usize, c: usize) -> Option<[f64; 2]> {
    let (mut a, mut b, mut cross, mut dx, mut dy) = (0., 0., 0., 0., 0.);
    for x in -1isize..=1 {
        for y in -1isize..=1 {
            let z = v[(c.wrapping_add_signed(x)) * h + r.wrapping_add_signed(y)];
            a += if x == 0 { -2. * z } else { z };
            b += if y == 0 { -2. * z } else { z };
            cross += (x * y) as f64 * z;
            dx += x as f64 * z;
            dy += y as f64 * z;
        }
    }
    let (xx, yy, xy, gx, gy) = (a / 3., b / 3., cross / 4., dx / 6., dy / 6.);
    let det = xx * yy - xy * xy;
    if xx >= 0. || yy >= 0. || det <= f64::EPSILON {
        return None;
    }
    let offset = [(xy * gy - yy * gx) / det, (xy * gx - xx * gy) / det];
    offset
        .iter()
        .all(|x| x.is_finite() && x.abs() <= 1.)
        .then_some(offset)
}

fn refine(e: &Engine, args: &[Value]) -> Result<Matrix> {
    let mp = points(e, "cpcorr", &args[0])?;
    let fp = points(e, "cpcorr", &args[1])?;
    if mp.h != fp.h {
        return Err("cpcorr: point matrices must have the same number of rows".into());
    }
    let moving = image(e, "cpcorr", &args[2])?;
    let fixed = image(e, "cpcorr", &args[3])?;
    let mut adjusted = mp.v.clone();
    for i in 0..mp.h {
        e.check_cancel()?;
        let (mx, my, fx, fy) = (
            mp.v[i].round(),
            mp.v[mp.h + i].round(),
            fp.v[i].round(),
            fp.v[fp.h + i].round(),
        );
        let Some(t) = patch(&moving, mx, my, 5) else {
            continue;
        };
        let Some(a) = patch(&fixed, fx, fy, 10) else {
            continue;
        };
        if t.v.iter().all(|x| *x == t.v[0]) {
            continue;
        }
        let (h, _, corr) = ncc(e, &t, &a)?;
        let (mut best, mut br, mut bc) = (f64::NEG_INFINITY, 0, 0);
        // Full NCC indices 10..=20 correspond to template-center offsets -5..=5.
        for c in 10..=20 {
            for r in 10..=20 {
                if corr[c * h + r] > best {
                    best = corr[c * h + r];
                    br = r;
                    bc = c;
                }
            }
        }
        if best < 0.5 || br == 10 || br == 20 || bc == 10 || bc == 20 {
            continue;
        }
        let Some(sub) = quadratic(&corr, h, br, bc) else {
            continue;
        };
        let shift = [bc as f64 - 15. + sub[0], br as f64 - 15. + sub[1]];
        let target = [
            mx - shift[0] + fp.v[i] - fx,
            my - shift[1] + fp.v[fp.h + i] - fy,
        ];
        let target = target.map(|x| (x * 10.).round() / 10.);
        if (target[0] - mp.v[i]).abs() <= 4. && (target[1] - mp.v[mp.h + i]).abs() <= 4. {
            adjusted[i] = target[0];
            adjusted[mp.h + i] = target[1];
        }
    }
    Matrix::from_column_vec(mp.h, 2, adjusted)
}

fn field(e: &Engine, s: &StructArray, name: &str) -> Result<Image> {
    let f = s
        .field_index(name)
        .ok_or_else(|| format!("cpstruct2pairs: missing field {name}"))?;
    image_array(e, "cpstruct2pairs", s.get(f, 0)?)
}
fn index(x: f64, len: usize) -> Result<usize> {
    if !x.is_finite() || x.fract() != 0. || x < 1. || x > len as f64 {
        return Err("cpstruct2pairs: point index out of range".into());
    }
    Ok(x as usize - 1)
}
fn id_map(e: &Engine, m: &Image, n: usize, ids: &HashSet<u64>) -> Result<HashMap<usize, u64>> {
    if m.w != 2 {
        return Err("cpstruct2pairs: ID pairs must have two columns".into());
    }
    let mut result = HashMap::new();
    let mut used = HashSet::new();
    for i in 0..m.h {
        poll(e, i)?;
        let p = index(m.v[i], n)?;
        let id = id_value(m.v[m.h + i])?;
        if !ids.contains(&id) || result.insert(p, id).is_some() || !used.insert(id) {
            return Err("cpstruct2pairs: inconsistent or duplicate IDs".into());
        }
    }
    Ok(result)
}
fn id_value(x: f64) -> Result<u64> {
    if !x.is_finite() || x.fract() != 0. || !(0. ..=9_007_199_254_740_991.).contains(&x) {
        return Err("cpstruct2pairs: IDs must be nonnegative exact integers".into());
    }
    Ok(x as u64)
}
fn pairs(e: &Engine, v: &Value) -> Result<Vec<Value>> {
    let a = v.clone().array(&e.cancel)?;
    let Array::Struct(s) = a else {
        return Err("cpstruct2pairs: expected scalar cpselect structure".into());
    };
    if s.len() != 1 {
        return Err("cpstruct2pairs: expected scalar cpselect structure".into());
    }
    let moving = field(e, &s, "inputPoints")?;
    let fixed = field(e, &s, "basePoints")?;
    let pairs = field(e, &s, "inputBasePairs")?;
    let ids = field(e, &s, "ids")?;
    let mi = field(e, &s, "inputIdPairs")?;
    let fi = field(e, &s, "baseIdPairs")?;
    let pm = field(e, &s, "isInputPredicted")?;
    let pf = field(e, &s, "isBasePredicted")?;
    if moving.w != 2
        || fixed.w != 2
        || pairs.w != 2
        || moving.v.iter().chain(&fixed.v).any(|x| !x.is_finite())
    {
        return Err(
            "cpstruct2pairs: points and point pairs must be finite two-column matrices".into(),
        );
    }
    if (ids.h != 1 && ids.w != 1 && !ids.v.is_empty())
        || (pm.h != 1 && pm.w != 1 && !pm.v.is_empty())
        || (pf.h != 1 && pf.w != 1 && !pf.v.is_empty())
        || pm.v.len() != moving.h
        || pf.v.len() != fixed.h
        || pm.v.iter().chain(&pf.v).any(|x| *x != 0. && *x != 1.)
    {
        return Err("cpstruct2pairs: invalid IDs or prediction flags".into());
    }
    let mut known = HashSet::new();
    for (i, &x) in ids.v.iter().enumerate() {
        poll(e, i)?;
        if !known.insert(id_value(x)?) {
            return Err("cpstruct2pairs: duplicate IDs".into());
        }
    }
    let mm = id_map(e, &mi, moving.h, &known)?;
    let fm = id_map(e, &fi, fixed.h, &known)?;
    let (mut m, mut f) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for i in 0..pairs.h {
        poll(e, i)?;
        // Zero entries denote unmatched points in saved selection sessions.
        let x = if pairs.v[i] == 0. {
            None
        } else {
            Some(index(pairs.v[i], moving.h)?)
        };
        let y = if pairs.v[pairs.h + i] == 0. {
            None
        } else {
            Some(index(pairs.v[pairs.h + i], fixed.h)?)
        };
        let (Some(x), Some(y)) = (x, y) else {
            continue;
        };
        if pm.v[x] != 0. || pf.v[y] != 0. {
            continue;
        }
        if !mm.contains_key(&x) || mm.get(&x) != fm.get(&y) {
            continue;
        }
        if !seen.insert((x, y)) {
            return Err("cpstruct2pairs: duplicate point pair".into());
        }
        m.push([moving.v[x], moving.v[moving.h + x]]);
        f.push([fixed.v[y], fixed.v[fixed.h + y]]);
    }
    bounded(e, "cpstruct2pairs", m.len(), 2, 32)?;
    [m, f]
        .into_iter()
        .map(|v| {
            let n = v.len();
            let data = (0..2).flat_map(|c| v.iter().map(move |p| p[c])).collect();
            Matrix::from_column_vec(n, 2, data).map(Value::Matrix)
        })
        .collect()
}
