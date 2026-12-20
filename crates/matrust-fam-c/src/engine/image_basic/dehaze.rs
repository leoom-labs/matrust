//! Haze removal (He, Sun and Tang, 2009/2013) and low-light brightening
//! by inverted dehazing (Dong et al., 2011).
use super::denoise::{means, product, range, solve};
use super::{Img, Kind, image, numbers, poll, text, to_value};
use crate::engine::Value;
use crate::{Engine, NumericClass, Result};

const MAX_WORK: usize = 256_000_000;
const DARK_PATCH: usize = 15;
const GUIDE_PATCH: usize = 15;
const GUIDE_EPS: f64 = 1e-3;
const T_MIN: f64 = 0.1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    SimpleDcp,
    ApproxDcp,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Contrast {
    Global,
    Boost,
    None,
}

fn validate_image(e: &Engine, name: &str, v: &Value) -> Result<Img> {
    let a = image(e, name, v)?;
    if a.h == 0 || a.w == 0 || ![1, 3].contains(&a.c) {
        return Err(format!(
            "{name}: expected a nonempty grayscale or RGB image"
        ));
    }
    if !matches!(
        a.kind,
        Kind::Double
            | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err(format!("{name}: unsupported image class"));
    }
    if a.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: image must be finite"));
    }
    Ok(a)
}

fn unit_scalar(v: &Value, name: &str, key: &str) -> Result<f64> {
    let x = numbers(v)
        .filter(|vals| vals.len() == 1 && vals[0].is_finite() && (0.0..=1.0).contains(&vals[0]))
        .ok_or_else(|| format!("{name}: {key} must be a finite scalar in [0, 1]"))?;
    Ok(x[0])
}

fn bool_scalar(v: &Value, name: &str, key: &str) -> Result<bool> {
    let x = numbers(v)
        .filter(|vals| vals.len() == 1 && vals[0].is_finite() && (vals[0] == 0.0 || vals[0] == 1.0))
        .ok_or_else(|| format!("{name}: {key} must be a logical scalar"))?;
    Ok(x[0] != 0.0)
}

fn check_work(e: &Engine, name: &str, h: usize, w: usize) -> Result<()> {
    let kh = h.min(GUIDE_PATCH);
    let kw = w.min(GUIDE_PATCH);
    let workspace = (h + kh)
        .saturating_mul(w + kw)
        .saturating_add((h * w).saturating_mul(32));
    if workspace > super::super::limits::memory_units(&e.limits) || workspace > MAX_WORK {
        return Err(format!("{name}: workspace or work limit exceeded"));
    }
    Ok(())
}

/// Separable 2-D minimum filter with replicated boundaries.
fn min_filter_2d(e: &Engine, src: &[f64], h: usize, w: usize, patch: usize) -> Result<Vec<f64>> {
    if patch <= 1 {
        return Ok(src.to_vec());
    }
    let r = (patch / 2) as isize;
    let mut tmp = vec![0.0; h * w];
    for x in 0..w {
        for y in 0..h {
            poll(e, x * h + y)?;
            let mut m = f64::INFINITY;
            for dy in -r..=r {
                let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                m = m.min(src[x * h + yy]);
            }
            tmp[x * h + y] = m;
        }
    }
    let mut out = vec![0.0; h * w];
    for x in 0..w {
        for y in 0..h {
            poll(e, x * h + y)?;
            let mut m = f64::INFINITY;
            for dx in -r..=r {
                let xx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                m = m.min(tmp[xx * h + y]);
            }
            out[x * h + y] = m;
        }
    }
    Ok(out)
}

fn min_channel(data: &[f64], n: usize, c: usize) -> Vec<f64> {
    if c == 1 {
        return data[..n].to_vec();
    }
    (0..n)
        .map(|i| data[i].min(data[n + i]).min(data[2 * n + i]))
        .collect()
}

/// Guided filter of a single-channel target `src` with a 1- or 3-channel guide.
fn guided_refine(
    e: &Engine,
    src: &[f64],
    guide_data: &[f64],
    h: usize,
    w: usize,
    ng: usize,
) -> Result<Vec<f64>> {
    let n = h * w;
    let kh = h.min(GUIDE_PATCH);
    let kw = w.min(GUIDE_PATCH);
    let guides: Vec<&[f64]> = (0..ng).map(|j| &guide_data[j * n..(j + 1) * n]).collect();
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
    let mut coeff = vec![vec![0.0; n]; ng];
    let mut intercept = vec![0.0; n];
    for i in 0..n {
        poll(e, i)?;
        let mut mat = [[0.0; 3]; 3];
        let mut rhs = [0.0; 3];
        for j in 0..ng {
            rhs[j] = cross[j][i] - mg[j][i] * mp[i];
            for k in 0..ng {
                mat[j][k] =
                    cov[j][k][i] - mg[j][i] * mg[k][i] + if j == k { GUIDE_EPS } else { 0.0 };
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
    let mut out = vec![0.0; n];
    for i in 0..n {
        let mut q = mb[i];
        for j in 0..ng {
            q += ma[j][i] * guides[j][i];
        }
        out[i] = q;
    }
    Ok(out)
}

fn estimate_atmospheric_light(norm: &[f64], dark: &[f64], n: usize, c: usize) -> Vec<f64> {
    let top_k = ((0.001 * n as f64).ceil() as usize).clamp(1, n);
    let mut ranked: Vec<(f64, usize)> = dark
        .iter()
        .copied()
        .enumerate()
        .map(|(i, v)| (v, i))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut best_idx = ranked[0].1;
    let mut best_lum = -1.0;
    for &(_, idx) in ranked.iter().take(top_k) {
        let lum: f64 = (0..c).map(|z| norm[z * n + idx]).sum();
        if lum > best_lum {
            best_lum = lum;
            best_idx = idx;
        }
    }
    (0..c).map(|z| norm[z * n + best_idx]).collect()
}

fn apply_contrast(
    e: &Engine,
    j: &[f64],
    h: usize,
    w: usize,
    c: usize,
    contrast: Contrast,
    boost_amount: f64,
) -> Result<Vec<f64>> {
    let n = h * w;
    match contrast {
        Contrast::None => Ok(j.to_vec()),
        Contrast::Global => {
            let mut sorted = j.to_vec();
            sorted.sort_by(f64::total_cmp);
            let last = sorted.len() - 1;
            let lo = sorted[(0.01 * last as f64).round() as usize];
            let hi = sorted[(0.99 * last as f64).round() as usize];
            if hi <= lo + 1e-12 {
                return Ok(j.to_vec());
            }
            let span = hi - lo;
            Ok(j.iter()
                .map(|&v| ((v - lo) / span).clamp(0.0, 1.0))
                .collect())
        }
        Contrast::Boost => {
            let kh = h.min(GUIDE_PATCH);
            let kw = w.min(GUIDE_PATCH);
            let mut out = vec![0.0; j.len()];
            for z in 0..c {
                let plane = &j[z * n..(z + 1) * n];
                let mean = means(e, plane, h, w, kh, kw)?;
                for i in 0..n {
                    out[z * n + i] =
                        (plane[i] + boost_amount * (plane[i] - mean[i])).clamp(0.0, 1.0);
                }
            }
            Ok(out)
        }
    }
}

/// Dehazing options passed to `dehaze_core`.
struct DehazeOpts<'a> {
    amount: f64,
    method: Method,
    atm_light: Option<&'a [f64]>,
    contrast: Contrast,
    boost_amount: f64,
}

fn dehaze_core(
    e: &Engine,
    norm: &[f64],
    h: usize,
    w: usize,
    c: usize,
    opts: DehazeOpts<'_>,
) -> Result<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    let DehazeOpts {
        amount,
        method,
        atm_light,
        contrast,
        boost_amount,
    } = opts;
    let n = h * w;
    let patch = match method {
        Method::SimpleDcp => DARK_PATCH,
        Method::ApproxDcp => 1,
    };
    let dark = min_filter_2d(e, &min_channel(norm, n, c), h, w, patch)?;
    let light = match atm_light {
        Some(l) => l.to_vec(),
        None => estimate_atmospheric_light(norm, &dark, n, c),
    };
    if amount == 0.0 {
        return Ok((norm.to_vec(), vec![1.0; n], light));
    }
    let mut div_norm = vec![0.0; norm.len()];
    for z in 0..c {
        let denom = light[z].max(1e-6);
        for i in 0..n {
            div_norm[z * n + i] = norm[z * n + i] / denom;
        }
    }
    let dark_norm = min_filter_2d(e, &min_channel(&div_norm, n, c), h, w, patch)?;
    let t_raw: Vec<f64> = dark_norm.iter().map(|&d| 1.0 - amount * d).collect();
    let t_ref = guided_refine(e, &t_raw, norm, h, w, c)?;
    let t: Vec<f64> = t_ref.into_iter().map(|v| v.clamp(0.0, 1.0)).collect();
    let mut j = vec![0.0; norm.len()];
    for z in 0..c {
        for i in 0..n {
            j[z * n + i] =
                ((norm[z * n + i] - light[z]) / t[i].max(T_MIN) + light[z]).clamp(0.0, 1.0);
        }
    }
    let out = apply_contrast(e, &j, h, w, c, contrast, boost_amount)?;
    Ok((out, t, light))
}

fn out_meta_kind(kind: Kind) -> Kind {
    if kind == Kind::Typed(NumericClass::Single) {
        Kind::Typed(NumericClass::Single)
    } else {
        Kind::Double
    }
}

pub(in crate::engine) fn imreducehaze(
    e: &Engine,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    let name = "imreducehaze";
    if count > 3 {
        return Err(format!("{name}: too many output arguments"));
    }
    let a = validate_image(
        e,
        name,
        args.first()
            .ok_or("imreducehaze: not enough input arguments")?,
    )?;
    check_work(e, name, a.h, a.w)?;

    let mut p = 1;
    let mut amount = 1.0;
    if p < args.len() && text(e, &args[p]).is_none() {
        amount = unit_scalar(&args[p], name, "amount")?;
        p += 1;
    }

    let mut method = Method::SimpleDcp;
    let mut atm_light: Option<Vec<f64>> = None;
    let mut contrast = Contrast::Global;
    let mut boost_amount = 0.1;

    while p < args.len() {
        let k = text(e, &args[p])
            .ok_or("imreducehaze: expected name-value pairs")?
            .to_lowercase();
        let v = args
            .get(p + 1)
            .ok_or("imreducehaze: option needs a value")?;
        p += 2;
        match k.as_str() {
            "method" => {
                let s = text(e, v)
                    .ok_or("imreducehaze: Method must be 'simpledcp' or 'approxdcp'")?
                    .to_lowercase();
                method = match s.as_str() {
                    "simpledcp" => Method::SimpleDcp,
                    "approxdcp" => Method::ApproxDcp,
                    _ => {
                        return Err(
                            "imreducehaze: Method must be 'simpledcp' or 'approxdcp'".into()
                        );
                    }
                };
            }
            "atmosphericlight" => {
                let vals = numbers(v).ok_or("imreducehaze: invalid AtmosphericLight")?;
                if vals.len() != a.c
                    || vals
                        .iter()
                        .any(|x| !x.is_finite() || !(0.0..=1.0).contains(x))
                {
                    return Err(format!(
                        "imreducehaze: AtmosphericLight must be a {}-element vector in [0, 1]",
                        a.c
                    ));
                }
                atm_light = Some(vals);
            }
            "contrastenhancement" => {
                let s = text(e, v)
                    .ok_or(
                        "imreducehaze: ContrastEnhancement must be 'global', 'boost', or 'none'",
                    )?
                    .to_lowercase();
                contrast = match s.as_str() {
                    "global" => Contrast::Global,
                    "boost" => Contrast::Boost,
                    "none" => Contrast::None,
                    _ => return Err(
                        "imreducehaze: ContrastEnhancement must be 'global', 'boost', or 'none'"
                            .into(),
                    ),
                };
            }
            "boostamount" => boost_amount = unit_scalar(v, name, "BoostAmount")?,
            _ => return Err(format!("imreducehaze: unknown option '{k}'")),
        }
    }

    let scale = range(a.kind);
    let norm: Vec<f64> = a.data.iter().map(|&x| x / scale).collect();
    let (out_norm, t, light) = dehaze_core(
        e,
        &norm,
        a.h,
        a.w,
        a.c,
        DehazeOpts {
            amount,
            method,
            atm_light: atm_light.as_deref(),
            contrast,
            boost_amount,
        },
    )?;

    let out_data: Vec<f64> = if amount == 0.0 {
        a.data.clone()
    } else {
        out_norm
            .into_iter()
            .map(|x| x.clamp(0.0, 1.0) * scale)
            .collect()
    };
    let mut results = vec![to_value(
        e,
        Img {
            data: out_data,
            ..a
        },
    )?];
    let meta_kind = out_meta_kind(a.kind);
    if count >= 2 {
        results.push(to_value(
            e,
            Img {
                h: a.h,
                w: a.w,
                c: 1,
                kind: meta_kind,
                data: t,
            },
        )?);
    }
    if count >= 3 {
        results.push(to_value(
            e,
            Img {
                h: 1,
                w: a.c,
                c: 1,
                kind: meta_kind,
                data: light,
            },
        )?);
    }
    Ok(results)
}

pub(in crate::engine) fn imlocalbrighten(
    e: &Engine,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    let name = "imlocalbrighten";
    if count > 2 {
        return Err(format!("{name}: too many output arguments"));
    }
    let a = validate_image(
        e,
        name,
        args.first()
            .ok_or("imlocalbrighten: not enough input arguments")?,
    )?;
    check_work(e, name, a.h, a.w)?;

    let mut p = 1;
    let mut amount = 1.0;
    if p < args.len() && text(e, &args[p]).is_none() {
        amount = unit_scalar(&args[p], name, "amount")?;
        p += 1;
    }

    let mut alpha_blend = false;
    while p < args.len() {
        let k = text(e, &args[p])
            .ok_or("imlocalbrighten: expected name-value pairs")?
            .to_lowercase();
        let v = args
            .get(p + 1)
            .ok_or("imlocalbrighten: option needs a value")?;
        p += 2;
        match k.as_str() {
            "alphablend" => alpha_blend = bool_scalar(v, name, "AlphaBlend")?,
            _ => return Err(format!("imlocalbrighten: unknown option '{k}'")),
        }
    }

    let scale = range(a.kind);
    let n = a.h * a.w;
    let (out_data, t) = if amount == 0.0 {
        (a.data.clone(), vec![1.0; n])
    } else {
        let norm: Vec<f64> = a.data.iter().map(|&x| x / scale).collect();
        let inv: Vec<f64> = norm.iter().map(|&x| (1.0 - x).clamp(0.0, 1.0)).collect();
        let (dehazed_inv, t, _) = dehaze_core(
            e,
            &inv,
            a.h,
            a.w,
            a.c,
            DehazeOpts {
                amount,
                method: Method::ApproxDcp,
                atm_light: None,
                contrast: Contrast::None,
                boost_amount: 0.1,
            },
        )?;
        let bright: Vec<f64> = dehazed_inv
            .iter()
            .map(|&x| (1.0 - x).clamp(0.0, 1.0))
            .collect();
        let out_norm = if alpha_blend {
            let mut blended = vec![0.0; norm.len()];
            for i in 0..n {
                let alpha = if a.c == 1 {
                    norm[i].clamp(0.0, 1.0)
                } else {
                    (0.2989 * norm[i] + 0.5870 * norm[n + i] + 0.1140 * norm[2 * n + i])
                        .clamp(0.0, 1.0)
                };
                for z in 0..a.c {
                    let idx = z * n + i;
                    blended[idx] =
                        (alpha * norm[idx] + (1.0 - alpha) * bright[idx]).clamp(0.0, 1.0);
                }
            }
            blended
        } else {
            bright
        };
        (out_norm.into_iter().map(|x| x * scale).collect(), t)
    };

    let mut results = vec![to_value(
        e,
        Img {
            data: out_data,
            ..a
        },
    )?];
    if count >= 2 {
        results.push(to_value(
            e,
            Img {
                h: a.h,
                w: a.w,
                c: 1,
                kind: out_meta_kind(a.kind),
                data: t,
            },
        )?);
    }
    Ok(results)
}
