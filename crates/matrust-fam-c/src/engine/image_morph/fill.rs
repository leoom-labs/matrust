//! Noninteractive N-D imfill: background flood fill and grayscale minimax
//! paths to the boundary (reconstruction by erosion; Soille 1999).
use super::nd::{Front, Grid, visit, workspace};
use super::{Cx, Kind, image, numbers, text_of, value};
use crate::Result;
use crate::engine::Value;
use std::collections::VecDeque;

pub(super) const INTERACTIVE: &str = "interactive tools (stage 4: image display and ROI seed selection) are not supported; use imfill(BW, 'holes') or imfill(BW, locations[, conn])";

pub(super) fn locations(
    cx: &Cx,
    loc: &Value,
    dims: &[usize],
    subscripts: bool,
) -> Result<Vec<usize>> {
    workspace(cx, loc.dims().iter().product(), 2)?;
    let v = numbers(cx, loc, "locations")?;
    let shape = loc.dims();
    let mut out = Vec::new();
    if subscripts && shape.len() == 2 && shape[1] == dims.len() && !v.is_empty() {
        let count = shape[0];
        for i in 0..count {
            cx.poll(i)?;
            let mut p = 0;
            let mut stride = 1;
            for (k, &size) in dims.iter().enumerate() {
                let x = v[k * count + i];
                if !x.is_finite() || x < 1. || x.fract() != 0. || x > size as f64 {
                    return cx
                        .err("locations must be valid integer subscripts in each image dimension");
                }
                p += (x as usize - 1) * stride;
                stride *= size;
            }
            out.push(p);
        }
    } else {
        if shape.len() != 2 || (shape[0] > 1 && shape[1] > 1) {
            return cx
                .err("locations must be a linear-index vector or an n-by-ndims subscript matrix");
        }
        let len: usize = dims.iter().product();
        for (i, x) in v.into_iter().enumerate() {
            cx.poll(i)?;
            if !x.is_finite() || x < 1. || x.fract() != 0. || x > len as f64 {
                return cx.err("locations must be valid positive integer linear indices");
            }
            out.push(x as usize - 1);
        }
    }
    Ok(out)
}

// index drives reached/done, front.distance, img.data and grid coordinates
#[allow(clippy::needless_range_loop)]
pub(super) fn imfill(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() > 3 {
        return cx.err("expected imfill(BW, locations[, conn]), imfill(BW[, conn], 'holes'), or imfill(I[, conn])");
    }
    let dims = args[0].dims();
    let n = dims.iter().product();
    workspace(cx, n, 8)?;
    let img = image(cx, &args[0])?;
    let binary = img.kind == Kind::Logical;
    let mut rest = &args[1..];
    let holes = if let Some(t) = rest.last().and_then(text_of) {
        if !t.eq_ignore_ascii_case("holes") {
            return cx.err(format!("unknown option '{t}' (only 'holes')"));
        }
        rest = &rest[..rest.len() - 1];
        true
    } else {
        false
    };
    if let Some(t) = rest.iter().find_map(text_of) {
        return cx.err(format!("unknown option '{t}' (only trailing 'holes')"));
    }
    let conn = if holes || !binary {
        if rest.len() > 1 {
            return cx.err(
                "expected at most one connectivity before 'holes' or after a grayscale image",
            );
        }
        rest.first()
    } else {
        if rest.is_empty() {
            return cx.err(INTERACTIVE);
        }
        // Zero is the documented interactive seed-selection sentinel.
        if rest[0].dims().iter().product::<usize>() == 1
            && numbers(cx, &rest[0], "locations")? == [0.]
        {
            return cx.err(INTERACTIVE);
        }
        rest.get(1)
    };
    let grid = Grid::new(cx, &img.dims, conn, true)?;
    let mut visits = 0;
    if binary {
        let seeds = if holes {
            Vec::new()
        } else {
            locations(cx, &rest[0], &img.dims, true)?
        };
        let mut reached = vec![false; n];
        let mut queue = VecDeque::new();
        if holes {
            for p in 0..n {
                cx.poll(p)?;
                if img.data[p] == 0. && grid.border(&grid.coordinates(p)) {
                    reached[p] = true;
                    queue.push_back(p);
                }
            }
        } else {
            for p in seeds {
                if img.data[p] == 0. && !reached[p] {
                    reached[p] = true;
                    queue.push_back(p);
                }
            }
        }
        while let Some(p) = queue.pop_front() {
            let coords = grid.coordinates(p);
            for off in &grid.offsets {
                visit(cx, &mut visits)?;
                if let Some(q) = grid.step(p, &coords, off)
                    && img.data[q] == 0.
                    && !reached[q]
                {
                    reached[q] = true;
                    queue.push_back(q);
                }
            }
        }
        let data = img
            .data
            .iter()
            .zip(reached)
            .map(|(&v, b)| f64::from(u8::from(if holes { !b } else { v != 0. || b })))
            .collect();
        return value(cx, img.with(data, Kind::Logical));
    }
    // D(p) = min_{paths p->boundary} max_{q on path} I(q).
    // An indexed priority flood visits every pixel once; no repeated scans
    // across grayscale levels, and integer/single output keeps the input class.
    let mut front = Front::new(vec![f64::INFINITY; n]);
    let mut done = vec![false; n];
    for p in 0..n {
        cx.poll(p)?;
        if img.data[p].is_nan() {
            front.distance[p] = f64::NAN;
            done[p] = true;
        } else if grid.border(&grid.coordinates(p)) {
            front.set(p, img.data[p]);
        }
    }
    while let Some((p, d)) = front.pop() {
        done[p] = true;
        let coords = grid.coordinates(p);
        for off in &grid.offsets {
            visit(cx, &mut visits)?;
            if let Some(q) = grid.step(p, &coords, off)
                && !done[q]
            {
                let candidate = d.max(img.data[q]);
                if candidate < front.distance[q] {
                    front.set(q, candidate);
                }
            }
        }
    }
    value(cx, img.with(front.distance, img.kind))
}
