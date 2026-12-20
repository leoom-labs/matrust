//! Morphological reconstruction, regional extrema, H-maxima/minima,
//! extended extrema, minima imposition and N-D connectivity definitions.
//!
//! Clean room (docs/CLEAN_ROOM.md): behaviour from the public documentation
//! pages of these functions; fast hybrid reconstruction (sequential scan +
//! FIFO queue) from Vincent, "Morphological Grayscale Reconstruction in Image
//! Analysis: Applications and Efficient Algorithms", IEEE TIP 2(2), 1993;
//! minima imposition from Soille, "Morphological Image Analysis", 2nd ed.,
//! Springer 2003, section 6.3.4.
use super::{Cx, Img, Kind, check_elements, image, numbers, scalar, text_of, value};
use crate::engine::Value;
use crate::{Array, LogicalMatrix, Result};
use std::collections::VecDeque;

type Offset = (isize, Vec<(usize, isize)>);

struct NdGrid {
    dims: Vec<usize>,
    len: usize,
    all: Vec<Offset>,
    fwd: Vec<Offset>,
    bwd: Vec<Offset>,
}

impl NdGrid {
    // index drives coords and self.dims
    #[allow(clippy::needless_range_loop)]
    fn decode(&self, mut p: usize, coords: &mut [usize]) {
        let last = self.dims.len() - 1;
        for k in 0..last {
            coords[k] = p % self.dims[k];
            p /= self.dims[k];
        }
        coords[last] = p;
    }
}

fn in_bounds(coords: &[usize], deltas: &[(usize, isize)], dims: &[usize]) -> bool {
    deltas.iter().all(|&(k, d)| {
        let c = coords[k] as isize + d;
        c >= 0 && (c as usize) < dims[k]
    })
}

fn step_fwd(coords: &mut [usize], dims: &[usize]) {
    for k in 0..dims.len() {
        coords[k] += 1;
        if coords[k] < dims[k] {
            return;
        }
        coords[k] = 0;
    }
}

fn step_bwd(coords: &mut [usize], dims: &[usize]) {
    for k in 0..dims.len() {
        if coords[k] > 0 {
            coords[k] -= 1;
            return;
        }
        coords[k] = dims[k] - 1;
    }
}

fn build_offsets(dims: &[usize], raw: Vec<Vec<isize>>) -> (Vec<Offset>, Vec<Offset>, Vec<Offset>) {
    let mut strides = vec![1usize; dims.len()];
    for k in 1..dims.len() {
        strides[k] = strides[k - 1].saturating_mul(dims[k - 1]);
    }
    let mut all = Vec::with_capacity(raw.len());
    let mut fwd = Vec::new();
    let mut bwd = Vec::new();
    for o in raw {
        let mut lin = 0isize;
        let mut deltas = Vec::new();
        for (k, &dk) in o.iter().enumerate() {
            if dk != 0 {
                lin += dk * strides[k] as isize;
                deltas.push((k, dk));
            }
        }
        if lin == 0 {
            continue;
        }
        let entry = (lin, deltas);
        if lin < 0 {
            fwd.push(entry.clone());
        } else {
            bwd.push(entry.clone());
        }
        all.push(entry);
    }
    (all, fwd, bwd)
}

fn maximal_raw_offsets(nd: usize) -> Vec<Vec<isize>> {
    let total = 3usize.pow(nd as u32);
    let mut raw = Vec::with_capacity(total - 1);
    let center = total / 2;
    for i in 0..total {
        if i == center {
            continue;
        }
        let mut o = vec![0isize; nd];
        let mut t = i;
        for slot in &mut o {
            *slot = (t % 3) as isize - 1;
            t /= 3;
        }
        raw.push(o);
    }
    raw
}

fn l1_raw_offsets(nd: usize, max_l1: usize) -> Vec<Vec<isize>> {
    maximal_raw_offsets(nd)
        .into_iter()
        .filter(|o| o.iter().map(|&d| d.unsigned_abs()).sum::<usize>() <= max_l1)
        .collect()
}

fn build_grid(cx: &Cx, dims: &[usize], conn_arg: Option<&Value>) -> Result<NdGrid> {
    let nd = dims.len();
    let len = dims.iter().product();
    let raw = match conn_arg {
        None => {
            if nd > 10 {
                return cx.err("default maximal connectivity exceeds 10 dimensions; pass an explicit connectivity array");
            }
            maximal_raw_offsets(nd)
        }
        Some(v) => {
            let v_dims = v.dims();
            let is_scalar = v_dims.iter().product::<usize>() == 1;
            if is_scalar {
                let s = scalar(cx, v, "connectivity")?;
                if !s.is_finite() || s.fract() != 0.0 || s < 0.0 {
                    return cx.err("connectivity must be a positive integer or a 3x3x...x3 array");
                }
                let code = s as usize;
                if code == 1 {
                    Vec::new()
                } else if nd == 2 {
                    match code {
                        4 => l1_raw_offsets(2, 1),
                        8 => maximal_raw_offsets(2),
                        _ => return cx.err("connectivity for 2-D must be 4 or 8"),
                    }
                } else if nd == 3 {
                    match code {
                        6 => l1_raw_offsets(3, 1),
                        18 => l1_raw_offsets(3, 2),
                        26 => maximal_raw_offsets(3),
                        _ => return cx.err("connectivity for 3-D must be 6, 18, or 26"),
                    }
                } else {
                    return cx.err("for >3-D images, scalar connectivity is not supported; pass a 3x3x...x3 array");
                }
            } else {
                if !matches!(
                    v,
                    Value::Matrix(_) | Value::Logical(_) | Value::Container(Array::Typed(_))
                ) {
                    return cx.err("connectivity must be numeric or logical");
                }
                if v_dims.len() > nd {
                    return cx.err("connectivity array has more dimensions than the image");
                }
                for &d in v_dims.iter() {
                    if d != 1 && d != 3 {
                        return cx
                            .err("connectivity array must have size 3 (or 1) in every dimension");
                    }
                }
                let cvals = numbers(cx, v, "connectivity")?;
                for &x in &cvals {
                    if x != 0.0 && x != 1.0 {
                        return cx.err("connectivity array elements must be 0 or 1");
                    }
                }
                let n = cvals.len();
                let center = n / 2;
                if cvals[center] != 1.0 {
                    return cx.err("connectivity array center element must be 1");
                }
                for i in 0..center {
                    if cvals[i] != cvals[n - 1 - i] {
                        return cx.err("connectivity array must be symmetric about its center");
                    }
                }
                let mut offsets = Vec::new();
                for (i, &x) in cvals.iter().enumerate() {
                    if i == center || x == 0.0 {
                        continue;
                    }
                    let mut o = vec![0isize; nd];
                    let mut t = i;
                    for (k, &dk) in v_dims.iter().enumerate() {
                        let coord = t % dk;
                        t /= dk;
                        o[k] = coord as isize - (dk as isize / 2);
                    }
                    offsets.push(o);
                }
                offsets
            }
        }
    };
    let (all, fwd, bwd) = build_offsets(dims, raw);
    Ok(NdGrid {
        dims: dims.to_vec(),
        len,
        all,
        fwd,
        bwd,
    })
}

fn mask_value_nd(cx: &Cx, dims: &[usize], mask: &[bool]) -> Result<Value> {
    let rows = dims[0];
    let cols = mask
        .len()
        .checked_div(rows)
        .unwrap_or_else(|| dims[1..].iter().product());
    let bytes = mask.iter().map(|&b| u8::from(b)).collect();
    let m = LogicalMatrix::from_column_vec(rows, cols, bytes, cx.cancel)?;
    Ok(Value::Logical(if dims.len() > 2 {
        m.with_dims(dims)?
    } else {
        m
    }))
}

/// Vincent (1993) hybrid grayscale reconstruction by dilation: forward scan,
/// backward scan with queue seeding, and FIFO queue propagation.
fn reconstruct_dilation(cx: &Cx, marker: &[f64], mask: &[f64], grid: &NdGrid) -> Result<Vec<f64>> {
    let n = grid.len;
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut j: Vec<f64> = marker
        .iter()
        .zip(mask)
        .map(|(&m, &g)| {
            if m.is_nan() || g.is_nan() {
                f64::NAN
            } else {
                m.min(g)
            }
        })
        .collect();

    let mut visits = 0usize;
    let mut coords = vec![0usize; grid.dims.len()];
    for p in 0..n {
        visits += 1;
        cx.poll(visits)?;
        let mut best = j[p];
        if !best.is_nan() {
            for (lin, deltas) in &grid.fwd {
                if in_bounds(&coords, deltas, &grid.dims) {
                    let v = j[(p as isize + lin) as usize];
                    if v > best {
                        best = v;
                    }
                }
            }
            let g = mask[p];
            j[p] = if g.is_nan() { f64::NAN } else { best.min(g) };
        }
        if p + 1 < n {
            step_fwd(&mut coords, &grid.dims);
        }
    }

    let mut queue = VecDeque::new();
    let mut in_queue = vec![false; n];
    let mut coords: Vec<usize> = grid.dims.iter().map(|&d| d - 1).collect();
    for p in (0..n).rev() {
        visits += 1;
        cx.poll(visits)?;
        let mut best = j[p];
        if !best.is_nan() {
            for (lin, deltas) in &grid.bwd {
                if in_bounds(&coords, deltas, &grid.dims) {
                    let v = j[(p as isize + lin) as usize];
                    if v > best {
                        best = v;
                    }
                }
            }
            let g = mask[p];
            let jp = if g.is_nan() { f64::NAN } else { best.min(g) };
            j[p] = jp;
            if !jp.is_nan() {
                for (lin, deltas) in &grid.bwd {
                    if in_bounds(&coords, deltas, &grid.dims) {
                        let q = (p as isize + lin) as usize;
                        if j[q] < jp && j[q] < mask[q] {
                            in_queue[p] = true;
                            queue.push_back(p);
                            break;
                        }
                    }
                }
            }
        }
        if p > 0 {
            step_bwd(&mut coords, &grid.dims);
        }
    }

    while let Some(p) = queue.pop_front() {
        in_queue[p] = false;
        visits += 1;
        cx.poll(visits)?;
        let jp = j[p];
        grid.decode(p, &mut coords);
        for (lin, deltas) in &grid.all {
            if in_bounds(&coords, deltas, &grid.dims) {
                let q = (p as isize + lin) as usize;
                let mq = mask[q];
                if j[q] < jp && j[q] < mq {
                    j[q] = jp.min(mq);
                    if !in_queue[q] {
                        in_queue[q] = true;
                        queue.push_back(q);
                    }
                }
            }
        }
    }

    Ok(j)
}

fn regional_extrema(cx: &Cx, data: &[f64], grid: &NdGrid, is_max: bool) -> Result<Vec<bool>> {
    let n = grid.len;
    let mut out = vec![true; n];
    if n == 0 {
        return Ok(out);
    }
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();
    let mut component = Vec::new();
    let mut coords = vec![0usize; grid.dims.len()];
    let mut visits = 0usize;

    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let val = data[start];
        if val.is_nan() {
            out[start] = false;
            continue;
        }
        component.clear();
        component.push(start);
        queue.push_back(start);
        let mut dominated = false;

        while let Some(p) = queue.pop_front() {
            visits += 1;
            cx.poll(visits)?;
            grid.decode(p, &mut coords);
            for (lin, deltas) in &grid.all {
                if !in_bounds(&coords, deltas, &grid.dims) {
                    continue;
                }
                let q = (p as isize + lin) as usize;
                let qv = data[q];
                if qv == val {
                    if !visited[q] {
                        visited[q] = true;
                        component.push(q);
                        queue.push_back(q);
                    }
                } else if (is_max && qv > val) || (!is_max && qv < val) {
                    dominated = true;
                }
            }
        }

        if dominated {
            for &p in &component {
                out[p] = false;
            }
        }
    }

    Ok(out)
}

fn clamp_for_kind(v: f64, kind: Kind) -> f64 {
    match kind {
        Kind::Int(c) => v.clamp(c.min() as f64, c.max() as f64),
        Kind::Logical => v.clamp(0.0, 1.0),
        Kind::Double | Kind::Single => v,
    }
}

fn h_extrema(cx: &Cx, img: &Img, h: f64, grid: &NdGrid, is_max: bool) -> Result<Vec<f64>> {
    if is_max {
        let marker: Vec<f64> = img
            .data
            .iter()
            .map(|&v| clamp_for_kind(v - h, img.kind))
            .collect();
        reconstruct_dilation(cx, &marker, &img.data, grid)
    } else {
        let neg_marker: Vec<f64> = img
            .data
            .iter()
            .map(|&v| -clamp_for_kind(v + h, img.kind))
            .collect();
        let neg_mask: Vec<f64> = img.data.iter().map(|&v| -v).collect();
        let mut r = reconstruct_dilation(cx, &neg_marker, &neg_mask, grid)?;
        for x in &mut r {
            *x = -*x;
        }
        Ok(r)
    }
}

pub(super) fn conndef(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() != 2 {
        return cx.err("expected conndef(num_dims, type)");
    }
    let nd_f = scalar(cx, &args[0], "num_dims")?;
    if !nd_f.is_finite() || nd_f.fract() != 0.0 || nd_f < 1.0 {
        return cx.err("num_dims must be a positive integer");
    }
    let nd = nd_f as usize;
    let Some(kind_str) = text_of(&args[1]) else {
        return cx.err("type must be 'minimal' or 'maximal'");
    };
    let maximal = if kind_str.eq_ignore_ascii_case("maximal") {
        true
    } else if kind_str.eq_ignore_ascii_case("minimal") {
        false
    } else {
        return cx.err(format!(
            "unknown type '{kind_str}' (expected 'minimal' or 'maximal')"
        ));
    };
    let n = u32::try_from(nd)
        .ok()
        .and_then(|p| 3usize.checked_pow(p))
        .ok_or_else(|| format!("{}: num_dims ({nd}) is too large", cx.name))?;
    check_elements(cx, n)?;

    let dims = if nd == 1 { vec![3, 1] } else { vec![3; nd] };
    let data = if maximal {
        vec![1.0; n]
    } else {
        let mut d = vec![0.0; n];
        for (i, slot) in d.iter_mut().enumerate() {
            let mut t = i;
            let mut non_center = 0usize;
            for _ in 0..nd {
                if t % 3 != 1 {
                    non_center += 1;
                }
                t /= 3;
            }
            if non_center <= 1 {
                *slot = 1.0;
            }
        }
        d
    };
    value(
        cx,
        Img {
            dims,
            data,
            kind: Kind::Double,
        },
    )
}

pub(super) fn imreconstruct(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err("expected imreconstruct(marker, mask) or imreconstruct(marker, mask, conn)");
    }
    let marker = image(cx, &args[0])?;
    let mask = image(cx, &args[1])?;
    if marker.dims != mask.dims {
        return cx.err("marker and mask must be the same size");
    }
    if marker.kind != mask.kind {
        return cx.err("marker and mask must be the same class");
    }
    check_elements(cx, marker.len())?;
    let grid = build_grid(cx, &marker.dims, args.get(2))?;
    let out = reconstruct_dilation(cx, &marker.data, &mask.data, &grid)?;
    value(cx, marker.with(out, marker.kind))
}

pub(super) fn imregional(cx: &Cx, args: &[Value], is_max: bool) -> Result<Value> {
    if !(1..=2).contains(&args.len()) {
        return cx.err(format!("expected {}(I) or {}(I, conn)", cx.name, cx.name));
    }
    let img = image(cx, &args[0])?;
    check_elements(cx, img.len())?;
    let grid = build_grid(cx, &img.dims, args.get(1))?;
    let mask = regional_extrema(cx, &img.data, &grid, is_max)?;
    mask_value_nd(cx, &img.dims, &mask)
}

fn h_arg(cx: &Cx, v: &Value) -> Result<f64> {
    let h = scalar(cx, v, "H")?;
    if h.is_nan() || h < 0.0 {
        return cx.err("H must be a nonnegative scalar");
    }
    Ok(h)
}

pub(super) fn imh(cx: &Cx, args: &[Value], is_max: bool) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err(format!(
            "expected {}(I, H) or {}(I, H, conn)",
            cx.name, cx.name
        ));
    }
    let img = image(cx, &args[0])?;
    let h = h_arg(cx, &args[1])?;
    check_elements(cx, img.len())?;
    let grid = build_grid(cx, &img.dims, args.get(2))?;
    let out = h_extrema(cx, &img, h, &grid, is_max)?;
    value(cx, img.with(out, img.kind))
}

pub(super) fn imextended(cx: &Cx, args: &[Value], is_max: bool) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err(format!(
            "expected {}(I, H) or {}(I, H, conn)",
            cx.name, cx.name
        ));
    }
    let img = image(cx, &args[0])?;
    let h = h_arg(cx, &args[1])?;
    check_elements(cx, img.len())?;
    let grid = build_grid(cx, &img.dims, args.get(2))?;
    let h_img = h_extrema(cx, &img, h, &grid, is_max)?;
    let mask = regional_extrema(cx, &h_img, &grid, is_max)?;
    mask_value_nd(cx, &img.dims, &mask)
}

pub(super) fn imimposemin(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err("expected imimposemin(I, BW) or imimposemin(I, BW, conn)");
    }
    let img = image(cx, &args[0])?;
    let bw = image(cx, &args[1])?;
    if img.dims != bw.dims {
        return cx.err("I and BW must be the same size");
    }
    check_elements(cx, img.len())?;
    let grid = build_grid(cx, &img.dims, args.get(2))?;

    let (min_val, max_val, h) = match img.kind {
        Kind::Int(c) => (c.min() as f64, c.max() as f64, 1.0),
        Kind::Logical => (0.0, 1.0, 1.0),
        Kind::Double | Kind::Single => {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for &v in &img.data {
                if v.is_finite() {
                    if v < lo {
                        lo = v;
                    }
                    if v > hi {
                        hi = v;
                    }
                }
            }
            let h = if hi > lo { (hi - lo) * 0.001 } else { 0.0 };
            (f64::NEG_INFINITY, f64::INFINITY, h)
        }
    };

    let n = img.len();
    let mut neg_fm = Vec::with_capacity(n);
    let mut neg_g = Vec::with_capacity(n);
    for (&v, &m) in img.data.iter().zip(&bw.data) {
        if m != 0.0 {
            neg_fm.push(-min_val);
            neg_g.push(-min_val);
        } else {
            neg_fm.push(-max_val);
            let shifted = clamp_for_kind(v + h, img.kind).min(max_val);
            neg_g.push(-shifted);
        }
    }

    let mut out = reconstruct_dilation(cx, &neg_fm, &neg_g, &grid)?;
    for x in &mut out {
        *x = -*x;
    }
    value(cx, img.with(out, img.kind))
}
