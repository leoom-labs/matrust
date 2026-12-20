//! High dynamic range imaging: camresponse, makehdr and blendexposure.
//! Behaviour comes from public MathWorks documentation text only. Math:
//! Debevec & Malik, SIGGRAPH 1997 (response recovery, hat weight, radiance
//! merge); Mertens, Kautz & Van Reeth, Pacific Graphics 2007 (exposure
//! fusion); Burt & Adelson 1983 (5-tap pyramid kernel). Conventions where
//! the documentation is silent are listed in tool/refs/image/image_hdr.py,
//! whose NumPy oracle mirrors this file.
use super::files_more::FilesMoreExt;
use super::image_basic::{self as basic, Img, Kind};
use super::image_color::{bounded, pairs, range, store};
use super::{Engine, Execution, Value};
use crate::{Array, NumericClass, Result};
use nalgebra::{DMatrix, DVector};

/// Smoothness weight of the Debevec system.
const LAMBDA: f64 = 10.;
/// Pixel samples of the Debevec system (a regular grid beyond this).
const MAX_SAMPLES: usize = 1024;
/// Width of the Mertens well-exposedness Gaussian.
const SIGMA: f64 = 0.2;
/// Gray level above which ReduceStrongLight treats a pixel as strong light.
const STRONG: f64 = 0.9;
const KERNEL: [f64; 5] = [1. / 16., 4. / 16., 6. / 16., 4. / 16., 1. / 16.];
/// Maximum number of exposures in one call.
const MAX_EXPOSURES: usize = 1024;

pub fn handles(name: &str) -> bool {
    matches!(name, "camresponse" | "makehdr" | "blendexposure")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let value = match name {
        "camresponse" => camresponse(e, a, out)?,
        "makehdr" => makehdr(e, a, out)?,
        _ => blendexposure(e, a)?,
    };
    e.check_cancel()?;
    Ok(vec![value])
}

// ---------------------------------------------------------------- inputs ---

/// A bracketed exposure stack: equally sized images of one class.
struct Stack {
    imgs: Vec<Img>,
    /// Resolved paths when the stack came from file names.
    paths: Option<Vec<std::path::PathBuf>>,
    names: Option<Vec<String>>,
}

fn class_name(k: Kind) -> &'static str {
    match k {
        Kind::Double => "double",
        Kind::Logical => "logical",
        Kind::Typed(c) => c.name(),
    }
}

/// Checks that every image matches the first one in size and class.
fn uniform(name: &str, imgs: &[Img]) -> Result<()> {
    if imgs.len() < 2 {
        return Err(format!("{name}: expected at least two exposures"));
    }
    if imgs.len() > MAX_EXPOSURES {
        return Err(format!(
            "{name}: at most {MAX_EXPOSURES} exposures are supported"
        ));
    }
    let f = &imgs[0];
    if f.h == 0 || f.w == 0 {
        return Err(format!("{name}: images must be nonempty"));
    }
    if f.c != 1 && f.c != 3 {
        return Err(format!(
            "{name}: images must be grayscale (M-by-N) or RGB (M-by-N-by-3)"
        ));
    }
    for (i, im) in imgs.iter().enumerate().skip(1) {
        if (im.h, im.w, im.c) != (f.h, f.w, f.c) {
            return Err(format!(
                "{name}: image {} is {}-by-{}-by-{}, but image 1 is {}-by-{}-by-{}; all images must have the same size",
                i + 1,
                im.h,
                im.w,
                im.c,
                f.h,
                f.w,
                f.c
            ));
        }
        if im.kind != f.kind {
            return Err(format!(
                "{name}: image {} is {}, but image 1 is {}; all images must have the same class",
                i + 1,
                class_name(im.kind),
                class_name(f.kind)
            ));
        }
    }
    Ok(())
}

fn image(e: &Engine, name: &str, v: &Value) -> Result<Img> {
    bounded(e, name, v.dims().iter().product::<usize>(), 2)?;
    basic::image(e, name, v)
}

/// Reads a list of file names, or a cell array of images.
fn load(e: &mut Engine, name: &str, v: &Value, out: &mut Execution) -> Result<Stack> {
    if let Some(list) = basic::text_list(e, v) {
        if list.len() > MAX_EXPOSURES {
            return Err(format!(
                "{name}: at most {MAX_EXPOSURES} exposures are supported"
            ));
        }
        let mut imgs = Vec::with_capacity(list.len());
        let mut paths = Vec::with_capacity(list.len());
        for file in &list {
            let saved = e.limits;
            let retained = imgs
                .iter()
                .map(|im: &Img| im.data.len().saturating_mul(8))
                .sum::<usize>();
            e.limits.memory_bytes = saved.memory_bytes.saturating_sub(retained);
            let loaded = (|| {
                let value = e
                    .fl2_call("imread", &[Value::Text(file.clone())], out)?
                    .ok_or_else(|| format!("{name}: cannot read '{file}'"))?;
                image(e, name, &value)
            })();
            e.limits = saved;
            imgs.push(loaded?);
            paths.push(e.files_read_path(file, "")?);
        }
        uniform(name, &imgs)?;
        return Ok(Stack {
            imgs,
            paths: Some(paths),
            names: Some(list),
        });
    }
    let Value::Container(Array::Cell(cell)) = v else {
        return Err(format!(
            "{name}: expected a string array or cell array of file names, or a cell array of images"
        ));
    };
    if cell.len() > MAX_EXPOSURES {
        return Err(format!(
            "{name}: at most {MAX_EXPOSURES} exposures are supported"
        ));
    }
    let mut imgs = Vec::with_capacity(cell.len());
    for i in 0..cell.len() {
        let item = Value::from(cell.get_linear(i)?.as_ref().clone());
        let retained = imgs.iter().map(|im: &Img| im.data.len()).sum::<usize>();
        let next = item
            .dims()
            .iter()
            .try_fold(1usize, |n, &d| n.checked_mul(d))
            .ok_or("HDR: dimension overflow")?;
        bounded(
            e,
            name,
            retained
                .checked_add(next.saturating_mul(2))
                .ok_or("HDR: workspace overflow")?,
            1,
        )?;
        imgs.push(image(e, name, &item)?);
    }
    uniform(name, &imgs)?;
    Ok(Stack {
        imgs,
        paths: None,
        names: None,
    })
}

fn vector(name: &str, what: &str, v: &Value, n: usize) -> Result<Vec<f64>> {
    let d = v.dims();
    let x = basic::numbers(v).ok_or_else(|| format!("{name}: {what} must be numeric"))?;
    if d.len() > 2 || (d[0] != 1 && d[1] != 1) || x.len() != n {
        return Err(format!(
            "{name}: {what} must be a vector with one value per image ({n})"
        ));
    }
    if x.iter().any(|t| !t.is_finite()) {
        return Err(format!("{name}: {what} must be finite"));
    }
    Ok(x)
}

fn positive(name: &str, what: &str, v: &Value, n: usize) -> Result<Vec<f64>> {
    let x = vector(name, what, v, n)?;
    if x.iter().any(|&t| t <= 0.) {
        return Err(format!("{name}: {what} must be positive"));
    }
    Ok(x)
}

fn real_scalar(name: &str, what: &str, v: &Value) -> Result<f64> {
    match basic::numbers(v) {
        Some(x) if x.len() == 1 && x[0].is_finite() && !matches!(v, Value::Text(_)) => Ok(x[0]),
        _ => Err(format!("{name}: {what} must be a finite numeric scalar")),
    }
}

/// EXIF exposure times of every file in the stack.
fn exif_times(name: &str, stack: &Stack) -> Result<Vec<f64>> {
    let (Some(paths), Some(names)) = (&stack.paths, &stack.names) else {
        return Err(format!(
            "{name}: exposure times are read from file metadata; for images in memory specify them explicitly"
        ));
    };
    paths
        .iter()
        .zip(names)
        .map(|(p, n)| {
            let bytes =
                std::fs::read(p).map_err(|err| format!("{name}: cannot read '{n}': {err}"))?;
            exposure_time(&bytes).ok_or_else(|| {
                format!("{name}: '{n}' has no EXIF ExposureTime; specify the exposures explicitly")
            })
        })
        .collect()
}

// ------------------------------------------------------------------ EXIF ---

/// ExposureTime (tag 0x829A) from the EXIF block of a JPEG, PNG or TIFF file.
fn exposure_time(b: &[u8]) -> Option<f64> {
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        return tiff_exposure(b);
    }
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut i = 8;
        while i + 8 <= b.len() {
            let n = u32::from_be_bytes(b[i..i + 4].try_into().ok()?) as usize;
            let kind = &b[i + 4..i + 8];
            let body = b.get(i + 8..i.checked_add(8)?.checked_add(n)?)?;
            if kind == b"eXIf" {
                return tiff_exposure(body);
            }
            if kind == b"IEND" {
                return None;
            }
            i = i.checked_add(12)?.checked_add(n)?;
        }
        return None;
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 4 <= b.len() && b[i] == 0xFF {
            let marker = b[i + 1];
            if marker == 0xDA || marker == 0xD9 {
                return None;
            }
            let n = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            let seg = b.get(i + 4..(i + 2).checked_add(n)?)?;
            if marker == 0xE1
                && seg.starts_with(b"Exif\0\0")
                && let Some(t) = tiff_exposure(&seg[6..])
            {
                return Some(t);
            }
            i += 2 + n;
        }
    }
    None
}

fn tiff_exposure(t: &[u8]) -> Option<f64> {
    let little = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u32> {
        let s: [u8; 2] = t.get(o..o + 2)?.try_into().ok()?;
        Some(u32::from(if little {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        }))
    };
    let u32_at = |o: usize| -> Option<u32> {
        let s: [u8; 4] = t.get(o..o + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };
    let u64_at = |o: usize| -> Option<u64> {
        let s: [u8; 8] = t.get(o..o + 8)?.try_into().ok()?;
        Some(if little {
            u64::from_le_bytes(s)
        } else {
            u64::from_be_bytes(s)
        })
    };
    // Value of entry `at` (12 bytes) as a number.
    let value = |at: usize| -> Option<f64> {
        let kind = u16_at(at + 2)?;
        let place = |size: usize| -> Option<usize> {
            if size <= 4 {
                Some(at + 8)
            } else {
                Some(u32_at(at + 8)? as usize)
            }
        };
        let x = match kind {
            3 => f64::from(u16_at(place(2)?)?),
            4 => f64::from(u32_at(place(4)?)?),
            5 => {
                let o = place(8)?;
                f64::from(u32_at(o)?) / f64::from(u32_at(o + 4)?)
            }
            10 => {
                let o = place(8)?;
                f64::from(u32_at(o)? as i32) / f64::from(u32_at(o + 4)? as i32)
            }
            11 => f64::from(f32::from_bits(u32_at(place(4)?)?)),
            12 => f64::from_bits(u64_at(place(8)?)?),
            _ => return None,
        };
        (x.is_finite() && x > 0.).then_some(x)
    };
    let find = |ifd: usize, tag: u32| -> Option<usize> {
        let n = u16_at(ifd)? as usize;
        (0..n.min(4096))
            .map(|k| ifd + 2 + 12 * k)
            .find(|&at| u16_at(at) == Some(tag))
    };
    let ifd0 = u32_at(4)? as usize;
    if let Some(at) = find(ifd0, 0x829A) {
        return value(at);
    }
    let sub = find(ifd0, 0x8769)?;
    let sub = u32_at(sub + 8)? as usize;
    value(find(sub, 0x829A)?)
}

// ----------------------------------------------------------- camresponse ---

fn hat(z: f64) -> f64 {
    z.min(255. - z).max(0.)
}

/// Linear pixel indices used as Debevec samples.
fn samples(h: usize, w: usize) -> Vec<usize> {
    let n = h * w;
    if n <= MAX_SAMPLES {
        return (0..n).collect();
    }
    let k = ((n as f64) / MAX_SAMPLES as f64).sqrt().ceil() as usize;
    (0..w)
        .step_by(k)
        .flat_map(|c| (0..h).step_by(k).map(move |r| r + c * h))
        .collect()
}

/// Least-squares solution of the Debevec-Malik system for one channel:
/// rows w(z)(g(z) - lnE_i) = w(z) ln t_j, g(128) = 0 and
/// lambda w(z)(g(z-1) - 2 g(z) + g(z+1)) = 0 for z = 1..254. The normal
/// equations are reduced to the 256 response values (the radiance block is
/// diagonal), factored once by Cholesky and refined against the original
/// residual so the result matches a QR/SVD least-squares solve.
fn debevec(e: &Engine, z: &[Vec<u8>], ln_t: &[f64]) -> Result<Vec<f64>> {
    let n = z[0].len();
    let obs: Vec<usize> = (0..n)
        .filter(|&i| z.iter().any(|plane| hat(f64::from(plane[i])) > 0.))
        .collect();
    if obs.is_empty() {
        return Err(
            "camresponse: every sampled pixel is fully under- or overexposed in all images".into(),
        );
    }
    // Normal matrix of the response block, coupling and radiance diagonal.
    let mut s = DMatrix::<f64>::zeros(256, 256);
    let mut diag = vec![0.; obs.len()];
    for (k, &i) in obs.iter().enumerate() {
        basic::poll(e, k)?;
        for plane in z {
            let zz = plane[i] as usize;
            let w2 = hat(zz as f64).powi(2);
            s[(zz, zz)] += w2;
            diag[k] += w2;
        }
    }
    s[(128, 128)] += 1.;
    for zz in 1..255 {
        let sm = LAMBDA * hat(zz as f64);
        let c = [sm, -2. * sm, sm];
        for a in 0..3 {
            for b in 0..3 {
                s[(zz - 1 + a, zz - 1 + b)] += c[a] * c[b];
            }
        }
    }
    // Schur complement: S = Gg - C D^-1 C^T, C[z,k] = -sum of w^2.
    for (k, &i) in obs.iter().enumerate() {
        basic::poll(e, k)?;
        for pa in z {
            let za = pa[i] as usize;
            let ca = hat(za as f64).powi(2);
            for pb in z {
                let zb = pb[i] as usize;
                s[(za, zb)] -= ca * hat(zb as f64).powi(2) / diag[k];
            }
        }
    }
    let chol = nalgebra::linalg::Cholesky::new(s).ok_or_else(|| {
        "camresponse: the exposures do not determine the response curve (use more distinct exposures)"
            .to_owned()
    })?;
    let mut g = vec![0.; 256];
    let mut lne = vec![0.; obs.len()];
    for _ in 0..4 {
        e.check_cancel()?;
        // A^T (b - A x), split into the response and radiance parts.
        let mut rg = vec![0.; 256];
        let mut re = vec![0.; obs.len()];
        for (k, &i) in obs.iter().enumerate() {
            for (j, plane) in z.iter().enumerate() {
                let zz = plane[i] as usize;
                let w = hat(zz as f64);
                let r = w * ln_t[j] - w * (g[zz] - lne[k]);
                rg[zz] += w * r;
                re[k] -= w * r;
            }
        }
        rg[128] -= g[128];
        for zz in 1..255 {
            let sm = LAMBDA * hat(zz as f64);
            let r = -sm * (g[zz - 1] - 2. * g[zz] + g[zz + 1]);
            rg[zz - 1] += sm * r;
            rg[zz] -= 2. * sm * r;
            rg[zz + 1] += sm * r;
        }
        // Reduce: rg' = rg - C D^-1 re.
        let mut reduced = rg.clone();
        for (k, &i) in obs.iter().enumerate() {
            for plane in z {
                let zz = plane[i] as usize;
                reduced[zz] += hat(zz as f64).powi(2) * re[k] / diag[k];
            }
        }
        let dg = chol.solve(&DVector::from_vec(reduced));
        for (k, &i) in obs.iter().enumerate() {
            let mut acc = re[k];
            for plane in z {
                let zz = plane[i] as usize;
                acc += hat(zz as f64).powi(2) * dg[zz];
            }
            lne[k] += acc / diag[k];
        }
        for (gz, d) in g.iter_mut().zip(dg.iter()) {
            *gz += d;
        }
    }
    if g.iter().any(|x| !x.is_finite()) {
        return Err("camresponse: the response curve could not be determined".into());
    }
    Ok(g)
}

fn camresponse(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const NAME: &str = "camresponse";
    if a.is_empty() {
        return Err(format!("{NAME}: not enough input arguments"));
    }
    let stack = load(e, NAME, &a[0], out)?;
    let mut times = None;
    for (key, v) in pairs(e, NAME, &a[1..])? {
        match key.as_str() {
            "exposuretimes" => times = Some(positive(NAME, "ExposureTimes", v, stack.imgs.len())?),
            _ => return Err(format!("{NAME}: unknown parameter '{key}'")),
        }
    }
    let f = &stack.imgs[0];
    if f.kind != Kind::Typed(NumericClass::Uint8) {
        return Err(format!(
            "{NAME}: images must be uint8, not {} (other classes are not supported yet)",
            class_name(f.kind)
        ));
    }
    let times = match times {
        Some(t) => t,
        None => exif_times(NAME, &stack)?,
    };
    let ln_t: Vec<f64> = times.iter().map(|t| t.ln()).collect();
    if ln_t.iter().all(|&t| t == ln_t[0]) {
        return Err(format!("{NAME}: exposure times must not all be equal"));
    }
    let (h, w, c) = (f.h, f.w, f.c);
    let idx = samples(h, w);
    let mut data = Vec::with_capacity(256 * c);
    for ch in 0..c {
        let planes: Vec<Vec<u8>> = stack
            .imgs
            .iter()
            .map(|im| {
                let plane = &im.data[ch * h * w..(ch + 1) * h * w];
                idx.iter().map(|&i| plane[i] as u8).collect()
            })
            .collect();
        data.extend(debevec(e, &planes, &ln_t)?);
    }
    store(e, &[256, c], data, Kind::Double)
}

// --------------------------------------------------------------- makehdr ---

fn makehdr(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const NAME: &str = "makehdr";
    if a.is_empty() {
        return Err(format!("{NAME}: not enough input arguments"));
    }
    let stack = load(e, NAME, &a[0], out)?;
    let p = stack.imgs.len();
    let f = &stack.imgs[0];
    let (h, w, c, kind) = (f.h, f.w, f.c, f.kind);
    let integer = match kind {
        Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16) => true,
        Kind::Double | Kind::Typed(NumericClass::Single) => false,
        k => {
            return Err(format!(
                "{NAME}: images must be uint8, uint16, single or double, not {}",
                class_name(k)
            ));
        }
    };
    let (_, top) = range(kind);
    let mut exposure: Option<(&str, &Value)> = None;
    let (mut lo, mut hi) = (0.02 * top, 0.98 * top);
    let mut crf: Option<&Value> = None;
    for (key, v) in pairs(e, NAME, &a[1..])? {
        match key.as_str() {
            "basefile" | "exposurevalues" | "relativeexposure" => {
                if exposure.is_some() {
                    return Err(format!(
                        "{NAME}: specify only one of 'BaseFile', 'ExposureValues' and 'RelativeExposure'"
                    ));
                }
                exposure = Some((
                    match key.as_str() {
                        "basefile" => "BaseFile",
                        "exposurevalues" => "ExposureValues",
                        _ => "RelativeExposure",
                    },
                    v,
                ));
            }
            "minimumlimit" => lo = real_scalar(NAME, "MinimumLimit", v)?,
            "maximumlimit" => hi = real_scalar(NAME, "MaximumLimit", v)?,
            "cameraresponse" => crf = Some(v),
            _ => return Err(format!("{NAME}: unknown parameter '{key}'")),
        }
    }
    if lo > hi {
        return Err(format!("{NAME}: MinimumLimit must not exceed MaximumLimit"));
    }
    // Relative exposure of every image.
    let by_time = |t: Vec<f64>, base: Option<usize>| -> Vec<f64> {
        let base = base.unwrap_or_else(|| {
            let mut order: Vec<usize> = (0..t.len()).collect();
            order.sort_by(|&x, &y| t[x].total_cmp(&t[y]));
            order[(t.len() - 1) / 2]
        });
        t.iter().map(|x| x / t[base]).collect()
    };
    let rel = match exposure {
        Some(("RelativeExposure", v)) => positive(NAME, "RelativeExposure", v, p)?,
        Some(("ExposureValues", v)) => {
            let ev = vector(NAME, "ExposureValues", v, p)?;
            by_time(ev.iter().map(|x| (-x).exp2()).collect(), None)
        }
        Some((_, v)) => {
            let base =
                basic::text(e, v).ok_or_else(|| format!("{NAME}: BaseFile must be a file name"))?;
            let names = stack
                .names
                .as_ref()
                .ok_or_else(|| format!("{NAME}: BaseFile requires the images as file names"))?;
            let leaf = |s: &str| {
                std::path::Path::new(s)
                    .file_name()
                    .map(|x| x.to_os_string())
            };
            let index = names
                .iter()
                .position(|n| *n == base)
                .or_else(|| names.iter().position(|n| leaf(n) == leaf(&base)))
                .ok_or_else(|| {
                    format!("{NAME}: BaseFile '{base}' is not one of the input files")
                })?;
            by_time(exif_times(NAME, &stack)?, Some(index))
        }
        None => by_time(exif_times(NAME, &stack)?, None),
    };
    if rel.iter().any(|r| !r.is_finite() || *r <= 0.) {
        return Err(format!(
            "{NAME}: relative exposures must be positive and finite"
        ));
    }
    let ln_r: Vec<f64> = rel.iter().map(|r| r.ln()).collect();
    // Camera response table, one column per channel.
    let table = match crf {
        None => None,
        Some(v) => {
            if !integer {
                return Err(format!(
                    "{NAME}: CameraResponse requires uint8 or uint16 images"
                ));
            }
            let rows = top as usize + 1;
            let d = v.dims();
            let x = basic::numbers(v)
                .filter(|_| d.len() == 2)
                .ok_or_else(|| format!("{NAME}: CameraResponse must be a numeric matrix"))?;
            if d[0] != rows || d[1] != c {
                return Err(format!(
                    "{NAME}: CameraResponse must be {rows}-by-{c} for these images, not {}-by-{}",
                    d[0], d[1]
                ));
            }
            if x.iter().any(|v| !v.is_finite()) {
                return Err(format!("{NAME}: CameraResponse values must be finite"));
            }
            Some((x, rows))
        }
    };
    let plane = h * w;
    let total = plane * c;
    bounded(e, NAME, total, p + 2)?;
    e.preflight_elements(total)?;
    let mut data = Vec::with_capacity(total);
    for i in 0..total {
        basic::poll(e, i)?;
        let ch = i / plane;
        let (mut sw, mut acc) = (0., 0.);
        let mut best = (f64::INFINITY, 0.);
        for (j, im) in stack.imgs.iter().enumerate() {
            let v = im.data[i];
            let term = match &table {
                Some((g, rows)) => g[ch * rows + v as usize] - ln_r[j],
                None => v / top / rel[j],
            };
            let dist = if v < lo {
                lo - v
            } else if v > hi {
                v - hi
            } else {
                0.
            };
            if dist < best.0 {
                best = (dist, term);
            }
            if dist == 0. {
                let wt = v.min(top - v).max(0.);
                sw += wt;
                acc += wt * term;
            }
        }
        let value = if sw > 0. { acc / sw } else { best.1 };
        data.push(if table.is_some() { value.exp() } else { value });
    }
    let dims: Vec<usize> = if c == 1 { vec![h, w] } else { vec![h, w, c] };
    store(e, &dims, data, Kind::Typed(NumericClass::Single))
}

// --------------------------------------------------------- blendexposure ---

/// Symmetric (half-sample) index fold into 0..n.
fn fold(i: isize, n: usize) -> usize {
    let n2 = 2 * n as isize;
    let m = i.rem_euclid(n2) as usize;
    if m < n { m } else { 2 * n - 1 - m }
}

/// A column-major h-by-w plane.
#[derive(Clone)]
struct Plane {
    h: usize,
    w: usize,
    d: Vec<f64>,
}

impl Plane {
    fn blur_rows(&self) -> Plane {
        let (h, w) = (self.h, self.w);
        let mut d = vec![0.; h * w];
        for c in 0..w {
            let col = &self.d[c * h..(c + 1) * h];
            for r in 0..h {
                d[c * h + r] = (0..5)
                    .map(|t| KERNEL[t] * col[fold(r as isize + t as isize - 2, h)])
                    .sum();
            }
        }
        Plane { h, w, d }
    }
    fn blur_cols(&self) -> Plane {
        let (h, w) = (self.h, self.w);
        let mut d = vec![0.; h * w];
        for c in 0..w {
            for (t, k) in KERNEL.iter().enumerate() {
                let src = fold(c as isize + t as isize - 2, w);
                for r in 0..h {
                    d[c * h + r] += k * self.d[src * h + r];
                }
            }
        }
        Plane { h, w, d }
    }
    fn down(&self) -> Plane {
        let b = self.blur_rows().blur_cols();
        let (h, w) = (self.h.div_ceil(2), self.w.div_ceil(2));
        let mut d = Vec::with_capacity(h * w);
        for c in 0..w {
            for r in 0..h {
                d.push(b.d[2 * c * b.h + 2 * r]);
            }
        }
        Plane { h, w, d }
    }
    /// Zero insertion to h-by-w, then a normalized 5-tap blur per axis.
    fn up(&self, h: usize, w: usize) -> Plane {
        let norm = |n: usize| -> Vec<f64> {
            (0..n)
                .map(|x| {
                    (0..5)
                        .filter(|&t| fold(x as isize + t as isize - 2, n).is_multiple_of(2))
                        .map(|t| KERNEL[t])
                        .sum()
                })
                .collect()
        };
        // Rows first.
        let mut z = Plane {
            h,
            w: self.w,
            d: vec![0.; h * self.w],
        };
        for c in 0..self.w {
            for r in 0..self.h {
                z.d[c * h + 2 * r] = self.d[c * self.h + r];
            }
        }
        let mut z = z.blur_rows();
        let nr = norm(h);
        for col in z.d.chunks_mut(h) {
            col.iter_mut().zip(&nr).for_each(|(x, n)| *x /= n);
        }
        let mut y = Plane {
            h,
            w,
            d: vec![0.; h * w],
        };
        for c in 0..self.w {
            y.d[2 * c * h..(2 * c + 1) * h].copy_from_slice(&z.d[c * h..(c + 1) * h]);
        }
        let mut y = y.blur_cols();
        let nc = norm(w);
        for (col, n) in y.d.chunks_mut(h).zip(&nc) {
            col.iter_mut().for_each(|x| *x /= n);
        }
        y
    }
}

fn gaussian(p: Plane, levels: usize) -> Vec<Plane> {
    let mut out = vec![p];
    for _ in 1..levels {
        let next = out.last().unwrap().down();
        out.push(next);
    }
    out
}

fn laplacian(p: Plane, levels: usize) -> Vec<Plane> {
    let g = gaussian(p, levels);
    let mut out = Vec::with_capacity(levels);
    for l in 0..levels - 1 {
        let u = g[l + 1].up(g[l].h, g[l].w);
        out.push(Plane {
            h: g[l].h,
            w: g[l].w,
            d: g[l].d.iter().zip(&u.d).map(|(a, b)| a - b).collect(),
        });
    }
    out.push(g[levels - 1].clone());
    out
}

fn flag(name: &str, what: &str, v: &Value) -> Result<bool> {
    match basic::numbers(v) {
        Some(x) if x.len() == 1 && !x[0].is_nan() && !matches!(v, Value::Text(_)) => Ok(x[0] != 0.),
        _ => Err(format!("{name}: {what} must be true or false")),
    }
}

fn blendexposure(e: &mut Engine, a: &[Value]) -> Result<Value> {
    const NAME: &str = "blendexposure";
    let split = a
        .iter()
        .position(|v| basic::text(e, v).is_some())
        .unwrap_or(a.len());
    if split > MAX_EXPOSURES {
        return Err(format!(
            "{NAME}: at most {MAX_EXPOSURES} exposures are supported"
        ));
    }
    let imgs = a[..split]
        .iter()
        .map(|v| image(e, NAME, v))
        .collect::<Result<Vec<_>>>()?;
    uniform(NAME, &imgs)?;
    let (mut wc, mut ws, mut we, mut reduce) = (1., 1., 1., true);
    for (key, v) in pairs(e, NAME, &a[split..])? {
        let exponent = |what: &str| -> Result<f64> {
            let x = real_scalar(NAME, what, v)?;
            if x < 0. {
                return Err(format!("{NAME}: {what} must be nonnegative"));
            }
            Ok(x)
        };
        match key.as_str() {
            "contrast" => wc = exponent("Contrast")?,
            "saturation" => ws = exponent("Saturation")?,
            "wellexposedness" => we = exponent("WellExposedness")?,
            "reducestronglight" => reduce = flag(NAME, "ReduceStrongLight", v)?,
            _ => return Err(format!("{NAME}: unknown parameter '{key}'")),
        }
    }
    let f = &imgs[0];
    let (h, w, c, kind) = (f.h, f.w, f.c, f.kind);
    if !matches!(
        kind,
        Kind::Double
            | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err(format!(
            "{NAME}: images must be uint8, uint16, single or double, not {}",
            class_name(kind)
        ));
    }
    let (lo, top) = range(kind);
    let plane = h * w;
    bounded(e, NAME, plane * c, 3 * imgs.len() + 8)?;
    e.preflight_elements(plane * c)?;
    // Unit-range planes and per-image weights.
    let units: Vec<Vec<f64>> = imgs
        .iter()
        .map(|im| im.data.iter().map(|&v| (v - lo) / top).collect())
        .collect();
    let mut weights = Vec::with_capacity(units.len());
    let mut grays = Vec::with_capacity(units.len());
    for u in &units {
        e.check_cancel()?;
        let gray: Vec<f64> = if c == 3 {
            (0..plane)
                .map(|i| 0.2989 * u[i] + 0.5870 * u[plane + i] + 0.1140 * u[2 * plane + i])
                .collect()
        } else {
            u.clone()
        };
        let mut wt = vec![0.; plane];
        for col in 0..w {
            basic::poll_column(e, col, h)?;
            for r in 0..h {
                let i = col * h + r;
                let at = |rr: isize, cc: isize| gray[fold(cc, w) * h + fold(rr, h)];
                let (ri, ci) = (r as isize, col as isize);
                let lap = at(ri - 1, ci) + at(ri + 1, ci) + at(ri, ci - 1) + at(ri, ci + 1)
                    - 4. * gray[i];
                let sat = if c == 3 {
                    let m = (u[i] + u[plane + i] + u[2 * plane + i]) / 3.;
                    (((u[i] - m).powi(2)
                        + (u[plane + i] - m).powi(2)
                        + (u[2 * plane + i] - m).powi(2))
                        / 3.)
                        .sqrt()
                } else {
                    1.
                };
                let well: f64 = (0..c)
                    .map(|k| (-(u[k * plane + i] - 0.5).powi(2) / (2. * SIGMA * SIGMA)).exp())
                    .product();
                wt[i] = lap.abs().powf(wc) * sat.powf(ws) * well.powf(we);
            }
        }
        weights.push(wt);
        grays.push(gray);
    }
    if reduce {
        for i in 0..plane {
            if grays.iter().all(|g| g[i] > STRONG) {
                continue;
            }
            for (wt, g) in weights.iter_mut().zip(&grays) {
                if g[i] > STRONG {
                    wt[i] = 0.;
                }
            }
        }
    }
    for wt in &mut weights {
        wt.iter_mut().for_each(|x| *x += 1e-12);
    }
    for i in 0..plane {
        let total: f64 = weights.iter().map(|wt| wt[i]).sum();
        weights.iter_mut().for_each(|wt| wt[i] /= total);
    }
    let levels = (usize::BITS - 1 - h.min(w).leading_zeros()).max(1) as usize;
    let mut result = Vec::with_capacity(plane * c);
    for ch in 0..c {
        let mut blended: Option<Vec<Plane>> = None;
        for (u, wt) in units.iter().zip(&weights) {
            e.check_cancel()?;
            let gp = gaussian(
                Plane {
                    h,
                    w,
                    d: wt.clone(),
                },
                levels,
            );
            let lp = laplacian(
                Plane {
                    h,
                    w,
                    d: u[ch * plane..(ch + 1) * plane].to_vec(),
                },
                levels,
            );
            let part: Vec<Plane> = lp
                .into_iter()
                .zip(&gp)
                .map(|(l, g)| Plane {
                    h: l.h,
                    w: l.w,
                    d: l.d.iter().zip(&g.d).map(|(x, y)| x * y).collect(),
                })
                .collect();
            blended = Some(match blended {
                None => part,
                Some(mut acc) => {
                    for (a, b) in acc.iter_mut().zip(&part) {
                        a.d.iter_mut().zip(&b.d).for_each(|(x, y)| *x += y);
                    }
                    acc
                }
            });
        }
        let pyr = blended.expect("at least two exposures");
        let mut r = pyr[levels - 1].clone();
        for l in (0..levels - 1).rev() {
            let u = r.up(pyr[l].h, pyr[l].w);
            r = Plane {
                h: pyr[l].h,
                w: pyr[l].w,
                d: pyr[l].d.iter().zip(&u.d).map(|(x, y)| x + y).collect(),
            };
        }
        result.extend(r.d.into_iter().map(|x| lo + x.clamp(0., 1.) * top));
    }
    let dims: Vec<usize> = if c == 1 { vec![h, w] } else { vec![h, w, c] };
    store(e, &dims, result, kind)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_hdr` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_hdr, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_hdr::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_hdr::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
