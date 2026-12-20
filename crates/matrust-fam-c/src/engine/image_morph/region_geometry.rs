//! Pixel-corner hulls (Andrew's monotone chain) and antipodal rotating calipers.
//! Coordinates are image x/y, with y increasing downwards. No worker pool.
use super::{Cx, check_elements};
use crate::{LogicalMatrix, Result};
use std::collections::BTreeMap;

pub(super) type Point = [f64; 2];

fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// The four corners (x +/- 1/2, y +/- 1/2) of every unit pixel.
/// Only the top/bottom corner at each vertical grid line can be extreme.
/// The ordered map avoids an uninterruptible sort of four points per pixel.
/// Returns an open, positively oriented hull, starting at smallest (x,y).
pub(super) fn pixel_hull(cx: &Cx, list: &[usize], rows: usize) -> Result<Vec<Point>> {
    // Include ordered-map nodes, corner arrays, hull capacity and coordinates;
    // isolated pixels in distinct columns are the largest-workspace case.
    check_elements(cx, list.len().saturating_mul(32))?;
    let mut columns: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for (i, &p) in list.iter().enumerate() {
        cx.poll(i)?;
        let (r, c) = (p % rows, p / rows);
        for x in [c, c + 1] {
            columns
                .entry(x)
                .and_modify(|v| {
                    v.0 = v.0.min(r);
                    v.1 = v.1.max(r + 1);
                })
                .or_insert((r, r + 1));
        }
    }
    let mut points = Vec::with_capacity(2 * columns.len());
    for (x, (lo, hi)) in columns {
        cx.poll(points.len())?;
        points.push([x as f64 + 0.5, lo as f64 + 0.5]);
        points.push([x as f64 + 0.5, hi as f64 + 0.5]);
    }
    if points.is_empty() {
        return Ok(points);
    }
    let mut hull = Vec::with_capacity(points.len() + 1);
    for (i, &p) in points.iter().enumerate() {
        cx.poll(i)?;
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
            hull.pop();
        }
        hull.push(p);
    }
    let lower = hull.len();
    for (i, &p) in points.iter().rev().skip(1).enumerate() {
        cx.poll(i)?;
        while hull.len() > lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop(); // repeated starting vertex
    Ok(hull)
}

/// Rasterize the corner hull at pixel centres, including centres on its boundary.
/// A convex polygon crosses each integer x at most twice: O(hull + bbox pixels),
/// rather than testing every pixel against every hull edge. Area-only callers
/// need just O(bbox width) workspace and do not allocate the binary image.
pub(super) fn convex_raster(
    cx: &Cx,
    hull: &[Point],
    bbox: [f64; 4],
    make_image: bool,
) -> Result<(usize, Option<LogicalMatrix>)> {
    let (h, w) = (bbox[3] as usize, bbox[2] as usize);
    let size = h.saturating_mul(w);
    check_elements(cx, size.saturating_add(w.saturating_mul(2)))?;
    let (x0, y0) = (bbox[0] + 0.5, bbox[1] + 0.5);
    let mut low = vec![f64::INFINITY; w];
    let mut high = vec![f64::NEG_INFINITY; w];
    let mut work = 0usize;
    for i in 0..hull.len() {
        cx.poll(i)?;
        let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
        if a[0] == b[0] {
            continue;
        } // half-integer x cannot hit a centre
        let first = (a[0].min(b[0]).ceil() - x0).max(0.) as usize;
        let last = (a[0].max(b[0]).floor() - x0).min(w as f64 - 1.) as usize;
        for c in first..=last {
            cx.poll(work)?;
            work += 1;
            let x = x0 + c as f64;
            let y = a[1] + (x - a[0]) * (b[1] - a[1]) / (b[0] - a[0]);
            low[c] = low[c].min(y);
            high[c] = high[c].max(y);
        }
    }
    let mut bytes = make_image.then(|| vec![0u8; size]);
    let mut area = 0;
    for c in 0..w {
        cx.poll(c)?;
        // Half-integer input coordinates; this tolerance only absorbs division
        // roundoff when an edge passes exactly through a pixel centre.
        let lo = (low[c] - y0 - 1e-9).ceil().max(0.) as usize;
        let hi = (high[c] - y0 + 1e-9).floor().min(h as f64 - 1.) as usize;
        if lo <= hi && lo < h {
            area += hi - lo + 1;
            if let Some(ref mut out) = bytes {
                for r in lo..=hi {
                    cx.poll(work)?;
                    work += 1;
                    out[c * h + r] = 1;
                }
            }
        }
    }
    let image = bytes
        .map(|v| LogicalMatrix::from_column_vec(h, w, v, cx.cancel))
        .transpose()?;
    Ok((area, image))
}

#[derive(Clone, Copy)]
pub(super) struct Feret {
    pub diameter: f64,
    pub angle: f64,
    pub coordinates: [Point; 2],
}

fn pair_less(a: [Point; 2], b: [Point; 2]) -> bool {
    a.into_iter().flatten().partial_cmp(b.into_iter().flatten()) == Some(std::cmp::Ordering::Less)
}

fn close(a: f64, b: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1.)
}

/// Max endpoints: lexicographically greater endpoint first; equal diameters
/// choose the lexicographically smallest ordered pair. Min endpoints: opposite
/// hull vertex first, perpendicular foot on the supporting line second; equal
/// widths choose the lexicographically smallest (vertex, foot) pair.
/// Angles use atan2 in image coordinates: max endpoint 1 -> 2, min foot -> vertex
/// (the direction shown by the bwferet documentation's minimum examples).
pub(super) fn feret(cx: &Cx, hull: &[Point]) -> Result<[Feret; 2]> {
    let empty = Feret {
        diameter: f64::NAN,
        angle: f64::NAN,
        coordinates: [[f64::NAN; 2]; 2],
    };
    if hull.is_empty() {
        return Ok([empty; 2]);
    }
    let n = hull.len();
    let mut max_sq = -1.;
    let mut min_width = f64::INFINITY;
    let mut max_pair = [[0.; 2]; 2];
    let mut min_pair = max_pair;
    let mut j = 1;
    let mut advances = 0;
    for i in 0..n {
        cx.poll(i)?;
        let (a, b) = (hull[i], hull[(i + 1) % n]);
        while cross(a, b, hull[(j + 1) % n]) > cross(a, b, hull[j]) {
            cx.poll(advances)?;
            advances += 1;
            j = (j + 1) % n;
        }
        let edge = [b[0] - a[0], b[1] - a[1]];
        let length = edge[0].hypot(edge[1]);
        let height = cross(a, b, hull[j]) / length;
        // A parallel opposite edge supplies two antipodes; test both ends.
        let next = (j + 1) % n;
        for k in [j, next] {
            if k == next && cross(a, b, hull[next]) != cross(a, b, hull[j]) {
                continue;
            }
            for p in [a, b] {
                let q = hull[k];
                let pair = if p > q { [p, q] } else { [q, p] };
                let sq = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
                if sq > max_sq && !close(sq, max_sq)
                    || close(sq, max_sq) && pair_less(pair, max_pair)
                {
                    max_sq = sq;
                    max_pair = pair;
                }
            }
            let vertex = hull[k];
            let foot = [
                vertex[0] + edge[1] / length * height,
                vertex[1] - edge[0] / length * height,
            ];
            let pair = [vertex, foot];
            if height < min_width && !close(height, min_width)
                || close(height, min_width) && pair_less(pair, min_pair)
            {
                min_width = height;
                min_pair = pair;
            }
        }
    }
    Ok([
        Feret {
            diameter: max_sq.sqrt(),
            angle: (max_pair[1][1] - max_pair[0][1])
                .atan2(max_pair[1][0] - max_pair[0][0])
                .to_degrees(),
            coordinates: max_pair,
        },
        Feret {
            diameter: min_width,
            angle: (min_pair[0][1] - min_pair[1][1])
                .atan2(min_pair[0][0] - min_pair[1][0])
                .to_degrees(),
            coordinates: min_pair,
        },
    ])
}
