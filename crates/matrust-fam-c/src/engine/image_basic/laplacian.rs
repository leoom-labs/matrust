//! Fast local Laplacian filtering (`locallapfilt`) and edge-aware local
//! contrast enhancement (`localcontrast`).
//!
//! Algorithm: Paris, Hasinoff, and Kautz, "Local Laplacian Filters: Edge-aware
//! Image Processing with a Laplacian Pyramid" (SIGGRAPH 2011) for the
//! remapping function, and Aubry, Paris, Hasinoff, Kautz, and Durand, "Fast
//! Local Laplacian Filters: Theory and Applications" (ACM TOG 2014) for the
//! sampled-intensity-levels pyramid interpolation.
use super::{Img, Kind, image, numbers, poll, text, to_value};
use crate::engine::Value;
use crate::{Engine, NumericClass, Result};

const MAX_WORK: usize = 256_000_000;
const KERNEL_1D: [f64; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
const GRAY_WEIGHTS: [f64; 3] = [0.298936021293775, 0.587043074451121, 0.114020904255103];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    Luminance,
    Separate,
}

struct Plane {
    h: usize,
    w: usize,
    data: Vec<f64>,
}

fn scalar(v: &Value, name: &str, what: &str) -> Result<f64> {
    numbers(v)
        .filter(|a| a.len() == 1 && a[0].is_finite())
        .map(|a| a[0])
        .ok_or_else(|| format!("{name}: {what} must be a finite numeric scalar"))
}

fn validate_image(e: &Engine, name: &str, args: &[Value]) -> Result<Img> {
    let a = args
        .first()
        .ok_or_else(|| format!("{name}: not enough input arguments"))?;
    let img = image(e, name, a)?;
    if img.h == 0 || img.w == 0 || img.c == 0 {
        return Err(format!("{name}: image must be nonempty"));
    }
    if img.c != 1 && img.c != 3 {
        return Err(format!("{name}: expected a grayscale or RGB image"));
    }
    let supported = matches!(
        img.kind,
        Kind::Double
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Int16
            )
    );
    if !supported {
        return Err(format!(
            "{name}: expected double, single, uint8, uint16, or int16 image, not {}",
            img.kind.name()
        ));
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: image must be finite"));
    }
    Ok(img)
}

fn to_unit(kind: Kind, v: f64) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => v / 255.0,
        Kind::Typed(NumericClass::Uint16) => v / 65535.0,
        Kind::Typed(NumericClass::Int16) => (v + 32768.0) / 65535.0,
        _ => v,
    }
}

fn from_unit(kind: Kind, v: f64) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => v * 255.0,
        Kind::Typed(NumericClass::Uint16) => v * 65535.0,
        Kind::Typed(NumericClass::Int16) => v * 65535.0 - 32768.0,
        _ => v,
    }
}

fn auto_levels(sigma: f64) -> usize {
    (2.0 / sigma).ceil().clamp(10.0, 100.0) as usize
}

fn pyramid_element_count(mut h: usize, mut w: usize) -> usize {
    let mut total = h.saturating_mul(w);
    while h > 1 || w > 1 {
        h = h.div_ceil(2);
        w = w.div_ceil(2);
        total = total.saturating_add(h.saturating_mul(w));
    }
    total
}

fn downsample(p: &Plane) -> Plane {
    let nh = p.h.div_ceil(2);
    let nw = p.w.div_ceil(2);
    // Horizontal pass at even columns, all rows.
    let mut tmp = vec![0.0; p.h * nw];
    for x_out in 0..nw {
        let x = 2 * x_out;
        let dst = &mut tmp[x_out * p.h..(x_out + 1) * p.h];
        for (k, &wk) in KERNEL_1D.iter().enumerate() {
            let ix = (x as isize + k as isize - 2).clamp(0, p.w as isize - 1) as usize;
            let src = &p.data[ix * p.h..(ix + 1) * p.h];
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                *d += wk * s;
            }
        }
    }
    // Vertical pass at even rows, all downsampled columns.
    let mut out = vec![0.0; nh * nw];
    for x_out in 0..nw {
        let src_col = &tmp[x_out * p.h..(x_out + 1) * p.h];
        let dst_col = &mut out[x_out * nh..(x_out + 1) * nh];
        for (y_out, dst_val) in dst_col.iter_mut().enumerate() {
            let y = 2 * y_out;
            let mut acc = 0.0;
            for (k, &wk) in KERNEL_1D.iter().enumerate() {
                let iy = (y as isize + k as isize - 2).clamp(0, p.h as isize - 1) as usize;
                acc += wk * src_col[iy];
            }
            *dst_val = acc;
        }
    }
    Plane {
        h: nh,
        w: nw,
        data: out,
    }
}

fn upsample(coarse: &Plane, target_h: usize, target_w: usize) -> Plane {
    // Horizontal upsample to (coarse.h, target_w).
    let mut tmp = vec![0.0; coarse.h * target_w];
    for x in 0..target_w {
        let dst = &mut tmp[x * coarse.h..(x + 1) * coarse.h];
        for (k, &wk) in KERNEL_1D.iter().enumerate() {
            let pos = x as isize + k as isize - 2;
            if pos.rem_euclid(2) == 0 {
                let ix = (pos / 2).clamp(0, coarse.w as isize - 1) as usize;
                let src = &coarse.data[ix * coarse.h..(ix + 1) * coarse.h];
                let w2 = 2.0 * wk;
                for (d, &s) in dst.iter_mut().zip(src.iter()) {
                    *d += w2 * s;
                }
            }
        }
    }
    // Vertical upsample to (target_h, target_w).
    let mut out = vec![0.0; target_h * target_w];
    for x in 0..target_w {
        let src_col = &tmp[x * coarse.h..(x + 1) * coarse.h];
        let dst_col = &mut out[x * target_h..(x + 1) * target_h];
        for (y, dst_val) in dst_col.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (k, &wk) in KERNEL_1D.iter().enumerate() {
                let pos = y as isize + k as isize - 2;
                if pos.rem_euclid(2) == 0 {
                    let iy = (pos / 2).clamp(0, coarse.h as isize - 1) as usize;
                    acc += (2.0 * wk) * src_col[iy];
                }
            }
            *dst_val = acc;
        }
    }
    Plane {
        h: target_h,
        w: target_w,
        data: out,
    }
}

fn build_gaussian_pyramid(img: Plane) -> Vec<Plane> {
    let mut pyr = Vec::new();
    let mut cur = img;
    while cur.h > 1 || cur.w > 1 {
        let next = downsample(&cur);
        pyr.push(cur);
        cur = next;
    }
    pyr.push(cur);
    pyr
}

fn build_laplacian_pyramid(img: Plane, n_levels: usize) -> Vec<Plane> {
    let mut gp = Vec::with_capacity(n_levels);
    let mut cur = img;
    for l in 0..n_levels {
        if l + 1 < n_levels {
            let next = downsample(&cur);
            gp.push(cur);
            cur = next;
        } else {
            gp.push(cur);
            break;
        }
    }
    let mut lp = Vec::with_capacity(n_levels - 1);
    for l in 0..n_levels - 1 {
        let up = upsample(&gp[l + 1], gp[l].h, gp[l].w);
        let diff: Vec<f64> = gp[l]
            .data
            .iter()
            .zip(up.data.iter())
            .map(|(&g, &u)| g - u)
            .collect();
        lp.push(Plane {
            h: gp[l].h,
            w: gp[l].w,
            data: diff,
        });
    }
    lp
}

fn remap_value(i: f64, g0: f64, sigma: f64, alpha: f64, beta: f64) -> f64 {
    let d = i - g0;
    let abs_d = d.abs();
    if abs_d <= sigma {
        if abs_d == 0.0 {
            g0
        } else {
            g0 + d.signum() * sigma * (abs_d / sigma).powf(alpha)
        }
    } else {
        g0 + d.signum() * (beta * (abs_d - sigma) + sigma)
    }
}

/// Remapping-curve parameters shared by `filter_plane` and `run_locallapfilt`.
#[derive(Clone, Copy)]
struct Remap {
    sigma: f64,
    alpha: f64,
    beta: f64,
}

fn filter_plane(
    e: &Engine,
    steps: &mut usize,
    plane: &[f64],
    h: usize,
    w: usize,
    remap: Remap,
    num_levels: usize,
) -> Result<Vec<f64>> {
    let Remap { sigma, alpha, beta } = remap;
    let mut imin = f64::INFINITY;
    let mut imax = f64::NEG_INFINITY;
    for &v in plane {
        if v < imin {
            imin = v;
        }
        if v > imax {
            imax = v;
        }
    }
    if imax == imin {
        return Ok(plane.to_vec());
    }

    let gp = build_gaussian_pyramid(Plane {
        h,
        w,
        data: plane.to_vec(),
    });
    let n_pyr = gp.len();
    let mut out_lp: Vec<Plane> = gp[..n_pyr - 1]
        .iter()
        .map(|g| Plane {
            h: g.h,
            w: g.w,
            data: vec![0.0; g.h * g.w],
        })
        .collect();

    let step = if num_levels > 1 {
        (imax - imin) / (num_levels - 1) as f64
    } else {
        1.0
    };

    for k in 0..num_levels {
        poll(e, *steps)?;
        *steps = steps.wrapping_add(1);
        let g0 = if num_levels == 1 {
            0.5 * (imin + imax)
        } else {
            imin + k as f64 * step
        };
        let remapped: Vec<f64> = plane
            .iter()
            .map(|&v| remap_value(v, g0, sigma, alpha, beta))
            .collect();
        let lp_k = build_laplacian_pyramid(
            Plane {
                h,
                w,
                data: remapped,
            },
            n_pyr,
        );
        for l in 0..n_pyr - 1 {
            let g_data = &gp[l].data;
            let lp_data = &lp_k[l].data;
            let out_data = &mut out_lp[l].data;
            for idx in 0..out_data.len() {
                poll(e, *steps)?;
                *steps = steps.wrapping_add(1);
                let w_k = if num_levels == 1 {
                    1.0
                } else {
                    let g_val = g_data[idx].clamp(imin, imax);
                    (1.0 - (g_val - g0).abs() / step).max(0.0)
                };
                out_data[idx] += w_k * lp_data[idx];
            }
        }
    }

    let mut cur = Plane {
        h: gp[n_pyr - 1].h,
        w: gp[n_pyr - 1].w,
        data: gp[n_pyr - 1].data.clone(),
    };
    for l in (0..n_pyr - 1).rev() {
        let up = upsample(&cur, gp[l].h, gp[l].w);
        let data: Vec<f64> = out_lp[l]
            .data
            .iter()
            .zip(up.data.iter())
            .map(|(&lp_v, &up_v)| lp_v + up_v)
            .collect();
        cur = Plane {
            h: gp[l].h,
            w: gp[l].w,
            data,
        };
    }
    Ok(cur.data)
}

fn run_locallapfilt(
    e: &Engine,
    name: &str,
    img: Img,
    remap: Remap,
    color_mode: ColorMode,
    num_levels: Option<usize>,
) -> Result<Value> {
    let sigma = remap.sigma;
    let levels = num_levels.unwrap_or_else(|| auto_levels(sigma));
    let pyr_elems = pyramid_element_count(img.h, img.w);
    let channels = if img.c == 3 && color_mode == ColorMode::Separate {
        3usize
    } else {
        1usize
    };
    let work = channels.saturating_mul(levels).saturating_mul(pyr_elems);
    if work > MAX_WORK
        || pyr_elems.saturating_mul(4) > super::super::limits::memory_units(&e.limits)
    {
        return Err(format!("{name}: workspace or work limit exceeded"));
    }

    let n = img.h * img.w;
    let unit_data: Vec<f64> = img.data.iter().map(|&v| to_unit(img.kind, v)).collect();
    let mut steps = 0usize;

    let out_unit = if img.c == 1 {
        filter_plane(e, &mut steps, &unit_data, img.h, img.w, remap, levels)?
    } else if color_mode == ColorMode::Separate {
        let mut out = Vec::with_capacity(3 * n);
        for c in 0..3 {
            let plane = &unit_data[c * n..(c + 1) * n];
            let filtered = filter_plane(e, &mut steps, plane, img.h, img.w, remap, levels)?;
            out.extend_from_slice(&filtered);
        }
        out
    } else {
        // Luminance mode: Rec. 601 luminance, filter luminance, restore colour by ratio.
        let mut lum = Vec::with_capacity(n);
        for i in 0..n {
            lum.push(
                GRAY_WEIGHTS[0] * unit_data[i]
                    + GRAY_WEIGHTS[1] * unit_data[n + i]
                    + GRAY_WEIGHTS[2] * unit_data[2 * n + i],
            );
        }
        let lum_out = filter_plane(e, &mut steps, &lum, img.h, img.w, remap, levels)?;
        let mut out = vec![0.0; 3 * n];
        for i in 0..n {
            let l_in = lum[i];
            let l_out = lum_out[i];
            if l_in > 1e-12 {
                let ratio = l_out / l_in;
                for c in 0..3 {
                    out[c * n + i] = unit_data[c * n + i] * ratio;
                }
            } else {
                for c in 0..3 {
                    out[c * n + i] = l_out;
                }
            }
        }
        out
    };

    let data: Vec<f64> = out_unit
        .into_iter()
        .map(|v| from_unit(img.kind, v))
        .collect();
    to_value(e, Img { data, ..img })
}

/// `locallapfilt(I, sigma, alpha, [beta], ['ColorMode', ...], ['NumIntensityLevels', ...])`
pub(super) fn locallapfilt(e: &Engine, args: &[Value]) -> Result<Value> {
    let img = validate_image(e, "locallapfilt", args)?;
    if args.len() < 3 {
        return Err("locallapfilt: not enough input arguments".into());
    }
    let sigma = scalar(&args[1], "locallapfilt", "sigma")?;
    let alpha = scalar(&args[2], "locallapfilt", "alpha")?;
    if sigma <= 0.0 || alpha <= 0.0 {
        return Err("locallapfilt: sigma and alpha must be positive".into());
    }
    let mut p = 3;
    let mut beta = 1.0;
    if p < args.len() && text(e, &args[p]).is_none() {
        beta = scalar(&args[p], "locallapfilt", "beta")?;
        if beta < 0.0 {
            return Err("locallapfilt: beta must be non-negative".into());
        }
        p += 1;
    }

    let mut color_mode = ColorMode::Luminance;
    let mut num_levels: Option<usize> = None;
    while p < args.len() {
        let key = text(e, &args[p])
            .ok_or("locallapfilt: expected name-value pairs")?
            .to_lowercase();
        let v = args
            .get(p + 1)
            .ok_or("locallapfilt: option needs a value")?;
        p += 2;
        match key.as_str() {
            "colormode" => {
                let s = text(e, v)
                    .ok_or("locallapfilt: ColorMode must be 'luminance' or 'separate'")?
                    .to_lowercase();
                color_mode = match s.as_str() {
                    "luminance" => ColorMode::Luminance,
                    "separate" => ColorMode::Separate,
                    _ => {
                        return Err(
                            "locallapfilt: ColorMode must be 'luminance' or 'separate'".into()
                        );
                    }
                };
            }
            "numintensitylevels" => {
                if let Some(s) = text(e, v) {
                    if s.eq_ignore_ascii_case("auto") {
                        num_levels = None;
                    } else {
                        return Err(
                            "locallapfilt: NumIntensityLevels must be 'auto' or a positive integer"
                                .into(),
                        );
                    }
                } else {
                    let n = scalar(v, "locallapfilt", "NumIntensityLevels")?;
                    if n < 1.0 || n > 65536.0 || n.fract() != 0.0 {
                        return Err(
                            "locallapfilt: NumIntensityLevels must be 'auto' or a positive integer"
                                .into(),
                        );
                    }
                    num_levels = Some(n as usize);
                }
            }
            _ => return Err(format!("locallapfilt: unknown option '{key}'")),
        }
    }

    run_locallapfilt(
        e,
        "locallapfilt",
        img,
        Remap { sigma, alpha, beta },
        color_mode,
        num_levels,
    )
}

/// `localcontrast(I, [edgeThreshold, [amount]])`
pub(super) fn localcontrast(e: &Engine, args: &[Value]) -> Result<Value> {
    let img = validate_image(e, "localcontrast", args)?;
    if args.len() > 3 {
        return Err("localcontrast: too many input arguments".into());
    }
    let edge_threshold = if let Some(v) = args.get(1) {
        let et = scalar(v, "localcontrast", "edgeThreshold")?;
        if !(0.0..=1.0).contains(&et) {
            return Err("localcontrast: edgeThreshold must be in [0, 1]".into());
        }
        et
    } else {
        0.4
    };
    let amount = if let Some(v) = args.get(2) {
        let am = scalar(v, "localcontrast", "amount")?;
        if !(-1.0..=1.0).contains(&am) {
            return Err("localcontrast: amount must be in [-1, 1]".into());
        }
        am
    } else {
        0.5
    };

    if edge_threshold == 0.0 || amount == 0.0 {
        return to_value(e, img);
    }

    let sigma = edge_threshold;
    let alpha = 2.0_f64.powf(-2.0 * amount);
    run_locallapfilt(
        e,
        "localcontrast",
        img,
        Remap {
            sigma,
            alpha,
            beta: 1.0,
        },
        ColorMode::Luminance,
        None,
    )
}
