//! Flat morphology (imdilate, imerode, imopen, imclose, imtophat, imbothat),
//! bwmorph, imfill, bwareaopen and imclearborder.
//!
//! Grey dilation is the maximum over the reflected element, erosion the
//! minimum over the element (Soille 2003, ch. 3); a non-flat element adds its
//! heights in dilation, max{A(x - b) + h(b)}, and subtracts them in erosion,
//! min{A(x + b) - h(b)} (imdilate/imerode doc text). Pixels outside the image
//! are -Inf for dilation and +Inf for erosion, so the border never creates
//! or removes pixels.
use super::regions::label;
use super::strel::{Elem, Se, elem_arg};
use super::{
    Cx, Img, Kind, check_elements, connectivity, image, image_2d, mask_2d, mask_value, scalar,
    text_of, value,
};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, LogicalMatrix, NumericClass, Result};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::OnceLock;

/// Pixel-offset visits above which a plane runs on several workers.
const PARALLEL_WORK: u64 = 1 << 22;
/// Neighbourhood reads one call may do (pixels x reads per pixel, summed over
/// its passes): 2^35 = 3.4e10, under a minute on a few cores at the measured
/// 0.5-1.3e9 reads per second (docs/tasks/courses-track-image-proc-031925-2-notes.md).
/// Budget large flat elements at their direct cost even when chords apply.
const MAX_WORK: u64 = 1 << 35;
/// Reads between two cancellation polls.
const POLL_WORK: usize = 10_000_000;

/// Full rectangles take the two-pass (row, column) path.
fn is_rectangle(se: &Se) -> bool {
    se.is_full() && se.rows * se.cols > 1
}

/// Reads per pixel of one dilation or erosion pass: a column window plus a
/// row window for a rectangle, one read per member otherwise.
fn reads_per_pixel(se: &Se) -> usize {
    if is_rectangle(se) {
        se.rows + se.cols
    } else {
        se.mask.iter().filter(|&&b| b).count()
    }
}

/// Reads per output pixel of one pass with any element.
fn elem_reads(el: &Elem, full: bool) -> usize {
    match el.flat_2d() {
        Some(se) if !full => reads_per_pixel(&se),
        _ => el.mask.iter().filter(|&&b| b).count(),
    }
}

/// Refuses a call before it starts when `passes` dilations or erosions of
/// `pixels` pixels at `reads` reads per pixel need more than MAX_WORK reads.
fn check_work(cx: &Cx, pixels: usize, reads: usize, passes: usize) -> Result<()> {
    let per_pixel = passes * reads;
    let work = (pixels as u64).saturating_mul(per_pixel as u64);
    if work > MAX_WORK {
        return cx.err(format!(
            "{pixels} pixels at {per_pixel} neighbourhood reads each need {work} reads in total, \
             more than the {MAX_WORK}-read limit; use a smaller structuring element or image"
        ));
    }
    Ok(())
}

/// The offsets of each column are consecutive in mask order. A run of k
/// offsets gives a sliding k-sample extremum. Split it into the suffix of
/// one block and prefix of the next (van Herk, 1992). Combining in mask
/// order retains the original tie rule, including signed zeros and NaNs.
fn chord_extremes(
    cx: &Cx,
    src: &[f64],
    rows: usize,
    cols: usize,
    offsets: &[(isize, isize)],
    max: bool,
) -> Result<Option<Vec<f64>>> {
    const BLOCK: usize = 512;
    if rows < 32 || cols == 0 || offsets.len() < 81 {
        return Ok(None);
    }
    let sign = if max { -1 } else { 1 };
    let runs = || {
        offsets
            .chunk_by(|a, b| a.1 == b.1 && a.0 + sign == b.0)
            .flat_map(|run| run.chunks(BLOCK))
    };
    let mut cost = 0usize;
    for (i, run) in runs().enumerate() {
        cx.poll(i)?;
        cost += 6 + run.len() / rows;
        if cost >= offsets.len() {
            return Ok(None);
        }
    }
    let pad = if max {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    let pick = if max { pick_max } else { pick_min };
    let mut out = vec![f64::NAN; src.len()];
    let column = |c: usize, dst: &mut [f64]| -> Result<()> {
        let mut suffix = [0.; BLOCK];
        let mut work = 0usize;
        cx.check()?;
        for run in runs() {
            let k = run.len();
            let col = c as isize + run[0].1;
            let sample = |p: usize| {
                let r = if max {
                    rows as isize - 1 - p as isize
                } else {
                    p as isize
                } + run[0].0;
                if (r as usize) < rows && (col as usize) < cols {
                    src[col as usize * rows + r as usize]
                } else {
                    pad
                }
            };
            for start in (0..rows).step_by(k) {
                work += k;
                if work >= 65536 {
                    cx.check()?;
                    work = 0;
                }
                let mut s = sample(start + k - 1);
                suffix[k - 1] = s;
                for i in (0..k - 1).rev() {
                    s = pick(sample(start + i), s);
                    suffix[i] = s;
                }
                let mut prefix = f64::NAN;
                for (i, &tail) in suffix[..k.min(rows - start)].iter().enumerate() {
                    if i != 0 {
                        prefix = pick(prefix, sample(start + k + i - 1));
                    }
                    let r = if max { rows - 1 - start - i } else { start + i };
                    let value = if i == 0 { tail } else { pick(tail, prefix) };
                    dst[r] = pick(dst[r], value);
                }
            }
        }
        Ok(())
    };
    if (src.len() as u64).saturating_mul(cost as u64) >= PARALLEL_WORK && cols > 1 {
        out.par_chunks_mut(rows)
            .enumerate()
            .try_for_each(|(j, dst)| column(j, dst))?;
    } else {
        for (j, dst) in out.chunks_mut(rows).enumerate() {
            column(j, dst)?;
        }
    }
    Ok(Some(out))
}

/// `max` = dilation (reads I(r - dr, c - dc)), otherwise erosion (reads
/// I(r + dr, c + dc)). An out-of-image position reads the padding value
/// (-Inf/+Inf); a window starts from NaN (nothing read yet), so it is NaN
/// only when every sample is NaN. An empty element gives the padding value.
fn extreme_plane(
    cx: &Cx,
    src: &[f64],
    rows: usize,
    cols: usize,
    se: &Se,
    max: bool,
) -> Result<Vec<f64>> {
    if is_rectangle(se) {
        return separable(cx, src, rows, cols, se, max);
    }
    let sign: isize = if max { -1 } else { 1 };
    let offsets: Vec<(isize, isize)> = se
        .offsets()
        .into_iter()
        .map(|(dr, dc)| (sign * dr, sign * dc))
        .collect();
    if let Some(out) = chord_extremes(cx, src, rows, cols, &offsets, max)? {
        return Ok(out);
    }
    let pad = if max {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    let init = if offsets.is_empty() { pad } else { f64::NAN };
    let mut out = vec![pad; rows * cols];
    // Rows whose every offset stays inside the image; within them, columns
    // that do too read through precomputed linear offsets without checks.
    let rlo = offsets.iter().map(|o| -o.0).max().unwrap_or(0).max(0) as usize;
    let rhi =
        (rows as isize - offsets.iter().map(|o| o.0).max().unwrap_or(0).max(0)).max(0) as usize;
    let clo = offsets.iter().map(|o| -o.1).max().unwrap_or(0).max(0) as usize;
    let chi =
        (cols as isize - offsets.iter().map(|o| o.1).max().unwrap_or(0).max(0)).max(0) as usize;
    let linear: Vec<isize> = offsets
        .iter()
        .map(|&(dr, dc)| dc * rows as isize + dr)
        .collect();
    // Pixels between two cancellation polls: about POLL_WORK reads, also
    // inside one long column.
    let step = (POLL_WORK / offsets.len().max(1)).max(1);
    let column = |c: usize, dst: &mut [f64]| -> Result<()> {
        let inner_col = c >= clo && c < chi;
        for (b, block) in dst.chunks_mut(step).enumerate() {
            cx.check()?;
            for (i, slot) in block.iter_mut().enumerate() {
                let r = b * step + i;
                let mut acc = init;
                if inner_col && r >= rlo && r < rhi {
                    let base = (c * rows + r) as isize;
                    for &k in &linear {
                        let v = src[(base + k) as usize];
                        acc = if max {
                            pick_max(acc, v)
                        } else {
                            pick_min(acc, v)
                        };
                    }
                    *slot = acc;
                    continue;
                }
                for &(dr, dc) in &offsets {
                    let rr = r as isize + dr;
                    let cc = c as isize + dc;
                    let v = if rr < 0 || cc < 0 || rr >= rows as isize || cc >= cols as isize {
                        pad
                    } else {
                        src[cc as usize * rows + rr as usize]
                    };
                    acc = if max {
                        pick_max(acc, v)
                    } else {
                        pick_min(acc, v)
                    };
                }
                *slot = acc;
            }
        }
        Ok(())
    };
    if rows == 0 {
        return Ok(out);
    }
    let work = (rows as u64 * cols as u64).saturating_mul(offsets.len().max(1) as u64);
    if work >= PARALLEL_WORK && cols > 1 {
        out.par_chunks_mut(rows)
            .enumerate()
            .try_for_each(|(c, dst)| column(c, dst))?;
    } else {
        for (c, dst) in out.chunks_mut(rows).enumerate() {
            column(c, dst)?;
        }
    }
    Ok(out)
}

/// MATLAB max/min ignore NaN unless every value is NaN: folds start from
/// NaN, which the first sample replaces, and a NaN sample never wins.
fn pick_max(a: f64, b: f64) -> f64 {
    if b > a || a.is_nan() { b } else { a }
}
fn pick_min(a: f64, b: f64) -> f64 {
    if b < a || a.is_nan() { b } else { a }
}

/// Full rectangles: a row pass and a column pass of 1-D windows.
fn separable(
    cx: &Cx,
    src: &[f64],
    rows: usize,
    cols: usize,
    se: &Se,
    max: bool,
) -> Result<Vec<f64>> {
    let (r0, c0) = se.origin();
    // Window of positions read, relative to the output position.
    let window = |len: usize, origin: usize| -> (isize, isize) {
        let lo = -(origin as isize);
        let hi = (len - 1 - origin) as isize;
        if max { (-hi, -lo) } else { (lo, hi) }
    };
    let (rlo, rhi) = window(se.rows, r0);
    let (clo, chi) = window(se.cols, c0);
    // Padding value (-Inf/+Inf) read by windows that leave the image; a
    // window that stays inside starts from NaN, so all-NaN gives NaN.
    let pad = if max {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    let pick = |a: f64, b: f64| if max { pick_max(a, b) } else { pick_min(a, b) };
    let work = (rows as u64 * cols as u64).saturating_mul((se.rows + se.cols) as u64);
    let parallel = work >= PARALLEL_WORK && cols > 1;
    // Cancellation polls come about every POLL_WORK reads: every `down_step`
    // pixels of a column in pass 1, every `across_step` source columns
    // (rows reads each) in pass 2.
    let down_step = (POLL_WORK / se.rows).max(1);
    let across_step = (POLL_WORK / rows.max(1)).max(1);
    // Pass 1: windows down each column.
    let mut tmp = vec![pad; rows * cols];
    let down = |c: usize, dst: &mut [f64]| -> Result<()> {
        let col = &src[c * rows..(c + 1) * rows];
        for (n, block) in dst.chunks_mut(down_step).enumerate() {
            cx.check()?;
            for (i, slot) in block.iter_mut().enumerate() {
                let r = n * down_step + i;
                let clipped = r as isize + rlo < 0 || r as isize + rhi > rows as isize - 1;
                let a = (r as isize + rlo).max(0) as usize;
                let b = (r as isize + rhi).min(rows as isize - 1);
                let mut acc = if clipped { pad } else { f64::NAN };
                if b >= a as isize {
                    for &v in &col[a..=b as usize] {
                        acc = pick(acc, v);
                    }
                }
                *slot = acc;
            }
        }
        Ok(())
    };
    // Pass 2: windows along each row, written column by column.
    let mut out = vec![pad; rows * cols];
    let across = |tmp: &[f64], c: usize, dst: &mut [f64]| -> Result<()> {
        cx.check()?;
        let clipped = c as isize + clo < 0 || c as isize + chi > cols as isize - 1;
        let a = (c as isize + clo).max(0) as usize;
        let b = (c as isize + chi).min(cols as isize - 1);
        if b < a as isize {
            return Ok(());
        }
        dst.copy_from_slice(&tmp[a * rows..(a + 1) * rows]);
        for (n, k) in (a + 1..=b as usize).enumerate() {
            if n % across_step == 0 {
                cx.check()?;
            }
            for (slot, &v) in dst.iter_mut().zip(&tmp[k * rows..(k + 1) * rows]) {
                *slot = pick(*slot, v);
            }
        }
        if clipped {
            for slot in dst.iter_mut() {
                *slot = pick(*slot, pad);
            }
        }
        Ok(())
    };
    if rows == 0 {
        return Ok(out);
    }
    if parallel {
        tmp.par_chunks_mut(rows)
            .enumerate()
            .try_for_each(|(c, dst)| down(c, dst))?;
        out.par_chunks_mut(rows)
            .enumerate()
            .try_for_each(|(c, dst)| across(&tmp, c, dst))?;
    } else {
        for (c, dst) in tmp.chunks_mut(rows).enumerate() {
            down(c, dst)?;
        }
        for (c, dst) in out.chunks_mut(rows).enumerate() {
            across(&tmp, c, dst)?;
        }
    }
    Ok(out)
}

/// Integer and logical classes cannot hold infinite padding values or
/// fractional heights: round (half away from zero) and saturate.
fn saturate(kind: Kind, data: &mut [f64]) {
    if kind != Kind::Double && kind != Kind::Single {
        let (low, width) = kind.range();
        for v in data {
            *v = v.round().clamp(low, low + width);
        }
    }
}

/// For an exact centred disk, a seed at horizontal distance x covers a
/// vertical interval of half-width floor(sqrt(r² - x²)). Verify every bit:
/// an arbitrary mask or an approximate strel can have the same dimensions.
fn disk_reach(cx: &Cx, se: &Se) -> Result<Option<Vec<u16>>> {
    if se.rows < 11 || se.rows != se.cols || se.rows.is_multiple_of(2) {
        return Ok(None);
    }
    let radius = se.rows / 2;
    // The largest supported strel side is 2001. Reserve a zero for no reach.
    let mut reach = Vec::with_capacity(radius + 2);
    for x in 0..=radius {
        reach.push((radius * radius - x * x).isqrt() as u16 + 1);
    }
    reach.push(0);
    for (c, column) in se.mask.chunks_exact(se.rows).enumerate() {
        cx.check()?;
        let extent = usize::from(reach[c.abs_diff(radius)]);
        if column
            .iter()
            .enumerate()
            .any(|(r, &member)| member != (r.abs_diff(radius) < extent))
        {
            return Ok(None);
        }
    }
    Ok(Some(reach))
}

/// Binary dilation is the union of the disks around foreground pixels.
/// Erosion is the complement of that union around background pixels. Only
/// seeds inside the image count, matching the infinite padding of extreme_plane.
fn logical_disk(cx: &Cx, img: &Img, reach: &[u16], max: bool) -> Result<Img> {
    let rows = img.rows();
    let plane = rows * img.cols();
    let mut data = Vec::with_capacity(img.len());
    if plane == 0 {
        return Ok(img.with(data, img.kind));
    }
    let outside = (reach.len() - 1) as u16;
    let mut distance = vec![outside; plane];
    for src in img.data.chunks_exact(plane) {
        // The nearest seed in this row gives the largest interval. Bound
        // distances by radius + 1 and never carry them across plane edges.
        for (i, &pixel) in src.iter().enumerate() {
            cx.poll(i)?;
            distance[i] = if (pixel != 0.) == max {
                0
            } else if i < rows {
                outside
            } else {
                (distance[i - rows] + 1).min(outside)
            };
        }
        for i in (0..plane - rows).rev() {
            cx.poll(i)?;
            distance[i] = distance[i].min(distance[i + rows] + 1);
        }

        for column in distance.chunks_exact_mut(rows) {
            // Merge the intervals in each direction, counting the centre
            // in the remaining length. Reuse the distances for the first pass.
            let mut remaining = 0u16;
            for (i, d) in column.iter_mut().enumerate().rev() {
                cx.poll(i)?;
                remaining = remaining.saturating_sub(1).max(reach[usize::from(*d)]);
                *d = remaining;
            }
            remaining = 0;
            for (i, &length) in column.iter().enumerate() {
                cx.poll(i)?;
                remaining = remaining.saturating_sub(1).max(length);
                data.push(f64::from((remaining != 0) == max));
            }
        }
    }
    Ok(img.with(data, img.kind))
}

/// Dilation or erosion of every 2-D plane, in the class of the image.
fn extreme(cx: &Cx, img: &Img, se: &Se, max: bool) -> Result<Img> {
    if img.kind == Kind::Logical
        && let Some(reach) = disk_reach(cx, se)?
    {
        return logical_disk(cx, img, &reach, max);
    }
    let (rows, cols) = (img.rows(), img.cols());
    let plane = rows * cols;
    let mut data = Vec::with_capacity(img.len());
    for p in 0..img.planes() {
        let src = &img.data[p * plane..(p + 1) * plane];
        data.extend(extreme_plane(cx, src, rows, cols, se, max)?);
    }
    saturate(img.kind, &mut data);
    Ok(img.with(data, img.kind))
}

/// Size of a 'full' result along an axis: n + s - 1 (0 for an empty axis).
fn full_len(n: usize, s: usize) -> usize {
    if n == 0 { 0 } else { n + s - 1 }
}

/// Any element (non-flat, 3-D) and either shape. The image is read as
/// volumes rows x cols x pages (pages = size 3) repeated over dimensions 4
/// and up. 'full' output index j along an axis holds image position j - o
/// for dilation (o = 0-based origin) and j - (s - 1 - o) for erosion: the
/// positions where at least one member reaches the image.
fn extreme_nd(cx: &Cx, img: &Img, el: &Elem, max: bool, full: bool) -> Result<Img> {
    let (rows, cols) = (img.rows(), img.cols());
    let pages = img.dims.get(2).copied().unwrap_or(1);
    let vol = rows * cols * pages;
    let count: usize = img.dims.iter().skip(3).product();
    let origin = el.origin();
    let [orows, ocols, opages] = if full {
        [
            full_len(rows, el.dims[0]),
            full_len(cols, el.dims[1]),
            full_len(pages, el.dims[2]),
        ]
    } else {
        [rows, cols, pages]
    };
    let shift: [isize; 3] = std::array::from_fn(|k| {
        if !full {
            0
        } else if max {
            origin[k] as isize
        } else {
            (el.dims[k] - 1 - origin[k]) as isize
        }
    });
    let mut dims = img.dims.clone();
    dims[0] = orows;
    if dims.len() < 2 {
        dims.push(1);
    }
    dims[1] = ocols;
    if opages != 1 || dims.len() > 2 {
        if dims.len() < 3 {
            dims.push(opages);
        }
        dims[2] = opages;
    }
    let total = orows * ocols * opages * count;
    check_elements(cx, total)?;
    // Dilation reads A(x - b) + h, erosion A(x + b) - h.
    let sign: isize = if max { -1 } else { 1 };
    let members: Vec<([isize; 3], f64)> = el
        .members()
        .into_iter()
        .map(|(d, h)| (d.map(|v| sign * v), if max { h } else { -h }))
        .collect();
    let pad = if max {
        f64::NEG_INFINITY
    } else {
        f64::INFINITY
    };
    let init = if members.is_empty() { pad } else { f64::NAN };
    let mut out = vec![pad; total];
    if orows == 0 || total == 0 {
        let mut r = img.with(out, img.kind);
        r.dims = dims;
        return Ok(r);
    }
    let step = (POLL_WORK / members.len().max(1)).max(1);
    let (ir, ic, ip) = (rows as isize, cols as isize, pages as isize);
    let column = |i: usize, dst: &mut [f64]| -> Result<()> {
        let c = (i % ocols) as isize - shift[1];
        let p = ((i / ocols) % opages) as isize - shift[2];
        let base = (i / (ocols * opages)) * vol;
        for (b, block) in dst.chunks_mut(step).enumerate() {
            cx.check()?;
            for (k, slot) in block.iter_mut().enumerate() {
                let r = (b * step + k) as isize - shift[0];
                let mut acc = init;
                for &([dr, dc, dp], h) in &members {
                    let (rr, cc, pp) = (r + dr, c + dc, p + dp);
                    let v = if rr < 0 || cc < 0 || pp < 0 || rr >= ir || cc >= ic || pp >= ip {
                        pad
                    } else {
                        img.data[base + (pp as usize * cols + cc as usize) * rows + rr as usize] + h
                    };
                    acc = if max {
                        pick_max(acc, v)
                    } else {
                        pick_min(acc, v)
                    };
                }
                *slot = acc;
            }
        }
        Ok(())
    };
    let work = (total as u64).saturating_mul(members.len().max(1) as u64);
    if work >= PARALLEL_WORK && total > orows {
        out.par_chunks_mut(orows)
            .enumerate()
            .try_for_each(|(i, dst)| column(i, dst))?;
    } else {
        for (i, dst) in out.chunks_mut(orows).enumerate() {
            column(i, dst)?;
        }
    }
    saturate(img.kind, &mut out);
    let mut r = img.with(out, img.kind);
    r.dims = dims;
    Ok(r)
}

/// One dilation (`max`) or erosion with any element: the 2-D flat fast path
/// for 'same' with a flat 2-D element, the general path otherwise.
fn apply(cx: &Cx, img: &Img, el: &Elem, max: bool, full: bool) -> Result<Img> {
    match el.flat_2d() {
        Some(se) if !full => extreme(cx, img, &se, max),
        _ => extreme_nd(cx, img, el, max, full),
    }
}

fn subtract(a: &Img, b: &Img) -> Img {
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| match a.kind {
            Kind::Logical => f64::from(u8::from(*x != 0. && *y == 0.)),
            Kind::Int(_) => {
                let (low, _) = a.kind.range();
                (x - y).max(low)
            }
            _ => x - y,
        })
        .collect();
    a.with(data, a.kind)
}

/// Trailing options of imdilate/imerode: packopt ('ispacked' [M] |
/// 'notpacked') and shape ('same' | 'full').
struct Options<'a> {
    packed: bool,
    m: Option<&'a Value>,
    full: bool,
}

fn options<'a>(cx: &Cx, rest: &'a [Value]) -> Result<Options<'a>> {
    let mut o = Options {
        packed: false,
        m: None,
        full: false,
    };
    let mut i = 0;
    while i < rest.len() {
        let Some(t) = text_of(&rest[i]) else {
            return cx.err(
                "expected options 'same', 'full', 'ispacked' (followed by M) or 'notpacked' after SE",
            );
        };
        match t.to_ascii_lowercase().as_str() {
            "same" => o.full = false,
            "full" => o.full = true,
            "notpacked" => o.packed = false,
            "ispacked" => {
                o.packed = true;
                if let Some(m) = rest.get(i + 1)
                    && text_of(m).is_none()
                {
                    o.m = Some(m);
                    i += 1;
                }
            }
            _ => {
                return cx.err(format!(
                    "unknown option '{t}' (expected 'same', 'full', 'ispacked' or 'notpacked')"
                ));
            }
        }
        i += 1;
    }
    Ok(o)
}

/// imdilate/imerode of a bwpack image: unpack M rows (default 32 per word),
/// operate on the binary image, pack again.
fn packed(cx: &Cx, args: &[Value], el: &Elem, o: &Options, max: bool) -> Result<Value> {
    let uint32_2d = matches!(&args[0], Value::Container(Array::Typed(t))
        if t.class() == NumericClass::Uint32 && t.dims().len() == 2);
    if !uint32_2d {
        return cx.err("a packed image must be a 2-D uint32 array (from bwpack)");
    }
    let Some(se) = el.flat_2d() else {
        return cx.err("packed images need a flat 2-D structuring element");
    };
    if o.full {
        return cx.err("packed images allow only the 'same' shape");
    }
    let mut unpack_args = vec![args[0].clone()];
    unpack_args.extend(o.m.cloned());
    let bw = image(cx, &super::lut::bwunpack(cx, &unpack_args)?)?;
    check_work(cx, bw.len(), reads_per_pixel(&se), 1)?;
    let result = extreme(cx, &bw, &se, max)?;
    super::lut::bwpack(cx, &[value(cx, result)?])
}

pub(super) fn morphology(cx: &Cx, args: &[Value]) -> Result<Value> {
    let single = matches!(cx.name, "imdilate" | "imerode");
    if args.len() < 2 || (!single && args.len() != 2) {
        return cx.err(if single {
            format!(
                "expected {}(I, SE) with options 'same', 'full' or 'ispacked'",
                cx.name
            )
        } else {
            format!("expected {}(I, SE)", cx.name)
        });
    }
    let o = options(cx, &args[2..])?;
    let el = elem_arg(cx, &args[1])?;
    if o.packed {
        return packed(cx, args, &el, &o, cx.name == "imdilate");
    }
    if o.m.is_some() {
        return cx.err("M is only used with 'ispacked'");
    }
    let img = image(cx, &args[0])?;
    check_elements(cx, img.len())?;
    if img.kind == Kind::Logical && !el.is_flat() {
        return cx.err("a logical (binary) image needs a flat structuring element");
    }
    // Opening, closing and the top-hats run two passes.
    let passes = if single { 1 } else { 2 };
    let pixels = if o.full {
        let mut n = full_len(img.rows(), el.dims[0]) * full_len(img.cols(), el.dims[1]);
        n *= full_len(img.dims.get(2).copied().unwrap_or(1), el.dims[2]);
        n * img.dims.iter().skip(3).product::<usize>()
    } else {
        img.len()
    };
    check_work(cx, pixels, elem_reads(&el, o.full), passes)?;
    let full = o.full;
    let result = match cx.name {
        "imdilate" => apply(cx, &img, &el, true, full)?,
        "imerode" => apply(cx, &img, &el, false, full)?,
        "imopen" => apply(cx, &apply(cx, &img, &el, false, false)?, &el, true, false)?,
        "imclose" => apply(cx, &apply(cx, &img, &el, true, false)?, &el, false, false)?,
        "imtophat" => {
            let open = apply(cx, &apply(cx, &img, &el, false, false)?, &el, true, false)?;
            subtract(&img, &open)
        }
        _ => {
            let close = apply(cx, &apply(cx, &img, &el, true, false)?, &el, false, false)?;
            subtract(&close, &img)
        }
    };
    value(cx, result)
}

/// 8 neighbours of (r, c), outside = false: E, NE, N, NW, W, SW, S, SE.
fn neighbours(m: &[bool], rows: usize, cols: usize, r: usize, c: usize) -> [bool; 8] {
    let at = |dr: isize, dc: isize| -> bool {
        let rr = r as isize + dr;
        let cc = c as isize + dc;
        rr >= 0
            && cc >= 0
            && rr < rows as isize
            && cc < cols as isize
            && m[cc as usize * rows + rr as usize]
    };
    [
        at(0, 1),
        at(-1, 1),
        at(-1, 0),
        at(-1, -1),
        at(0, -1),
        at(1, -1),
        at(1, 0),
        at(1, 1),
    ]
}

/// One parallel thinning subiteration (Lam, Lee & Suen 1992, p. 879):
/// delete p when X_H(p) = 1, 2 <= min(n1, n2) <= 3 and, in the first
/// subiteration, (x2 | x3 | !x8) & x1 = 0 (second: (x6 | x7 | !x4) & x5 = 0).
fn thin_pass(m: &[bool], rows: usize, cols: usize, second: bool) -> (Vec<bool>, bool) {
    let mut out = m.to_vec();
    let mut changed = false;
    for c in 0..cols {
        for r in 0..rows {
            if !m[c * rows + r] {
                continue;
            }
            let n = neighbours(m, rows, cols, r, c);
            // x[k] for k = 1..9 with x9 = x1.
            let x = |k: usize| n[(k - 1) % 8];
            let xh = (1..=4)
                .filter(|&i| !x(2 * i - 1) && (x(2 * i) || x(2 * i + 1)))
                .count();
            let n1 = (1..=4).filter(|&k| x(2 * k - 1) || x(2 * k)).count();
            let n2 = (1..=4).filter(|&k| x(2 * k) || x(2 * k + 1)).count();
            let g2 = (2..=3).contains(&n1.min(n2));
            let g3 = if second {
                !((x(6) || x(7) || !x(4)) && x(5))
            } else {
                !((x(2) || x(3) || !x(8)) && x(1))
            };
            if xh == 1 && g2 && g3 {
                out[c * rows + r] = false;
                changed = true;
            }
        }
    }
    (out, changed)
}

struct PrattLuts {
    cond_s: [bool; 512],
    cond_t: [bool; 512],
    cond_k: [bool; 512],
    uncond_st: [bool; 512],
    uncond_k: [bool; 512],
}

#[derive(Clone, Copy)]
enum PrattMode {
    Shrink,
    Thin,
    Skel,
}

fn pratt_luts() -> &'static PrattLuts {
    static LUTS: OnceLock<PrattLuts> = OnceLock::new();
    LUTS.get_or_init(|| {
        let rot90 =
            |p: [u8; 9]| -> [u8; 9] { [p[6], p[3], p[0], p[7], p[4], p[1], p[8], p[5], p[2]] };
        let fliplr =
            |p: [u8; 9]| -> [u8; 9] { [p[2], p[1], p[0], p[5], p[4], p[3], p[8], p[7], p[6]] };
        let pack = |p: [u8; 9]| -> usize {
            p.iter()
                .enumerate()
                .fold(0usize, |acc, (i, &b)| acc | (usize::from(b != 0) << i))
        };
        let add_rot90 = |tbl: &mut [bool; 512], mut p: [u8; 9]| {
            for _ in 0..4 {
                tbl[pack(p)] = true;
                p = rot90(p);
            }
        };
        let add_rot_flip = |tbl: &mut [bool; 512], p: [u8; 9]| {
            add_rot90(tbl, p);
            add_rot90(tbl, fliplr(p));
        };

        // Conditional mark tables from W. K. Pratt, "Digital Image Processing",
        // 3rd ed., 2001, Section 14.3, Table 14.3-2 (S = shrink, T = thin, K = skel).
        let mut cond_s = [false; 512];
        let mut cond_t = [false; 512];
        let mut cond_k = [false; 512];

        // Bond 1 (S), Bond 2 (S), Bond 3 (S)
        add_rot90(&mut cond_s, [0, 0, 1, 0, 1, 0, 0, 0, 0]);
        add_rot90(&mut cond_s, [0, 0, 0, 0, 1, 1, 0, 0, 0]);
        add_rot_flip(&mut cond_s, [0, 0, 1, 0, 1, 1, 0, 0, 0]);

        // Bond 4 (STK) and Bond 4 (TK)
        for tbl in [&mut cond_s, &mut cond_t, &mut cond_k] {
            add_rot90(tbl, [0, 0, 1, 0, 1, 1, 0, 0, 1]);
        }
        for tbl in [&mut cond_t, &mut cond_k] {
            add_rot90(tbl, [0, 1, 0, 0, 1, 1, 0, 0, 0]);
        }

        // Bond 5 (ST) and Bond 6 (ST)
        for tbl in [&mut cond_s, &mut cond_t] {
            add_rot90(tbl, [0, 1, 1, 0, 1, 1, 0, 0, 0]);
            add_rot_flip(tbl, [1, 1, 0, 0, 1, 1, 0, 0, 0]);
            add_rot_flip(tbl, [1, 1, 0, 0, 1, 1, 0, 0, 1]);
        }

        // Bond 6 (STK), Bond 7 (STK), Bond 8 (STK), Bond 9 (STK), Bond 10 (STK)
        for tbl in [&mut cond_s, &mut cond_t, &mut cond_k] {
            add_rot_flip(tbl, [1, 1, 1, 0, 1, 1, 0, 0, 0]);
            add_rot90(tbl, [1, 1, 1, 0, 1, 1, 0, 0, 1]);
            add_rot90(tbl, [0, 1, 1, 0, 1, 1, 0, 1, 1]);
            add_rot_flip(tbl, [1, 1, 1, 0, 1, 1, 0, 1, 1]);
            add_rot90(tbl, [1, 1, 1, 0, 1, 1, 1, 1, 1]);
        }

        // Bond 11 (K)
        add_rot90(&mut cond_k, [0, 1, 1, 1, 1, 1, 1, 1, 1]);

        // Unconditional preservation tables from Pratt, Table 14.3-3.
        let mut uncond_st = [false; 512];
        let mut uncond_k = [false; 512];
        for k in 0..512usize {
            let bit = |i: usize| -> bool { (k >> i) & 1 != 0 };
            let (m0, m1, m2) = (bit(0), bit(1), bit(2));
            let (m3, m4, m5) = (bit(3), bit(4), bit(5));
            let (m6, m7, m8) = (bit(6), bit(7), bit(8));
            if !m4 {
                continue;
            }
            let s = usize::from(m0)
                + usize::from(m1)
                + usize::from(m2)
                + usize::from(m3)
                + usize::from(m5)
                + usize::from(m6)
                + usize::from(m7)
                + usize::from(m8);
            let vee = (m0 && m2 && (m6 || m7 || m8))
                || (m0 && m6 && (m2 || m5 || m8))
                || (m6 && m8 && (m0 || m1 || m2))
                || (m2 && m8 && (m0 || m3 || m6));
            let diag_branch = (m1 && m5 && m6 && !m2 && !m3 && !m7)
                || (m1 && m3 && m8 && !m0 && !m5 && !m7)
                || (m7 && m3 && m2 && !m1 && !m5 && !m6)
                || (m7 && m5 && m0 && !m1 && !m3 && !m8);

            // Shrink / Thin unconditional preservation
            let st_spur = s == 1 && (m0 || m2 || m5 || m7);
            let st_l = s == 2
                && ((m1 && m2)
                    || (m2 && m5)
                    || (m5 && m8)
                    || (m8 && m7)
                    || (m7 && m6)
                    || (m6 && m3)
                    || (m3 && m0)
                    || (m0 && m1));
            let st_offset = s == 3
                && ((m1 && m2 && m3) || (m0 && m1 && m5) || (m1 && m5 && m8) || (m2 && m5 && m7));
            let st_spur_corner = (m2 && m6 && (m1 || m5) && !m0 && !m3 && !m7 && !m8)
                || (m0 && m8 && (m1 || m3) && !m2 && !m5 && !m6 && !m7)
                || (m2 && m6 && (m3 || m7) && !m0 && !m1 && !m5 && !m8)
                || (m0 && m8 && (m5 || m7) && !m1 && !m2 && !m3 && !m6);
            let st_corner = (m0 && m1 && m3) || (m5 && m7 && m8);
            let st_tee = (m1 && m3 && m5 && !m2 && !m7 && !m8)
                || (m1 && m3 && m5 && !m0 && !m6 && !m7)
                || (m7 && m3 && m5 && !m0 && !m1 && !m6)
                || (m7 && m3 && m5 && !m1 && !m2 && !m8)
                || (m1 && m3 && m7 && !m2 && !m5 && !m8)
                || (m1 && m3 && m7 && !m0 && !m5 && !m6)
                || (m1 && m5 && m7 && !m0 && !m3 && !m6)
                || (m1 && m5 && m7 && !m2 && !m3 && !m8);
            uncond_st[k] = st_spur
                || st_l
                || st_offset
                || st_spur_corner
                || st_corner
                || st_tee
                || vee
                || diag_branch;

            // Skeletonize unconditional preservation
            let k_spur_or_4 = s == 1;
            let k_l_corner = s == 2 && ((m1 && m5) || (m1 && m3) || (m7 && m5) || (m7 && m3));
            let k_corner =
                (m0 && m1 && m3) || (m1 && m2 && m5) || (m3 && m6 && m7) || (m5 && m7 && m8);
            let k_tee =
                (m1 && m3 && m5) || (m7 && m3 && m5) || (m3 && m1 && m7) || (m5 && m1 && m7);
            uncond_k[k] = k_spur_or_4 || k_l_corner || k_corner || k_tee || vee || diag_branch;
        }

        PrattLuts {
            cond_s,
            cond_t,
            cond_k,
            uncond_st,
            uncond_k,
        }
    })
}

/// 9-bit row-major 3x3 neighbourhood index around (r, c), outside = `pad`.
fn block_idx(m: &[bool], rows: usize, cols: usize, r: usize, c: usize, pad: bool) -> usize {
    let mut k = 0usize;
    let mut bit = 0usize;
    for dr in -1isize..=1 {
        let rr = r as isize + dr;
        for dc in -1isize..=1 {
            let cc = c as isize + dc;
            let v = if rr >= 0 && cc >= 0 && (rr as usize) < rows && (cc as usize) < cols {
                m[cc as usize * rows + rr as usize]
            } else {
                pad
            };
            if v {
                k |= 1 << bit;
            }
            bit += 1;
        }
    }
    k
}

/// One two-stage Pratt conditional/unconditional iteration.
fn pratt_step(
    cx: &Cx,
    m: &[bool],
    rows: usize,
    cols: usize,
    mode: PrattMode,
    pad: bool,
) -> Result<Vec<bool>> {
    let luts = pratt_luts();
    let (cond, uncond) = match mode {
        PrattMode::Shrink => (&luts.cond_s, &luts.uncond_st),
        PrattMode::Thin => (&luts.cond_t, &luts.uncond_st),
        PrattMode::Skel => (&luts.cond_k, &luts.uncond_k),
    };
    let mut mark = vec![false; rows * cols];
    for c in 0..cols {
        for r in 0..rows {
            let p = c * rows + r;
            cx.poll(p)?;
            if m[p] && cond[block_idx(m, rows, cols, r, c, pad)] {
                mark[p] = true;
            }
        }
    }
    let mut out = m.to_vec();
    for c in 0..cols {
        for r in 0..rows {
            let p = c * rows + r;
            cx.poll(p)?;
            if mark[p] && !uncond[block_idx(&mark, rows, cols, r, c, false)] {
                out[p] = false;
            }
        }
    }
    Ok(out)
}

/// Diagonal fill with configurable outside padding (used by 'diag' and 'thicken').
fn diag_step(m: &[bool], rows: usize, cols: usize, pad: bool) -> Vec<bool> {
    let mut out = m.to_vec();
    for c in 0..cols {
        for r in 0..rows {
            let p = c * rows + r;
            if m[p] {
                continue;
            }
            let at = |dr: isize, dc: isize| -> bool {
                let rr = r as isize + dr;
                let cc = c as isize + dc;
                if rr >= 0 && cc >= 0 && (rr as usize) < rows && (cc as usize) < cols {
                    m[cc as usize * rows + rr as usize]
                } else {
                    pad
                }
            };
            let n = at(-1, 0);
            let s = at(1, 0);
            let w = at(0, -1);
            let e = at(0, 1);
            if (n && w && !at(-1, -1))
                || (n && e && !at(-1, 1))
                || (s && w && !at(1, -1))
                || (s && e && !at(1, 1))
            {
                out[p] = true;
            }
        }
    }
    out
}

fn bw_step(op: &str, m: &[bool], rows: usize, cols: usize) -> Vec<bool> {
    if op == "diag" {
        return diag_step(m, rows, cols, false);
    }
    let mut out = m.to_vec();
    for c in 0..cols {
        for r in 0..rows {
            let p = m[c * rows + r];
            let n = neighbours(m, rows, cols, r, c);
            let count = n.iter().filter(|&&b| b).count();
            out[c * rows + r] = match op {
                // Interior pixels (all four edge neighbours set) are removed.
                "remove" => p && !(n[0] && n[2] && n[4] && n[6]),
                // Isolated pixels (no neighbour set) are removed.
                "clean" => p && count > 0,
                // Isolated interior 0s (all eight neighbours set) are filled.
                "fill" => p || count == 8,
                "majority" => count + usize::from(p) >= 5,
                // H-break: remove center of the two exact 3x3 H patterns.
                "hbreak" => {
                    let v_h = n[3] && n[2] && n[1] && !n[4] && !n[0] && n[5] && n[6] && n[7];
                    let h_h = n[3] && !n[2] && n[1] && n[4] && n[0] && n[5] && !n[6] && n[7];
                    p && !(v_h || h_h)
                }
                // Spur remove (Pratt Table 14.3-1): remove 1-pixel with a single diagonal neighbour.
                "spur" => p && !(count == 1 && (n[1] || n[3] || n[5] || n[7])),
                // Bridge (Pratt Table 14.3-1): set 0-pixel with >= 2 8-connected neighbour
                // components, excluding the 4 same-side two-corner patterns.
                "bridge" => {
                    if p {
                        true
                    } else {
                        let xh = (0..4)
                            .filter(|&i| !n[2 * i] && (n[2 * i + 1] || n[(2 * i + 2) % 8]))
                            .count();
                        let same_side_corners = count == 2
                            && ((n[3] && n[1])
                                || (n[5] && n[7])
                                || (n[3] && n[5])
                                || (n[1] && n[7]));
                        xh >= 2 && !same_side_corners
                    }
                }
                // Endpoints: 1-pixel with Rutovitz 8-ring crossing number <= 1 and not interior.
                "endpoints" => {
                    let cn = (0..8).filter(|&k| !n[k] && n[(k + 1) % 8]).count();
                    p && count < 8 && cn <= 1
                }
                // Branchpoints: 1-pixel with Rutovitz 8-ring crossing number >= 3.
                "branchpoints" => {
                    let cn = (0..8).filter(|&k| !n[k] && n[(k + 1) % 8]).count();
                    p && cn >= 3
                }
                _ => p,
            };
        }
    }
    out
}

pub(super) fn bwmorph(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err("expected bwmorph(BW, operation) or bwmorph(BW, operation, n)");
    }
    let (rows, cols, mut m) = mask_2d(cx, &args[0])?;
    let Some(op) = text_of(&args[1]) else {
        return cx.err("the operation must be text");
    };
    let op = op.to_ascii_lowercase();
    let n = match args.get(2) {
        None => 1.,
        Some(v) => scalar(cx, v, "n")?,
    };
    if !(n >= 0. && (n.fract() == 0. || n.is_infinite())) {
        return cx.err("n must be a nonnegative integer or Inf");
    }
    match op.as_str() {
        "remove" | "clean" | "fill" | "majority" | "dilate" | "erode" | "open" | "close"
        | "thin" | "skel" | "bothat" | "branchpoints" | "bridge" | "diag" | "endpoints"
        | "hbreak" | "shrink" | "spur" | "thicken" | "tophat" => {}
        _ => return cx.err(format!("unknown operation '{op}'")),
    }
    let limit = if n.is_infinite() {
        rows * cols + 1
    } else {
        n as usize
    };
    let se = Se::square3();
    for i in 0..limit {
        cx.check()?;
        let next = match op.as_str() {
            "thin" => {
                let (a, _) = thin_pass(&m, rows, cols, false);
                thin_pass(&a, rows, cols, true).0
            }
            "shrink" => pratt_step(cx, &m, rows, cols, PrattMode::Shrink, false)?,
            "skel" => pratt_step(cx, &m, rows, cols, PrattMode::Skel, false)?,
            "thicken" => {
                let bg: Vec<bool> = m.iter().map(|&b| !b).collect();
                let thinned = pratt_step(cx, &bg, rows, cols, PrattMode::Thin, true)?;
                let filled = diag_step(&thinned, rows, cols, true);
                filled.into_iter().map(|b| !b).collect()
            }
            "dilate" | "erode" | "open" | "close" | "tophat" | "bothat" => {
                let img = Img {
                    dims: vec![rows, cols],
                    data: m.iter().map(|&b| f64::from(u8::from(b))).collect(),
                    kind: Kind::Logical,
                };
                match op.as_str() {
                    "dilate" => extreme(cx, &img, &se, true)?
                        .data
                        .iter()
                        .map(|&v| v != 0.)
                        .collect(),
                    "erode" => extreme(cx, &img, &se, false)?
                        .data
                        .iter()
                        .map(|&v| v != 0.)
                        .collect(),
                    "open" => extreme(cx, &extreme(cx, &img, &se, false)?, &se, true)?
                        .data
                        .iter()
                        .map(|&v| v != 0.)
                        .collect(),
                    "close" => extreme(cx, &extreme(cx, &img, &se, true)?, &se, false)?
                        .data
                        .iter()
                        .map(|&v| v != 0.)
                        .collect(),
                    "tophat" => {
                        let open = extreme(cx, &extreme(cx, &img, &se, false)?, &se, true)?;
                        m.iter()
                            .zip(open.data.iter())
                            .map(|(&p, &o)| p && o == 0.)
                            .collect()
                    }
                    _ => {
                        let close = extreme(cx, &extreme(cx, &img, &se, true)?, &se, false)?;
                        m.iter()
                            .zip(close.data.iter())
                            .map(|(&p, &c)| !p && c != 0.)
                            .collect()
                    }
                }
            }
            _ => bw_step(&op, &m, rows, cols),
        };
        let done = next == m;
        m = next;
        if done || i > rows * cols {
            break;
        }
    }
    mask_value(cx, rows, cols, &m)
}

fn edt_1d(f: &[f64], d: &mut [f64], sites: &mut Vec<usize>, cuts: &mut Vec<f64>) {
    sites.clear();
    cuts.clear();
    for (q, &fq) in f.iter().enumerate() {
        if !fq.is_finite() {
            continue;
        }
        let mut cut = f64::NEG_INFINITY;
        while let Some(&p) = sites.last() {
            cut = ((fq + (q as f64).powi(2)) - (f[p] + (p as f64).powi(2))) / (2. * (q - p) as f64);
            if cut > *cuts.last().unwrap() {
                break;
            }
            sites.pop();
            cuts.pop();
        }
        if sites.is_empty() {
            cut = f64::NEG_INFINITY;
        }
        sites.push(q);
        cuts.push(cut);
    }
    if sites.is_empty() {
        d.fill(f64::INFINITY);
        return;
    }
    let mut k = 0;
    for (x, slot) in d.iter_mut().enumerate() {
        while k + 1 < sites.len() && cuts[k + 1] < x as f64 {
            k += 1;
        }
        let q = sites[k];
        *slot = f[q] + (x as f64 - q as f64).powi(2);
    }
}

/// N-D distance transform of `!fg` (distance to nearest background voxel),
/// matching `bwdist`'s single-precision output and four distance methods.
fn nd_distance(cx: &Cx, dims: &[usize], fg: &[bool], method: &str) -> Result<Vec<f64>> {
    let n = fg.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let nd = dims.len();
    let mut strides = vec![1usize; nd];
    for k in 1..nd {
        strides[k] = strides[k - 1].saturating_mul(dims[k - 1]);
    }
    let mut d: Vec<f64> = fg
        .iter()
        .map(|&f| if !f { 0.0 } else { f64::INFINITY })
        .collect();
    if method == "euclidean" {
        for axis in 0..nd {
            let len = dims[axis];
            let stride = strides[axis];
            let block = stride * len;
            let mut f = vec![0.0; len];
            let mut dist = vec![0.0; len];
            let mut sites = Vec::with_capacity(len);
            let mut cuts = Vec::with_capacity(len);
            let mut outer = 0;
            while outer < n {
                for inner in 0..stride {
                    cx.poll(outer + inner)?;
                    for i in 0..len {
                        f[i] = d[outer + inner + i * stride];
                    }
                    edt_1d(&f, &mut dist, &mut sites, &mut cuts);
                    for i in 0..len {
                        d[outer + inner + i * stride] = dist[i];
                    }
                }
                outer += block;
            }
        }
        for x in &mut d {
            *x = f64::from(x.sqrt() as f32);
        }
        return Ok(d);
    }

    if nd > 8 {
        return cx.err("chamfer distance transform supports at most 8 dimensions");
    }
    let total = 3usize.pow(nd as u32);
    let center = total / 2;
    // (linear offset, per-axis deltas, weight) for each chamfer neighbour.
    type Offsets = Vec<(isize, Vec<(usize, isize)>, f64)>;
    let mut fwd: Offsets = Vec::new();
    let mut bwd: Offsets = Vec::new();
    for i in 0..total {
        if i == center {
            continue;
        }
        let mut t = i;
        let mut lin = 0isize;
        let mut l1 = 0usize;
        let mut deltas = Vec::new();
        for (k, &stride) in strides.iter().enumerate().take(nd) {
            let dk = (t % 3) as isize - 1;
            t /= 3;
            if dk != 0 {
                lin += dk * stride as isize;
                l1 += 1;
                deltas.push((k, dk));
            }
        }
        if method == "cityblock" && l1 != 1 {
            continue;
        }
        let w = match method {
            "quasi-euclidean" => (l1 as f64).sqrt(),
            _ => 1.0,
        };
        if lin < 0 {
            fwd.push((lin, deltas, w));
        } else {
            bwd.push((lin, deltas, w));
        }
    }

    let mut coords = vec![0usize; nd];
    for reverse in [false, true] {
        let offs = if reverse { &bwd } else { &fwd };
        for step in 0..n {
            cx.poll(step)?;
            let p = if reverse { n - 1 - step } else { step };
            let mut rem = p;
            for k in 0..nd - 1 {
                coords[k] = rem % dims[k];
                rem /= dims[k];
            }
            coords[nd - 1] = rem;
            let mut best = d[p];
            for (lin, deltas, w) in offs {
                if deltas.iter().all(|&(k, dk)| {
                    let c = coords[k] as isize + dk;
                    c >= 0 && (c as usize) < dims[k]
                }) {
                    let q = (p as isize + *lin) as usize;
                    let cand = d[q] + *w;
                    if cand < best {
                        best = cand;
                    }
                }
            }
            d[p] = best;
        }
    }
    for x in &mut d {
        *x = f64::from(*x as f32);
    }
    Ok(d)
}

/// `BW2 = bwulterode(BW)` or `bwulterode(BW, method, conn)`:
/// ultimate erosion = regional maxima of `bwdist(~BW, method)` with connectivity `conn`.
pub(super) fn bwulterode(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    let max_elements = super::super::limits::memory_units(&e.limits);
    let (img, method, fg) = {
        let cx = Cx {
            name: "bwulterode",
            cancel: &e.cancel,
            max_elements,
        };
        if !(1..=3).contains(&args.len()) {
            return cx.err("expected bwulterode(BW) or bwulterode(BW, method, conn)");
        }
        let img = image(&cx, &args[0])?;
        check_elements(&cx, img.len())?;
        let method = match args.get(1) {
            None => "euclidean".to_string(),
            Some(v) => {
                let Some(s) = text_of(v) else {
                    return cx.err("method must be text");
                };
                s.to_ascii_lowercase()
            }
        };
        if !matches!(
            method.as_str(),
            "euclidean" | "cityblock" | "chessboard" | "quasi-euclidean"
        ) {
            return cx.err("unknown distance method");
        }
        let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
        (img, method, fg)
    };
    let dist_val = if img.dims.len() <= 2 {
        let comp_bytes: Vec<u8> = fg.iter().map(|&f| u8::from(!f)).collect();
        let comp_val = Value::Logical(LogicalMatrix::from_column_vec(
            img.rows(),
            img.cols(),
            comp_bytes,
            &e.cancel,
        )?);
        let mut res = super::super::image_segment::call(
            e,
            "bwdist",
            &[comp_val, Value::Text(method)],
            1,
            out,
        )
        .map_err(|err| format!("bwulterode: {err}"))?;
        res.remove(0)
    } else {
        let cx = Cx {
            name: "bwulterode",
            cancel: &e.cancel,
            max_elements,
        };
        let d = nd_distance(&cx, &img.dims, &fg, &method)?;
        value(
            &cx,
            Img {
                dims: img.dims.clone(),
                data: d,
                kind: Kind::Single,
            },
        )?
    };
    let cx = Cx {
        name: "bwulterode",
        cancel: &e.cancel,
        max_elements,
    };
    let mut reg_args = Vec::with_capacity(2);
    reg_args.push(dist_val);
    if let Some(conn) = args.get(2) {
        reg_args.push(conn.clone());
    }
    let reg_val = super::reconstruct::imregional(&cx, &reg_args, true)?;
    let Value::Logical(reg) = reg_val else {
        return cx.err("internal error: expected logical regional maxima");
    };
    let masked: Vec<f64> = reg
        .data()
        .iter()
        .zip(fg.iter())
        .map(|(&r, &f)| f64::from(u8::from(r != 0 && f)))
        .collect();
    value(
        &cx,
        Img {
            dims: img.dims,
            data: masked,
            kind: Kind::Logical,
        },
    )
}

const DIRS4: [(isize, isize); 4] = [(-1, 0), (0, -1), (0, 1), (1, 0)];
const DIRS8: [(isize, isize); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];
pub(super) fn dirs(conn: u8) -> &'static [(isize, isize)] {
    if conn == 4 { &DIRS4 } else { &DIRS8 }
}
fn step(rows: usize, cols: usize, p: usize, d: (isize, isize)) -> Option<usize> {
    let (r, c) = ((p % rows) as isize + d.0, (p / rows) as isize + d.1);
    (r >= 0 && c >= 0 && r < rows as isize && c < cols as isize)
        .then(|| c as usize * rows + r as usize)
}
fn border(rows: usize, cols: usize) -> impl Iterator<Item = usize> {
    (0..rows * cols).filter(move |&p| {
        let (r, c) = (p % rows, p / rows);
        r == 0 || c == 0 || r + 1 == rows || c + 1 == cols
    })
}

#[derive(PartialEq)]
struct Key(f64, usize);
impl Eq for Key {}
impl PartialOrd for Key {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Key {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0).then(o.1.cmp(&self.1))
    }
}

/// Priority flood from the border. `fill` = true: grey hole filling, the
/// smallest over border paths of the path maximum (reconstruction by
/// erosion). `fill` = false: the largest over border paths of the path
/// minimum (reconstruction by dilation of the border values).
fn border_flood(
    cx: &Cx,
    img: &[f64],
    rows: usize,
    cols: usize,
    conn: u8,
    fill: bool,
) -> Result<Vec<f64>> {
    let mut out = vec![f64::NAN; rows * cols];
    let mut done = vec![false; rows * cols];
    let mut heap = BinaryHeap::new();
    let key = |v: f64| if fill { -v } else { v };
    for p in border(rows, cols) {
        done[p] = true;
        out[p] = img[p];
        heap.push(Key(key(img[p]), p));
    }
    let mut n = 0;
    while let Some(Key(k, p)) = heap.pop() {
        n += 1;
        cx.poll(n)?;
        let v = if fill { -k } else { k };
        for &d in dirs(conn) {
            if let Some(q) = step(rows, cols, p, d)
                && !done[q]
            {
                done[q] = true;
                let w = if fill { v.max(img[q]) } else { v.min(img[q]) };
                let w = if img[q].is_nan() { img[q] } else { w };
                out[q] = w;
                heap.push(Key(key(w), q));
            }
        }
    }
    Ok(out)
}

pub(super) fn imfill(cx: &Cx, args: &[Value]) -> Result<Value> {
    super::fill::imfill(cx, args)
}

pub(super) fn bwareaopen(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(2..=3).contains(&args.len()) {
        return cx.err("expected bwareaopen(BW, P) or bwareaopen(BW, P, conn)");
    }
    let (rows, cols, m) = mask_2d(cx, &args[0])?;
    let p = scalar(cx, &args[1], "P")?;
    if p.is_nan() || p < 0. {
        return cx.err("P must be a nonnegative number");
    }
    let conn = match args.get(2) {
        None => 8,
        Some(v) => connectivity(cx, v)?,
    };
    let (labels, n) = label(cx, rows, cols, &m, conn)?;
    let mut sizes = vec![0usize; n + 1];
    for &l in &labels {
        sizes[l as usize] += 1;
    }
    let out: Vec<bool> = labels
        .iter()
        .map(|&l| l != 0 && sizes[l as usize] as f64 >= p)
        .collect();
    mask_value(cx, rows, cols, &out)
}

pub(super) fn imclearborder(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(1..=2).contains(&args.len()) {
        return cx.err("expected imclearborder(I) or imclearborder(I, conn)");
    }
    let img = image_2d(cx, &args[0])?;
    check_elements(cx, img.len())?;
    let conn = match args.get(1) {
        None => 8,
        Some(v) => connectivity(cx, v)?,
    };
    let (rows, cols) = (img.rows(), img.cols());
    if img.kind == Kind::Logical {
        let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
        let (labels, n) = label(cx, rows, cols, &fg, conn)?;
        let mut touching = vec![false; n + 1];
        for p in border(rows, cols) {
            touching[labels[p] as usize] = true;
        }
        let out: Vec<bool> = labels
            .iter()
            .map(|&l| l != 0 && !touching[l as usize])
            .collect();
        return mask_value(cx, rows, cols, &out);
    }
    let rec = border_flood(cx, &img.data, rows, cols, conn, false)?;
    let data = img.data.iter().zip(&rec).map(|(a, b)| a - b).collect();
    value(cx, img.with(data, img.kind))
}
