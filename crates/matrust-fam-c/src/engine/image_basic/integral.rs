//! Integral images (2-D upright/rotated, 3-D), integralKernel value objects, and integralFilter.
//! Clean room: public function docs; Crow, SIGGRAPH 1984 (summed-area tables);
//! Viola & Jones, CVPR 2001 and Lienhart & Maydt, ICIP 2002 (rotated summed-area tables).
use super::{Engine, Kind, Value, admit, image, numbers, poll, poll_column, text};
use crate::{Array, CharacterRow, Matrix, NumericClass, Result, StructArray, TypedArray};
use std::sync::Arc;

pub const KERNEL_TAG: f64 = 73.;
const PROPERTIES: [&str; 6] = [
    "BoundingBoxes",
    "Weights",
    "Coefficients",
    "Center",
    "Size",
    "Orientation",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Orientation {
    Upright,
    Rotated,
}

impl Orientation {
    fn parse(e: &Engine, v: &Value, who: &str) -> Result<Self> {
        let s = text(e, v)
            .ok_or_else(|| format!("{who}: orientation must be 'upright' or 'rotated'"))?;
        match s.to_ascii_lowercase().as_str() {
            "upright" => Ok(Self::Upright),
            "rotated" => Ok(Self::Rotated),
            _ => Err(format!(
                "{who}: unknown orientation '{s}'; expected 'upright' or 'rotated'"
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Upright => "upright",
            Self::Rotated => "rotated",
        }
    }
}

#[derive(Clone, Debug)]
struct KernelData {
    boxes: Vec<[isize; 4]>,
    weights: Vec<f64>,
    kh: usize,
    kw: usize,
    ori: Orientation,
}

fn check_budget(e: &Engine, who: &str, units: usize) -> Result<()> {
    if units > super::super::limits::memory_units(&e.limits) {
        return Err(super::super::limits::memory_error(who, &e.limits));
    }
    Ok(())
}

/// 2-D upright or 45-degree rotated integral image: `J = integralImage(I, orientation)`.
pub(super) fn integral_image(e: &Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() || args.len() > 2 {
        return Err("integralImage: expected an image and optional orientation".into());
    }
    let ori = if args.len() == 2 {
        Orientation::parse(e, &args[1], "integralImage")?
    } else {
        Orientation::Upright
    };
    let dims = args[0].dims().into_owned();
    if dims.contains(&0) {
        return Err("integralImage: image must be nonempty".into());
    }
    let (h, w) = (dims[0], dims[1]);
    let planes: usize = dims[2..].iter().product();
    let oh = h
        .checked_add(1)
        .ok_or("integralImage: output size overflows")?;
    let ow = w
        .checked_add(1)
        .ok_or("integralImage: output size overflows")?;
    admit("integralImage", oh, ow, planes)?;
    let out_elems = oh
        .checked_mul(ow)
        .and_then(|n| n.checked_mul(planes))
        .ok_or("integralImage: output size overflows")?;
    check_budget(e, "integralImage: output", out_elems)?;

    let flat = args[0].with_dims(&[h, w, planes])?;
    let img = image(e, "integralImage", &flat)?;
    let mut out = vec![0.; out_elems];
    let in_plane = h * w;
    let out_plane = oh * ow;

    for p in 0..planes {
        let src = &img.data[p * in_plane..(p + 1) * in_plane];
        let dst = &mut out[p * out_plane..(p + 1) * out_plane];
        match ori {
            Orientation::Upright => upright_plane(e, src, dst, h, w)?,
            Orientation::Rotated => rotated_plane(e, src, dst, h, w)?,
        }
    }

    let mut out_dims = vec![oh, ow];
    out_dims.extend_from_slice(&dims[2..]);
    Ok(Value::Matrix(
        Matrix::from_column_vec(oh, ow * planes, out)?.with_dims(&out_dims)?,
    ))
}

fn upright_plane(e: &Engine, src: &[f64], dst: &mut [f64], h: usize, w: usize) -> Result<()> {
    let oh = h + 1;
    // Column-wise prefix sum into dst(1..=h, 1..=w), then row-wise prefix sum.
    for c in 0..w {
        poll_column(e, c, oh)?;
        let src_col = &src[c * h..(c + 1) * h];
        let dst_col = &mut dst[(c + 1) * oh..(c + 2) * oh];
        let mut acc = 0.;
        for r in 0..h {
            acc += src_col[r];
            dst_col[r + 1] = acc;
        }
    }
    for c in 1..=w {
        poll_column(e, c, oh)?;
        let prev_base = (c - 1) * oh;
        let curr_base = c * oh;
        for r in 1..=h {
            dst[curr_base + r] += dst[prev_base + r];
        }
    }
    Ok(())
}

fn rotated_plane(e: &Engine, src: &[f64], dst: &mut [f64], h: usize, w: usize) -> Result<()> {
    // Lienhart & Maydt (2002) RSAT with zero first row and first column in `dst`.
    // `S(r, c)` for `r >= 1` is tracked across `c in -h ..= w + h` using a rolling 2-row
    // buffer so right/left boundary wedges above row `h` are exact.
    let oh = h + 1;
    let pad = h as isize;
    let buf_len = w + 2 * h + 3;
    let mut prev2 = vec![0.; buf_len];
    let mut prev1 = vec![0.; buf_len];
    let mut curr = vec![0.; buf_len];

    let img_at = |r: isize, c: isize| -> f64 {
        if r >= 0 && (r as usize) < h && c >= 0 && (c as usize) < w {
            src[(c as usize) * h + (r as usize)]
        } else {
            0.
        }
    };

    for r in 1..=h {
        curr.fill(0.);
        let span = (h - r) as isize;
        let c_start = 1 - span;
        let c_end = (w as isize) + span;
        for c in c_start..=c_end {
            poll(e, (r - 1) * w + (c - c_start) as usize)?;
            let idx = (c + pad) as usize;
            curr[idx] = if r == 1 {
                img_at(0, c - 1)
            } else {
                prev1[idx - 1] + prev1[idx + 1] - prev2[idx]
                    + img_at(r as isize - 1, c - 1)
                    + img_at(r as isize - 2, c - 1)
            };
        }
        for c in 1..=w {
            dst[c * oh + r] = curr[(c as isize + pad) as usize];
        }
        std::mem::swap(&mut prev2, &mut prev1);
        std::mem::swap(&mut prev1, &mut curr);
    }
    Ok(())
}

/// 3-D summed-volume table: `J = integralImage3(V)`.
pub(super) fn integral_image3(e: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err("integralImage3: expected a 3-D volume".into());
    }
    let dims = args[0].dims().into_owned();
    if dims.len() > 3 {
        return Err("integralImage3: input must be a 2-D or 3-D array".into());
    }
    if dims.contains(&0) {
        return Err("integralImage3: volume must be nonempty".into());
    }
    let (h, w, p) = (dims[0], dims[1], dims.get(2).copied().unwrap_or(1));
    let oh = h
        .checked_add(1)
        .ok_or("integralImage3: output size overflows")?;
    let ow = w
        .checked_add(1)
        .ok_or("integralImage3: output size overflows")?;
    let op = p
        .checked_add(1)
        .ok_or("integralImage3: output size overflows")?;
    let owp = ow
        .checked_mul(op)
        .ok_or("integralImage3: output size overflows")?;
    admit("integralImage3", oh, owp, 1)?;
    let out_elems = oh
        .checked_mul(owp)
        .ok_or("integralImage3: output size overflows")?;
    check_budget(e, "integralImage3: output", out_elems)?;

    let img = image(e, "integralImage3", &args[0])?;
    let mut out = vec![0.; out_elems];
    let out_plane = oh * ow;

    for k in 0..p {
        let z = k + 1;
        for c in 0..w {
            poll_column(e, k * w + c, h)?;
            let src_col = &img.data[k * (h * w) + c * h..k * (h * w) + (c + 1) * h];
            let dst_base = z * out_plane + (c + 1) * oh + 1;
            out[dst_base..dst_base + h].copy_from_slice(src_col);
        }
    }
    // Prefix sum along dim 1 (rows), dim 2 (cols), dim 3 (slices).
    for z in 1..=p {
        for c in 1..=w {
            poll_column(e, z * w + c, oh)?;
            let base = z * out_plane + c * oh;
            for r in 1..=h {
                out[base + r] += out[base + r - 1];
            }
        }
    }
    for z in 1..=p {
        for c in 1..=w {
            poll_column(e, z * w + c, oh)?;
            let prev = z * out_plane + (c - 1) * oh;
            let curr = z * out_plane + c * oh;
            for r in 1..=h {
                out[curr + r] += out[prev + r];
            }
        }
    }
    for z in 1..=p {
        for c in 1..=w {
            poll_column(e, z * w + c, oh)?;
            let prev = (z - 1) * out_plane + c * oh;
            let curr = z * out_plane + c * oh;
            for r in 1..=h {
                out[curr + r] += out[prev + r];
            }
        }
    }

    Ok(Value::Matrix(
        Matrix::from_column_vec(oh, owp, out)?.with_dims(&[oh, ow, op])?,
    ))
}

fn kernel_bounds(boxes: &[[isize; 4]], ori: Orientation) -> Result<(isize, isize, usize, usize)> {
    let mut x_min = isize::MAX;
    let mut y_min = isize::MAX;
    let mut x_max = isize::MIN;
    let mut y_max = isize::MIN;
    for &[bx, by, bw, bh] in boxes {
        match ori {
            Orientation::Upright => {
                x_min = x_min.min(bx);
                y_min = y_min.min(by);
                x_max = x_max.max(bx.checked_add(bw).ok_or("integralKernel: box overflow")?);
                y_max = y_max.max(by.checked_add(bh).ok_or("integralKernel: box overflow")?);
            }
            Orientation::Rotated => {
                x_min = x_min.min(bx.checked_sub(bh).ok_or("integralKernel: box overflow")?);
                y_min = y_min.min(by);
                x_max = x_max.max(bx.checked_add(bw).ok_or("integralKernel: box overflow")?);
                y_max = y_max.max(
                    by.checked_add(bw)
                        .and_then(|v| v.checked_add(bh))
                        .ok_or("integralKernel: box overflow")?,
                );
            }
        }
    }
    let kh_i = y_max
        .checked_sub(y_min)
        .ok_or("integralKernel: box overflow")?;
    let kw_i = x_max
        .checked_sub(x_min)
        .ok_or("integralKernel: box overflow")?;
    let kh = usize::try_from(kh_i).map_err(|_| "integralKernel: invalid kernel height")?;
    let kw = usize::try_from(kw_i).map_err(|_| "integralKernel: invalid kernel width")?;
    if kh == 0 || kw == 0 {
        return Err("integralKernel: kernel size must be positive".into());
    }
    Ok((x_min, y_min, kh, kw))
}

fn build_coefficients(
    e: &Engine,
    boxes: &[[isize; 4]],
    weights: &[f64],
    ori: Orientation,
) -> Result<(usize, usize, Vec<f64>)> {
    let (x_min, y_min, kh, kw) = kernel_bounds(boxes, ori)?;
    admit("integralKernel", kh, kw, 1)?;
    check_budget(e, "integralKernel: Coefficients", kh * kw)?;
    let mut coeffs = vec![0.; kh * kw];
    for (idx, &[bx, by, bw, bh]) in boxes.iter().enumerate() {
        let w = weights[idx];
        let rx = bx - x_min;
        let ry = by - y_min;
        match ori {
            Orientation::Upright => {
                for c in rx..(rx + bw) {
                    poll_column(e, c as usize, kh)?;
                    let base = (c as usize) * kh;
                    for r in ry..(ry + bh) {
                        coeffs[base + (r as usize)] += w;
                    }
                }
            }
            Orientation::Rotated => {
                // Evaluate the 4-corner RSAT sum on a unit impulse at each (r, c).
                let in_rsat = |row: isize, col: isize, r: isize, c: isize| -> i32 {
                    if row >= 1 && col >= 1 && row > r + (c - (col - 1)).abs() {
                        1
                    } else {
                        0
                    }
                };
                for c in 0..kw as isize {
                    poll_column(e, c as usize, kh)?;
                    let base = (c as usize) * kh;
                    for r in 0..kh as isize {
                        let hit = in_rsat(ry + bw + bh, rx + bw - bh, r, c) + in_rsat(ry, rx, r, c)
                            - in_rsat(ry + bw, rx + bw, r, c)
                            - in_rsat(ry + bh, rx - bh, r, c);
                        if hit != 0 {
                            coeffs[base + (r as usize)] += w * f64::from(hit);
                        }
                    }
                }
            }
        }
    }
    Ok((kh, kw, coeffs))
}

fn kernel_object(e: &Engine, k: KernelData) -> Result<Value> {
    let n = k.boxes.len();
    let mut bbox_data = Vec::with_capacity(n * 4);
    for col in 0..4 {
        for b in &k.boxes {
            bbox_data.push(b[col] as f64);
        }
    }
    let bbox = Matrix::from_column_vec(n, 4, bbox_data)?;
    let weights = Matrix::from_column_vec(1, n, k.weights.clone())?;
    let (kh, kw, coeff_data) = build_coefficients(e, &k.boxes, &k.weights, k.ori)?;
    let coeffs = Matrix::from_column_vec(kh, kw, coeff_data)?;
    let center = Matrix::from_column_vec(1, 2, vec![kh.div_ceil(2) as f64, kw.div_ceil(2) as f64])?;
    let size = Matrix::from_column_vec(1, 2, vec![kh as f64, kw as f64])?;
    let ori = Array::Character(CharacterRow::from_text(k.ori.as_str(), &e.cancel)?);

    let slots = vec![
        Arc::new(Array::Numeric(bbox)),
        Arc::new(Array::Numeric(weights)),
        Arc::new(Array::Numeric(coeffs)),
        Arc::new(Array::Numeric(center)),
        Arc::new(Array::Numeric(size)),
        Arc::new(ori),
        Arc::new(Array::Numeric(Matrix::scalar(KERNEL_TAG))),
    ];
    let names = PROPERTIES
        .iter()
        .map(|s| s.to_string())
        .chain(std::iter::once(super::super::lang_more::TAG.to_string()))
        .collect();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

/// Create an integralKernel value object: `integralKernel(bbox, weights, orientation)`.
pub(super) fn integral_kernel(e: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() < 2 || args.len() > 3 {
        return Err(
            "integralKernel: expected BoundingBoxes, Weights, and optional Orientation".into(),
        );
    }
    if matches!(
        args[0],
        Value::Logical(_) | Value::Container(Array::Logical(_))
    ) {
        return Err("integralKernel: BoundingBoxes must be a real numeric N-by-4 matrix".into());
    }
    let bdims = args[0].dims();
    if bdims.len() != 2 || bdims[0] == 0 || bdims[1] != 4 {
        return Err("integralKernel: BoundingBoxes must be a nonempty N-by-4 matrix".into());
    }
    let n = bdims[0];
    let bvals = numbers(&args[0])
        .ok_or("integralKernel: BoundingBoxes must be a real numeric N-by-4 matrix")?;
    if bvals.iter().any(|&v| !v.is_finite() || v.fract() != 0.) {
        return Err("integralKernel: BoundingBoxes entries must be finite integers".into());
    }
    let mut boxes = Vec::with_capacity(n);
    for i in 0..n {
        let bx = bvals[i] as isize;
        let by = bvals[n + i] as isize;
        let bw = bvals[2 * n + i] as isize;
        let bh = bvals[3 * n + i] as isize;
        if bw < 1 || bh < 1 {
            return Err("integralKernel: box width and height must be positive integers".into());
        }
        boxes.push([bx, by, bw, bh]);
    }

    if matches!(
        args[1],
        Value::Logical(_) | Value::Container(Array::Logical(_))
    ) {
        return Err("integralKernel: Weights must be a real numeric vector".into());
    }
    let wdims = args[1].dims();
    if wdims.len() != 2 || (wdims[0] != 1 && wdims[1] != 1) || wdims[0] * wdims[1] != n {
        return Err("integralKernel: Weights must be a vector matching the number of boxes".into());
    }
    let weights =
        numbers(&args[1]).ok_or("integralKernel: Weights must be a real numeric vector")?;
    if weights.iter().any(|&v| !v.is_finite()) {
        return Err("integralKernel: Weights must be finite".into());
    }

    let ori = if args.len() == 3 {
        Orientation::parse(e, &args[2], "integralKernel")?
    } else {
        Orientation::Upright
    };

    kernel_object(
        e,
        KernelData {
            boxes,
            weights,
            kh: 0,
            kw: 0,
            ori,
        },
    )
}

pub fn is_kernel(v: &Value) -> bool {
    let Value::Container(Array::Struct(s)) = v else {
        return false;
    };
    s.len() == 1
        && s.field_index(super::super::lang_more::TAG)
            .and_then(|f| s.get(f, 0).ok())
            .is_some_and(|a| matches!(a.as_ref(), Array::Numeric(m) if m.data() == [KERNEL_TAG]))
}

fn extract_kernel(e: &Engine, v: &Value, who: &str) -> Result<KernelData> {
    let Value::Container(Array::Struct(s)) = v else {
        return Err(format!("{who}: expected an integralKernel object"));
    };
    if !is_kernel(v) {
        return Err(format!("{who}: expected an integralKernel object"));
    }
    let get = |name: &str| -> Result<&Array> {
        let f = s
            .field_index(name)
            .ok_or_else(|| format!("{who}: invalid integralKernel object"))?;
        Ok(s.get(f, 0)?.as_ref())
    };
    let Array::Numeric(bbox) = get("BoundingBoxes")? else {
        return Err(format!("{who}: invalid BoundingBoxes"));
    };
    let n = bbox.rows();
    if n == 0 || bbox.cols() != 4 {
        return Err(format!("{who}: invalid BoundingBoxes"));
    }
    let bdata = bbox.data();
    let mut boxes = Vec::with_capacity(n);
    for i in 0..n {
        boxes.push([
            bdata[i] as isize,
            bdata[n + i] as isize,
            bdata[2 * n + i] as isize,
            bdata[3 * n + i] as isize,
        ]);
    }
    let Array::Numeric(w) = get("Weights")? else {
        return Err(format!("{who}: invalid Weights"));
    };
    let Array::Numeric(sz) = get("Size")? else {
        return Err(format!("{who}: invalid Size"));
    };
    if sz.len() != 2 {
        return Err(format!("{who}: invalid Size"));
    }
    let ori_val = Value::Container(get("Orientation")?.clone());
    let ori = Orientation::parse(e, &ori_val, who)?;
    Ok(KernelData {
        boxes,
        weights: w.data().to_vec(),
        kh: sz.data()[0] as usize,
        kw: sz.data()[1] as usize,
        ori,
    })
}

/// Rotate an integralKernel 90 degrees counterclockwise `k` times.
fn rot90_kernel(e: &Engine, mut k: KernelData, steps: isize) -> Result<Value> {
    let turns = steps.rem_euclid(4);
    for _ in 0..turns {
        let (x_min, y_min, _kh, kw) = kernel_bounds(&k.boxes, k.ori)?;
        let kw = kw as isize;
        let mut next = Vec::with_capacity(k.boxes.len());
        for &[bx, by, bw, bh] in &k.boxes {
            let rx = bx - x_min;
            let ry = by - y_min;
            match k.ori {
                Orientation::Upright => {
                    next.push([1 + ry, 1 + kw - (rx + bw), bh, bw]);
                }
                Orientation::Rotated => {
                    next.push([1 + ry + bw, 1 + kw - (rx + bw), bh, bw]);
                }
            }
        }
        k.boxes = next;
    }
    kernel_object(e, k)
}

/// Transpose an integralKernel.
pub fn transpose_value(e: &Engine, v: &Value) -> Result<Value> {
    let mut k = extract_kernel(e, v, "transpose")?;
    let (x_min, y_min, _, _) = kernel_bounds(&k.boxes, k.ori)?;
    let mut next = Vec::with_capacity(k.boxes.len());
    for &[bx, by, bw, bh] in &k.boxes {
        let rx = bx - x_min;
        let ry = by - y_min;
        match k.ori {
            Orientation::Upright => next.push([1 + ry, 1 + rx, bh, bw]),
            Orientation::Rotated => next.push([1 + ry + bh, 1 + rx - bh, bh, bw]),
        }
    }
    k.boxes = next;
    kernel_object(e, k)
}

/// Method dispatch for `rot90`, `transpose`, `ctranspose` on `integralKernel`.
pub(super) fn call_method(e: &Engine, name: &str, args: &[Value]) -> Result<Value> {
    match name {
        "transpose" | "ctranspose" => {
            if args.len() != 1 {
                return Err(format!("{name}: expected 1 input argument"));
            }
            transpose_value(e, &args[0])
        }
        "rot90" => {
            if args.is_empty() || args.len() > 2 {
                return Err("rot90: expected kernel and optional integer k".into());
            }
            let k = extract_kernel(e, &args[0], "rot90")?;
            let steps = if args.len() == 2 {
                let nums = numbers(&args[1])
                    .filter(|v| v.len() == 1 && v[0].is_finite() && v[0].fract() == 0.)
                    .ok_or("rot90: k must be a finite integer scalar")?;
                nums[0] as isize
            } else {
                1
            };
            rot90_kernel(e, k, steps)
        }
        _ => unreachable!(),
    }
}

/// Filter an integral image with an integralKernel: `J = integralFilter(intI, intKernel)`.
// index drives dst_col rows plus src corner offsets
#[allow(clippy::needless_range_loop)]
pub(super) fn integral_filter(e: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err("integralFilter: expected an integral image and an integralKernel".into());
    }
    if matches!(
        args[0],
        Value::Logical(_) | Value::Container(Array::Logical(_))
    ) {
        return Err("integralFilter: integral image must be a real numeric array".into());
    }
    let k = extract_kernel(e, &args[1], "integralFilter")?;
    let dims = args[0].dims().into_owned();
    if dims.contains(&0) || dims[0] < 2 || dims[1] < 2 {
        return Err("integralFilter: integral image must be at least 2-by-2".into());
    }
    let (ih, iw) = (dims[0], dims[1]);
    let (m, n) = (ih - 1, iw - 1);
    if m < k.kh || n < k.kw {
        return Err("integralFilter: integral image is smaller than the kernel".into());
    }
    let (oh, ow) = (m - k.kh + 1, n - k.kw + 1);
    let planes: usize = dims[2..].iter().product();
    admit("integralFilter", oh, ow, planes)?;
    let out_elems = oh
        .checked_mul(ow)
        .and_then(|v| v.checked_mul(planes))
        .ok_or("integralFilter: output size overflows")?;
    check_budget(e, "integralFilter: output", out_elems)?;

    let flat = args[0].with_dims(&[ih, iw, planes])?;
    let img = image(e, "integralFilter", &flat)?;
    let (x_min, y_min, _, _) = kernel_bounds(&k.boxes, k.ori)?;
    let norm_boxes: Vec<(usize, usize, usize, usize, f64)> = k
        .boxes
        .iter()
        .zip(k.weights.iter())
        .map(|(&[bx, by, bw, bh], &w)| {
            (
                (bx - x_min) as usize,
                (by - y_min) as usize,
                bw as usize,
                bh as usize,
                w,
            )
        })
        .collect();

    let mut out = vec![0.; out_elems];
    let in_plane = ih * iw;
    let out_plane = oh * ow;

    for p in 0..planes {
        let src = &img.data[p * in_plane..(p + 1) * in_plane];
        let dst = &mut out[p * out_plane..(p + 1) * out_plane];
        for c in 0..ow {
            poll_column(e, p * ow + c, oh)?;
            let dst_col = &mut dst[c * oh..(c + 1) * oh];
            for &(rx, ry, bw, bh, w) in &norm_boxes {
                match k.ori {
                    Orientation::Upright => {
                        let c0 = (c + rx) * ih;
                        let c1 = (c + rx + bw) * ih;
                        for r in 0..oh {
                            let r0 = r + ry;
                            let r1 = r0 + bh;
                            dst_col[r] +=
                                w * (src[c1 + r1] - src[c1 + r0] - src[c0 + r1] + src[c0 + r0]);
                        }
                    }
                    Orientation::Rotated => {
                        let c_top = (c + rx) * ih;
                        let c_right = (c + rx + bw) * ih;
                        let c_left = (c + rx - bh) * ih;
                        let c_bot = (c + rx + bw - bh) * ih;
                        for r in 0..oh {
                            let r_top = r + ry;
                            let r_right = r_top + bw;
                            let r_left = r_top + bh;
                            let r_bot = r_top + bw + bh;
                            dst_col[r] += w
                                * (src[c_bot + r_bot] + src[c_top + r_top]
                                    - src[c_right + r_right]
                                    - src[c_left + r_left]);
                        }
                    }
                }
            }
        }
    }

    let mut out_dims = vec![oh, ow];
    out_dims.extend_from_slice(&dims[2..]);
    let mat = Matrix::from_column_vec(oh, ow * planes, out)?;
    Ok(if img.kind == Kind::Typed(NumericClass::Single) {
        Value::Container(Array::Typed(
            TypedArray::from_matrix(NumericClass::Single, &mat)?.with_dims(&out_dims)?,
        ))
    } else {
        Value::Matrix(mat.with_dims(&out_dims)?)
    })
}
