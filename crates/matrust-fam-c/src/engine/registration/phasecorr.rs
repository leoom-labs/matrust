//! Clean-room correlation registration (Reddy and Chatterji, 1996) and
//! median threshold bitmaps (Ward, 2003). Public MathWorks text supplies
//! the interface only. Independent oracles: tool/refs/image/phasecorr.py.
use super::super::image_basic::{self as basic, Img, Kind as ImageKind};
use super::super::{Engine, Value};
use super::{Geo, Imref2d, Tform, imref_of, new_object};
use crate::{Complex64 as C, Matrix, NumericClass, Result};
use rustfft::FftPlanner;
use std::f64::consts::{PI, TAU};

const WHO: &str = "imregcorr";
const MAX_PIXELS: usize = 1 << 22;
const ANGLES: usize = 720;
const RADII: usize = 256;

fn bound(e: &Engine, who: &str, n: usize, bytes: usize) -> Result<()> {
    if n > MAX_PIXELS
        || bytes > super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
    {
        return Err(format!("{who}: image or workspace memory limit exceeded"));
    }
    if e.limits
        .evaluation_units
        .is_some_and(|limit| n > limit.saturating_sub(e.evaluated_elements))
    {
        return Err(format!("{who}: evaluation budget exceeded"));
    }
    e.check_cancel()
}

fn image(e: &Engine, who: &str, v: &Value) -> Result<Img> {
    if super::geo_of(e, v).is_some() {
        return Err(format!(
            "{who}: expected an image, not a spatial reference or transform object"
        ));
    }
    let n = v
        .dims()
        .iter()
        .try_fold(1usize, |n, d| n.checked_mul(*d))
        .ok_or_else(|| format!("{who}: image size overflow"))?;
    bound(e, who, n, n.saturating_mul(32))?;
    let img = basic::image(e, who, v)?;
    if img.h == 0 || img.w == 0 || !matches!(img.c, 1 | 3) {
        return Err(format!("{who}: expected a nonempty grayscale or RGB image"));
    }
    let supported = match img.kind {
        ImageKind::Double => true,
        ImageKind::Logical => who == WHO,
        ImageKind::Typed(c) if who == WHO => matches!(
            c,
            NumericClass::Single
                | NumericClass::Int8
                | NumericClass::Int16
                | NumericClass::Int32
                | NumericClass::Uint8
                | NumericClass::Uint16
                | NumericClass::Uint32
        ),
        ImageKind::Typed(c) => matches!(
            c,
            NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16
        ),
    };
    if !supported {
        return Err(format!("{who}: unsupported image data type"));
    }
    for (i, x) in img.data.iter().enumerate() {
        basic::poll(e, i)?;
        if !x.is_finite() {
            return Err(format!("{who}: image values must be finite"));
        }
    }
    Ok(img)
}

fn gray(e: &Engine, img: &Img) -> Result<Vec<f64>> {
    let n = img.h * img.w;
    let mut data = Vec::with_capacity(n);
    // Luminance weights from ITU-R BT.601, also used by rgb2gray.
    for i in 0..n {
        basic::poll(e, i)?;
        data.push(if img.c == 1 {
            img.data[i]
        } else {
            0.298936021293775 * img.data[i]
                + 0.587043074451121 * img.data[n + i]
                + 0.114020904255103 * img.data[2 * n + i]
        });
    }
    // Independent normalisation keeps FFT products finite even for very
    // large finite input values, without changing correlation or bitmaps.
    let max = data.iter().fold(0f64, |a, b| a.max(b.abs()));
    if max > 0. {
        for x in &mut data {
            *x /= max;
        }
    }
    Ok(data)
}

#[derive(Clone)]
struct Plane {
    h: usize,
    w: usize,
    data: Vec<f64>,
}

fn sample(p: &Plane, x: f64, y: f64) -> f64 {
    // A singleton row/column still occupies one physical pixel. In a
    // finer spatial-reference grid its interior samples share that value.
    let x = if p.w == 1 && x.abs() <= 0.5 { 0. } else { x };
    let y = if p.h == 1 && y.abs() <= 0.5 { 0. } else { y };
    if x < 0. || y < 0. || x > (p.w - 1) as f64 || y > (p.h - 1) as f64 {
        return 0.;
    }
    let (ix, iy) = (x.floor() as usize, y.floor() as usize);
    let (jx, jy) = ((ix + 1).min(p.w - 1), (iy + 1).min(p.h - 1));
    let (a, b) = (x - ix as f64, y - iy as f64);
    (1. - b) * ((1. - a) * p.data[iy + ix * p.h] + a * p.data[iy + jx * p.h])
        + b * ((1. - a) * p.data[jy + ix * p.h] + a * p.data[jy + jx * p.h])
}

fn fft(e: &Engine, p: &mut [C], h: usize, w: usize, inverse: bool) -> Result<()> {
    let mut planner = FftPlanner::<f64>::new();
    let fh = if inverse {
        planner.plan_fft_inverse(h)
    } else {
        planner.plan_fft_forward(h)
    };
    let fw = if inverse {
        planner.plan_fft_inverse(w)
    } else {
        planner.plan_fft_forward(w)
    };
    let mut scratch = vec![
        C::new(0., 0.);
        fh.get_inplace_scratch_len()
            .max(fw.get_inplace_scratch_len())
    ];
    for col in p.chunks_exact_mut(h) {
        e.check_cancel()?;
        fh.process_with_scratch(col, &mut scratch);
    }
    let mut row = vec![C::new(0., 0.); w];
    for y in 0..h {
        e.check_cancel()?;
        for x in 0..w {
            row[x] = p[y + x * h];
        }
        fw.process_with_scratch(&mut row, &mut scratch);
        for x in 0..w {
            p[y + x * h] = row[x];
        }
    }
    if inverse {
        for z in p {
            *z /= (h * w) as f64;
        }
    }
    Ok(())
}

fn blackman(i: usize, n: usize) -> f64 {
    if n < 3 {
        return 1.;
    }
    let t = TAU * i as f64 / (n - 1) as f64;
    0.42 - 0.5 * t.cos() + 0.08 * (2. * t).cos()
}

fn spectrum(e: &Engine, p: &Plane, window: bool, gradient: bool) -> Result<Vec<C>> {
    let mean = p.data.iter().sum::<f64>() / p.data.len() as f64;
    let mut v = vec![C::new(0., 0.); p.data.len()];
    for x in 0..p.w {
        e.check_cancel()?;
        for y in 0..p.h {
            let i = y + x * p.h;
            let mut z = if gradient {
                let dx = (p.data[y + (x + 1).min(p.w - 1) * p.h]
                    - p.data[y + x.saturating_sub(1) * p.h])
                    * 0.5;
                let dy = (p.data[(y + 1).min(p.h - 1) + x * p.h]
                    - p.data[y.saturating_sub(1) + x * p.h])
                    * 0.5;
                C::new(dx, dy)
            } else {
                C::new(p.data[i] - mean, 0.)
            };
            if window {
                z *= blackman(x, p.w) * blackman(y, p.h);
            }
            v[i] = z;
        }
    }
    fft(e, &mut v, p.h, p.w, false)?;
    Ok(v)
}

/// Cross-power phase normalisation (or normalised gradient correlation).
/// The returned shift is applied to moving, in [column,row] order.
fn correlate(
    e: &Engine,
    m: &[C],
    f: &[C],
    h: usize,
    w: usize,
    phase: bool,
) -> Result<([f64; 2], f64)> {
    let mut v = Vec::with_capacity(m.len());
    let mut energy_m = 0.;
    let mut energy_f = 0.;
    let max = m
        .iter()
        .zip(f)
        .fold(0f64, |a, (m, f)| a.max(m.norm() * f.norm()));
    for (i, (&m, &f)) in m.iter().zip(f).enumerate() {
        basic::poll(e, i)?;
        let z = f * m.conj();
        energy_m += m.norm_sqr();
        energy_f += f.norm_sqr();
        v.push(if phase {
            let a = z.norm();
            if a > max * 1e-12 {
                z / a
            } else {
                C::new(0., 0.)
            }
        } else {
            z
        });
    }
    fft(e, &mut v, h, w, true)?;
    let (i, peak) = v
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.re.total_cmp(&b.1.re))
        .unwrap();
    if energy_m == 0. || energy_f == 0. {
        return Ok(([0., 0.], 0.));
    }
    let signed = |i: usize, n: usize| {
        if i > n / 2 {
            i as f64 - n as f64
        } else {
            i as f64
        }
    };
    let quality = if phase {
        peak.re
    } else {
        peak.re * (h * w) as f64 / (energy_m * energy_f).sqrt()
    };
    Ok(([signed(i / h, w), signed(i % h, h)], quality.clamp(0., 1.)))
}

fn reference(e: &Engine, v: &Value, img: &Img, what: &str) -> Result<Imref2d> {
    let r = imref_of(e, v).ok_or_else(|| format!("{WHO}: {what} must be an imref2d"))?;
    if r.size != [img.h as f64, img.w as f64] {
        return Err(format!("{WHO}: {what}.ImageSize must match its image size"));
    }
    Ok(r)
}

fn extents(r: &Imref2d) -> [f64; 2] {
    [(r.x[1] - r.x[0]) / r.size[1], (r.y[1] - r.y[0]) / r.size[0]]
}
fn center(r: &Imref2d) -> [f64; 2] {
    [r.x[0] * 0.5 + r.x[1] * 0.5, r.y[0] * 0.5 + r.y[1] * 0.5]
}

/// Centre each image on a common isotropic world grid. This also handles
/// unequal image sizes, different origins and anisotropic spatial refs.
fn grid(e: &Engine, img: &Img, r: &Imref2d, h: usize, w: usize, step: f64) -> Result<Plane> {
    let p = Plane {
        h: img.h,
        w: img.w,
        data: gray(e, img)?,
    };
    let d = extents(r);
    let mut out = Plane {
        h,
        w,
        data: vec![0.; h * w],
    };
    for x in 0..w {
        e.check_cancel()?;
        for y in 0..h {
            out.data[y + x * h] = sample(
                &p,
                (x as f64 - (w - 1) as f64 / 2.) * step / d[0] + (p.w - 1) as f64 / 2.,
                (y as f64 - (h - 1) as f64 / 2.) * step / d[1] + (p.h - 1) as f64 / 2.,
            );
        }
    }
    Ok(out)
}

fn logpolar(e: &Engine, s: &[C], h: usize, w: usize) -> Result<(Plane, f64)> {
    let maxr = (h.min(w) as f64 / 2.).max(3.);
    let step = (maxr / 2.).ln() / (RADII - 1) as f64;
    let mut magnitude = Plane {
        h,
        w,
        data: vec![0.; h * w],
    };
    for x in 0..w {
        e.check_cancel()?;
        for y in 0..h {
            // fftshift, then a smooth high-pass to suppress the DC lobe.
            let rx = (x as f64 - (w / 2) as f64) / (w as f64 / 2.);
            let ry = (y as f64 - (h / 2) as f64) / (h as f64 / 2.);
            let hp = 1. - (-8. * (rx * rx + ry * ry)).exp();
            magnitude.data[y + x * h] =
                s[(y + h.div_ceil(2)) % h + ((x + w.div_ceil(2)) % w) * h].norm() * hp;
        }
    }
    let mut p = Plane {
        h: ANGLES,
        w: RADII,
        data: vec![0.; ANGLES * RADII],
    };
    for r in 0..RADII {
        e.check_cancel()?;
        let radius = 2. * (r as f64 * step).exp();
        for a in 0..ANGLES {
            let angle = PI * a as f64 / ANGLES as f64;
            p.data[a + r * ANGLES] = sample(
                &magnitude,
                (w / 2) as f64 + radius * angle.cos(),
                (h / 2) as f64 + radius * angle.sin(),
            );
        }
        // Remove the isotropic radial envelope. Otherwise the common DC
        // falloff and radial boundary dominate the rotation estimate.
        let col = &mut p.data[r * ANGLES..(r + 1) * ANGLES];
        let mean = col.iter().sum::<f64>() / ANGLES as f64;
        let rms = (col.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / ANGLES as f64).sqrt();
        for x in col {
            *x = if rms > 1e-15 {
                (*x - mean) / rms * blackman(r, RADII)
            } else {
                0.
            };
        }
    }
    Ok((p, step))
}

// [angle in radians, log(scale), tx, ty], centred on the common grid.
fn resample(e: &Engine, m: &Plane, p: [f64; 4]) -> Result<Plane> {
    let mut out = Plane {
        h: m.h,
        w: m.w,
        data: vec![0.; m.data.len()],
    };
    let (sin, cos) = p[0].sin_cos();
    let s = (-p[1]).exp();
    let (cx, cy) = ((m.w - 1) as f64 / 2., (m.h - 1) as f64 / 2.);
    for x in 0..m.w {
        e.check_cancel()?;
        for y in 0..m.h {
            let (dx, dy) = (x as f64 - cx - p[2], y as f64 - cy - p[3]);
            out.data[y + x * m.h] = sample(
                m,
                s * (cos * dx + sin * dy) + cx,
                s * (-sin * dx + cos * dy) + cy,
            );
        }
    }
    Ok(out)
}

/// Spatial normalised correlation resolves the Fourier magnitude's 180
/// degree ambiguity and refines the log-polar quantisation. Sampling is
/// bounded to about 128^2 points per evaluation, independently of input size.
fn score(e: &Engine, m: &Plane, f: &Plane, p: [f64; 4]) -> Result<f64> {
    let stride = m.h.max(m.w).div_ceil(128);
    let (sin, cos) = p[0].sin_cos();
    let s = (-p[1]).exp();
    let (cx, cy) = ((m.w - 1) as f64 / 2., (m.h - 1) as f64 / 2.);
    let (mut n, mut sx, mut sy, mut xx, mut yy, mut xy) = (0., 0., 0., 0., 0., 0.);
    for x in (0..m.w).step_by(stride) {
        e.check_cancel()?;
        for y in (0..m.h).step_by(stride) {
            let (dx, dy) = (x as f64 - cx - p[2], y as f64 - cy - p[3]);
            let a = sample(
                m,
                s * (cos * dx + sin * dy) + cx,
                s * (-sin * dx + cos * dy) + cy,
            );
            let b = f.data[y + x * f.h];
            n += 1.;
            sx += a;
            sy += b;
            xx += a * a;
            yy += b * b;
            xy += a * b;
        }
    }
    let den = ((xx - sx * sx / n).max(0.) * (yy - sy * sy / n).max(0.)).sqrt();
    Ok(if den > 1e-20 {
        (xy - sx * sy / n) / den
    } else {
        0.
    })
}

fn refine(e: &Engine, m: &Plane, f: &Plane, mut p: [f64; 4], ty: &str) -> Result<([f64; 4], f64)> {
    let mut best = score(e, m, f, p)?;
    let mut steps = [1f64.to_radians(), 0.02, 1., 1.];
    let first = if ty == "translation" { 2 } else { 0 };
    for _ in 0..9 {
        for _ in 0..8 {
            let mut changed = false;
            for k in first..4 {
                if k == 1 && ty != "similarity" {
                    continue;
                }
                for sign in [-1., 1.] {
                    let mut q = p;
                    q[k] += sign * steps[k];
                    if q[1].abs() > 4f64.ln() {
                        continue;
                    }
                    let v = score(e, m, f, q)?;
                    if v > best + 1e-12 {
                        p = q;
                        best = v;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for s in &mut steps {
            *s *= 0.5;
        }
    }
    Ok((p, best.clamp(0., 1.)))
}

pub(super) fn imregcorr(e: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 2 {
        return Err(format!("{WHO}: too many output arguments"));
    }
    if args.len() < 2 {
        return Err(format!("{WHO}: expected moving and fixed images"));
    }
    let moving = image(e, WHO, &args[0])?;
    let (fixed, rm, rf, mut i) = if imref_of(e, &args[1]).is_some() {
        if args.len() < 4 {
            return Err(format!("{WHO}: expected moving,Rmoving,fixed,Rfixed"));
        }
        let fixed = image(e, WHO, &args[2])?;
        let rm = reference(e, &args[1], &moving, "Rmoving")?;
        let rf = reference(e, &args[3], &fixed, "Rfixed")?;
        (fixed, rm, rf, 4)
    } else {
        let fixed = image(e, WHO, &args[1])?;
        let rm = Imref2d::new([moving.h as f64, moving.w as f64]);
        let rf = Imref2d::new([fixed.h as f64, fixed.w as f64]);
        (fixed, rm, rf, 2)
    };
    let mut ty = "similarity".to_owned();
    if let Some(s) = args.get(i).and_then(|v| basic::text(e, v)) {
        let s = s.to_ascii_lowercase();
        if s != "window" && s != "method" {
            if !matches!(s.as_str(), "translation" | "rigid" | "similarity") {
                return Err(format!(
                    "{WHO}: tformType must be translation, rigid or similarity"
                ));
            }
            ty = s;
            i += 1;
        }
    }
    let mut window = true;
    let mut phase = false; // R2024b+: gradcorr by default.
    while i < args.len() {
        if i + 1 >= args.len() {
            return Err(format!("{WHO}: expected name-value pairs"));
        }
        let name =
            basic::text(e, &args[i]).ok_or_else(|| format!("{WHO}: expected an option name"))?;
        match name.to_ascii_lowercase().as_str() {
            "window" => {
                if args[i + 1].dims().iter().product::<usize>() != 1 {
                    return Err(format!("{WHO}: Window must be scalar true or false"));
                }
                let n = basic::numbers(&args[i + 1]).unwrap_or_default();
                if n.len() != 1 || !matches!(n[0], 0. | 1.) {
                    return Err(format!("{WHO}: Window must be scalar true or false"));
                }
                window = n[0] == 1.;
            }
            "method" => {
                let method = basic::text(e, &args[i + 1])
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                match method.as_str() {
                    "phasecorr" => phase = true,
                    "gradcorr" => phase = false,
                    _ => return Err(format!("{WHO}: Method must be phasecorr or gradcorr")),
                }
            }
            _ => return Err(format!("{WHO}: unknown option {name}")),
        }
        i += 2;
    }
    let dm = extents(&rm);
    let df = extents(&rf);
    if ty != "similarity"
        && dm
            .iter()
            .zip(df)
            .any(|(a, b)| (a - b).abs() > 1e-10 * a.abs().max(b.abs()))
    {
        return Err(format!(
            "{WHO}: translation and rigid require matching pixel extents in world coordinates"
        ));
    }
    phase |= moving.h == 1 || moving.w == 1 || fixed.h == 1 || fixed.w == 1;
    let step = dm.into_iter().chain(df).fold(f64::INFINITY, f64::min);
    let grid_size = |a: f64| -> Result<usize> {
        if !a.is_finite() || a > 4096. {
            return Err(format!("{WHO}: resampled dimension limit exceeded"));
        }
        Ok((a.ceil() as usize).max(1).next_power_of_two())
    };
    let mut h = grid_size((rm.y[1] - rm.y[0]).max(rf.y[1] - rf.y[0]) / step)?;
    let mut w = grid_size((rm.x[1] - rm.x[0]).max(rf.x[1] - rf.x[0]) / step)?;
    // Equal frequency spacing on both Fourier axes is needed for polar sampling.
    // Preserve a vector's singleton axis. Padding it to an even square
    // would place its only row/column between samples and erase its data.
    let polar = ty != "translation" && h.min(w) >= 8;
    if polar {
        h = h.max(w);
        w = h;
    }
    bound(
        e,
        WHO,
        h * w,
        (h * w)
            .saturating_mul(256)
            .saturating_add(if polar { ANGLES * RADII * 96 } else { 0 })
            .saturating_add((moving.data.len() + fixed.data.len()) * 8),
    )?;
    let m = grid(e, &moving, &rm, h, w, step)?;
    let f = grid(e, &fixed, &rf, h, w, step)?;
    let ms = spectrum(e, &m, window && phase, !phase)?;
    let fs = spectrum(e, &f, window && phase, !phase)?;
    let (shift, _) = correlate(e, &ms, &fs, h, w, phase)?;
    let mut best = refine(e, &m, &f, [0., 0., shift[0], shift[1]], "translation")?;
    if polar {
        // Fourier-Mellin: rotation/scale become translations in log-polar
        // Fourier magnitude. Compare both 180-degree ambiguity branches.
        let (mp, logstep) = logpolar(e, &ms, h, w)?;
        let (fp, _) = logpolar(e, &fs, h, w)?;
        let a = spectrum(e, &mp, false, false)?;
        let b = spectrum(e, &fp, false, false)?;
        let (s, _) = correlate(e, &a, &b, ANGLES, RADII, false)?;
        let angle = s[1] * PI / ANGLES as f64;
        let scale = if ty == "similarity" {
            (-s[0] * logstep).clamp(-4f64.ln(), 4f64.ln())
        } else {
            0.
        };
        for a in [angle, angle + PI] {
            let p = [a, scale, 0., 0.];
            let rotated = resample(e, &m, p)?;
            let rs = spectrum(e, &rotated, window && phase, !phase)?;
            let (t, _) = correlate(e, &rs, &fs, h, w, phase)?;
            let q = refine(e, &m, &f, [a, scale, t[0], t[1]], &ty)?;
            if q.1 > best.1 {
                best = q;
            }
        }
        best = refine(e, &m, &f, best.0, &ty)?;
    }
    let p = best.0;
    let s = p[1].exp();
    let (sn, cs) = p[0].sin_cos();
    let cm = center(&rm);
    let cf = center(&rf);
    let t = [
        cf[0] + step * p[2] - s * (cs * cm[0] - sn * cm[1]),
        cf[1] + step * p[3] - s * (sn * cm[0] + cs * cm[1]),
    ];
    let angle = (p[0].to_degrees() + 180.).rem_euclid(360.) - 180.;
    let tform = match ty.as_str() {
        "translation" => Tform::translation(t)?,
        "rigid" => Tform::rigid(angle, t)?,
        _ => Tform::similarity(s, angle, t)?,
    };
    e.check_cancel()?;
    let mut out = vec![new_object(e, Geo::Tform(tform))?];
    if count == 2 {
        out.push(Value::Matrix(Matrix::scalar(best.1)));
    }
    Ok(out)
}

fn reduce(e: &Engine, p: &Plane) -> Result<Plane> {
    let (h, w) = (p.h.div_ceil(2), p.w.div_ceil(2));
    let mut q = Plane {
        h,
        w,
        data: vec![0.; h * w],
    };
    for x in 0..w {
        e.check_cancel()?;
        for y in 0..h {
            let (x0, y0) = (2 * x, 2 * y);
            let (x1, y1) = ((x0 + 1).min(p.w - 1), (y0 + 1).min(p.h - 1));
            q.data[y + x * h] = (p.data[y0 + x0 * p.h]
                + p.data[y0 + x1 * p.h]
                + p.data[y1 + x0 * p.h]
                + p.data[y1 + x1 * p.h])
                * 0.25;
        }
    }
    Ok(q)
}

struct Bitmap {
    h: usize,
    w: usize,
    bits: Vec<bool>,
    valid: Vec<bool>,
}
fn bitmap(e: &Engine, p: &Plane) -> Result<Bitmap> {
    e.check_cancel()?;
    let mut sorted = p.data.clone();
    let k = sorted.len() / 2;
    sorted.select_nth_unstable_by(k, f64::total_cmp);
    let median = if sorted.len().is_multiple_of(2) {
        sorted[k] * 0.5
            + sorted[..k]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max)
                * 0.5
    } else {
        sorted[k]
    };
    let lo = p.data.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = p.data.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exclusion = (hi - lo) * 4. / 255.;
    let mut bits = Vec::with_capacity(p.data.len());
    let mut valid = Vec::with_capacity(p.data.len());
    for (i, &x) in p.data.iter().enumerate() {
        basic::poll(e, i)?;
        bits.push(x > median);
        valid.push((x - median).abs() > exclusion);
    }
    Ok(Bitmap {
        h: p.h,
        w: p.w,
        bits,
        valid,
    })
}

fn mtb_error(e: &Engine, m: &Bitmap, f: &Bitmap, dx: isize, dy: isize) -> Result<f64> {
    let (mut mismatch, mut valid) = (0usize, 0usize);
    for x in 0..f.w {
        e.check_cancel()?;
        let mx = x as isize - dx;
        if mx < 0 || mx >= m.w as isize {
            continue;
        }
        for y in 0..f.h {
            let my = y as isize - dy;
            if my < 0 || my >= m.h as isize {
                continue;
            }
            let (i, j) = (my as usize + mx as usize * m.h, y + x * f.h);
            if m.valid[i] && f.valid[j] {
                valid += 1;
                mismatch += usize::from(m.bits[i] != f.bits[j]);
            }
        }
    }
    // Empty/vanishing overlap must never win over a supported estimate.
    Ok(if valid < (f.h * f.w / 8).max(2) {
        1.
    } else {
        mismatch as f64 / valid as f64
    })
}

fn mtb_shift(e: &Engine, moving: Plane, fixed: Plane) -> Result<[isize; 2]> {
    let (mut m, mut f) = (vec![moving], vec![fixed]);
    while m.last().unwrap().h.min(m.last().unwrap().w) >= 16 {
        m.push(reduce(e, m.last().unwrap())?);
        f.push(reduce(e, f.last().unwrap())?);
    }
    // Keep a small deterministic beam at coarse levels: exclusion maps on
    // tiny images can tie, and resolving those ties only at full resolution
    // avoids committing to a spurious coarse minimum.
    let mut candidates = vec![[0isize; 2]];
    for level in (0..m.len()).rev() {
        let mb = bitmap(e, &m[level])?;
        let fb = bitmap(e, &f[level])?;
        let mut shifts = Vec::new();
        for c in candidates {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    let q = [c[0] * 2 + dx, c[1] * 2 + dy];
                    if !shifts.contains(&q) {
                        shifts.push(q);
                    }
                }
            }
        }
        let mut scored = Vec::with_capacity(shifts.len());
        for s in shifts {
            scored.push((mtb_error(e, &mb, &fb, s[0], s[1])?, s));
        }
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| (a.1[0].abs() + a.1[1].abs()).cmp(&(b.1[0].abs() + b.1[1].abs())))
                .then_with(|| a.1.cmp(&b.1))
        });
        candidates = scored.into_iter().take(4).map(|(_, s)| s).collect();
    }
    Ok(candidates[0])
}

pub(super) fn imregmtb(e: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let who = "imregmtb";
    if args.len() < 2 {
        return Err(format!(
            "{who}: expected one or more moving images and a fixed image"
        ));
    }
    if args.len() > 65 {
        return Err(format!("{who}: at most 64 moving images are supported"));
    }
    if count > args.len() {
        return Err(format!("{who}: too many output arguments"));
    }
    let n = args.len() - 1;
    let fixed = image(e, who, &args[n])?;
    let pixels = fixed.h * fixed.w;
    bound(
        e,
        who,
        pixels,
        pixels.saturating_mul(96 + 8 * fixed.c * (count.min(n) + 3)),
    )?;
    let mut out = Vec::new();
    let mut shifts = vec![0.; 2 * n];
    for (k, arg) in args[..n].iter().enumerate() {
        let moving = image(e, who, arg)?;
        if (moving.h, moving.w, moving.c, moving.kind) != (fixed.h, fixed.w, fixed.c, fixed.kind) {
            return Err(format!(
                "{who}: all images must have the same size and data type"
            ));
        }
        let s = mtb_shift(
            e,
            Plane {
                h: moving.h,
                w: moving.w,
                data: gray(e, &moving)?,
            },
            Plane {
                h: fixed.h,
                w: fixed.w,
                data: gray(e, &fixed)?,
            },
        )?;
        shifts[k] = s[0] as f64;
        shifts[k + n] = s[1] as f64;
        if k < count.max(1).min(n) {
            let mut registered = Img {
                h: moving.h,
                w: moving.w,
                c: moving.c,
                kind: moving.kind,
                data: vec![0.; moving.data.len()],
            };
            for c in 0..moving.c {
                for x in 0..moving.w {
                    e.check_cancel()?;
                    let mx = x as isize - s[0];
                    if mx < 0 || mx >= moving.w as isize {
                        continue;
                    }
                    for y in 0..moving.h {
                        let my = y as isize - s[1];
                        if my >= 0 && my < moving.h as isize {
                            registered.data[y + x * moving.h + c * pixels] =
                                moving.data[my as usize + mx as usize * moving.h + c * pixels];
                        }
                    }
                }
            }
            out.push(basic::to_value(e, registered)?);
        }
    }
    if count == n + 1 {
        out.push(Value::Matrix(Matrix::from_column_vec(n, 2, shifts)?));
    }
    e.check_cancel()?;
    Ok(out)
}
