//! N-D connected components labelling (bwlabeln), 2-D Euler number (bweuler),
//! single-object Moore-neighbour boundary tracing (bwtraceboundary), and 2-D
//! pixel-centre convex hull masks (bwconvhull).
//!
//! Clean room (docs/CLEAN_ROOM.md): behaviour from the public MathWorks
//! reference pages and published algorithms:
//! - Gray, "Local properties of binary images in two dimensions", IEEE Trans.
//!   Computers C-20(5), 1971 (bit-quad Euler number).
//! - Moore-neighbour tracing with Jacob's stopping criterion (boundary tracing).
//! - Andrew, "Another efficient algorithm for convex hulls in two dimensions",
//!   Information Processing Letters 9(5), 1979 (monotone chain convex hull).
use super::nd::Grid;
use super::regions::{label, label_nd};
use super::{Cx, connectivity, double, image, mask_2d, mask_value, numbers, scalar, text_of};
use crate::engine::Value;
use crate::{Matrix, Result};

const DIRS8: [(isize, isize); 8] = [
    (-1, 0),  // N
    (-1, 1),  // NE
    (0, 1),   // E
    (1, 1),   // SE
    (1, 0),   // S
    (1, -1),  // SW
    (0, -1),  // W
    (-1, -1), // NW
];

const DIRS4: [(isize, isize); 4] = [
    (-1, 0), // N
    (0, 1),  // E
    (1, 0),  // S
    (0, -1), // W
];

pub(super) fn bwlabeln(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if args.is_empty() || args.len() > 2 {
        return cx.err("expected bwlabeln(BW) or bwlabeln(BW, conn)");
    }
    let img = image(cx, &args[0])?;
    let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
    let grid = Grid::new(cx, &img.dims, args.get(1), false)?;
    let (labels, n) = if img.dims.len() == 2
        && args
            .get(1)
            .is_none_or(|v| v.dims().iter().product::<usize>() == 1)
    {
        let c = match args.get(1) {
            None => 8,
            Some(v) => connectivity(cx, v)?,
        };
        label(cx, img.dims[0], img.dims[1], &fg, c)?
    } else {
        label_nd(cx, &grid, &fg)?
    };
    let data: Vec<f64> = labels.into_iter().map(f64::from).collect();
    let rows = img.dims[0];
    let total = data.len();
    let cols = total
        .checked_div(rows)
        .unwrap_or_else(|| img.dims[1..].iter().product());
    let m = Matrix::from_column_vec(rows, cols, data)?;
    let l_val = Value::Matrix(if img.dims.len() > 2 {
        m.with_dims(&img.dims)?
    } else {
        m
    });
    Ok(vec![l_val, Value::Matrix(Matrix::scalar(n as f64))])
}

/// Gray (1971) bit-quad Euler number over a 0-padded 2-D binary image.
pub(super) fn euler_number_2d(
    cx: &Cx,
    rows: usize,
    cols: usize,
    fg: &[bool],
    conn: u8,
) -> Result<f64> {
    if rows == 0 || cols == 0 {
        return Ok(0.);
    }
    let mut q1 = 0i64;
    let mut q3 = 0i64;
    let mut qd = 0i64;
    let mut visits = 0usize;
    for c in 0..=cols {
        for r in 0..=rows {
            visits += 1;
            cx.poll(visits)?;
            let p00 = r > 0 && c > 0 && fg[(c - 1) * rows + (r - 1)];
            let p10 = r < rows && c > 0 && fg[(c - 1) * rows + r];
            let p01 = r > 0 && c < cols && fg[c * rows + (r - 1)];
            let p11 = r < rows && c < cols && fg[c * rows + r];
            let cnt = u8::from(p00) + u8::from(p10) + u8::from(p01) + u8::from(p11);
            match cnt {
                1 => q1 += 1,
                3 => q3 += 1,
                2 if (p00 && p11) || (p10 && p01) => qd += 1,
                _ => {}
            }
        }
    }
    let num = if conn == 4 {
        q1 - q3 + 2 * qd
    } else {
        q1 - q3 - 2 * qd
    };
    Ok(num as f64 / 4.)
}

pub(super) fn bweuler(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.is_empty() || args.len() > 2 {
        return cx.err("expected bweuler(BW) or bweuler(BW, n)");
    }
    let (rows, cols, fg) = mask_2d(cx, &args[0])?;
    let conn = match args.get(1) {
        None => 8,
        Some(v) => connectivity(cx, v)?,
    };
    Ok(Value::Matrix(Matrix::scalar(euler_number_2d(
        cx, rows, cols, &fg, conn,
    )?)))
}

fn parse_fstep(cx: &Cx, v: &Value) -> Result<usize> {
    let Some(s) = text_of(v) else {
        return cx
            .err("fstep must be a direction string ('N', 'NE', 'E', 'SE', 'S', 'SW', 'W', 'NW')");
    };
    match s.to_ascii_uppercase().as_str() {
        "N" => Ok(0),
        "NE" => Ok(1),
        "E" => Ok(2),
        "SE" => Ok(3),
        "S" => Ok(4),
        "SW" => Ok(5),
        "W" => Ok(6),
        "NW" => Ok(7),
        _ => cx.err("fstep must be 'N', 'NE', 'E', 'SE', 'S', 'SW', 'W', or 'NW'"),
    }
}

pub(super) fn bwtraceboundary(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() < 3 || args.len() > 6 {
        return cx.err("expected bwtraceboundary(BW, P, fstep, [conn, N, dir])");
    }
    let (rows, cols, fg) = mask_2d(cx, &args[0])?;
    let p_coords = numbers(cx, &args[1], "P")?;
    if p_coords.len() != 2 || p_coords.iter().any(|&v| !v.is_finite() || v.fract() != 0.) {
        return cx.err("P must be a 2-element integer vector [row, col]");
    }
    let pr = p_coords[0];
    let pc = p_coords[1];
    if pr < 1. || pr > rows as f64 || pc < 1. || pc > cols as f64 {
        return cx.err("starting point P is outside the image");
    }
    let sr = pr as usize - 1;
    let sc = pc as usize - 1;
    if !fg[sc * rows + sr] {
        return cx.err("starting point is not a foreground pixel");
    }

    let fstep = parse_fstep(cx, &args[2])?;
    let conn = match args.get(3) {
        None => 8,
        Some(v) => connectivity(cx, v)?,
    };
    if conn == 4 && fstep % 2 == 1 {
        return cx.err("fstep must be 'N', 'E', 'S', or 'W' for 4-connectivity");
    }
    let max_n = match args.get(4) {
        None => None,
        Some(v) => {
            let n = scalar(cx, v, "N")?;
            if n.is_infinite() && n > 0. {
                None
            } else if n.is_finite() && n >= 2. && n.fract() == 0. {
                Some(n as usize)
            } else {
                return cx.err("N must be an integer greater than 1, or Inf");
            }
        }
    };
    let clockwise = match args.get(5) {
        None => true,
        Some(v) => match text_of(v).map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("clockwise") => true,
            Some("counterclockwise") => false,
            _ => return cx.err("dir must be 'clockwise' or 'counterclockwise'"),
        },
    };

    // Check that P is on a boundary.
    let on_boundary = if conn == 8 {
        DIRS4.iter().any(|&(dr, dc)| {
            let rr = sr as isize + dr;
            let cc = sc as isize + dc;
            rr < 0
                || cc < 0
                || rr >= rows as isize
                || cc >= cols as isize
                || !fg[cc as usize * rows + rr as usize]
        })
    } else {
        DIRS8.iter().any(|&(dr, dc)| {
            let rr = sr as isize + dr;
            let cc = sc as isize + dc;
            rr < 0
                || cc < 0
                || rr >= rows as isize
                || cc >= cols as isize
                || !fg[cc as usize * rows + rr as usize]
        })
    };
    if !on_boundary {
        return cx.err("starting point is not on a boundary");
    }

    let start = (sr, sc);
    let mut path = vec![start];
    let mut p = start;
    let mut first: Option<(usize, usize)> = None;
    let step_dir: isize = if clockwise { 1 } else { -1 };
    let max_steps = max_n.unwrap_or_else(|| rows * cols * 8 + 2);

    if conn == 8 {
        let mut search = fstep;
        for step in 0..max_steps {
            cx.poll(step)?;
            if path.len() >= max_n.unwrap_or(usize::MAX) {
                break;
            }
            let found = (0..8).find_map(|offset| {
                let d = (search as isize + offset * step_dir).rem_euclid(8) as usize;
                let rr = p.0 as isize + DIRS8[d].0;
                let cc = p.1 as isize + DIRS8[d].1;
                if rr >= 0 && cc >= 0 && rr < rows as isize && cc < cols as isize {
                    let q = (rr as usize, cc as usize);
                    if fg[q.1 * rows + q.0] {
                        return Some((q, d));
                    }
                }
                None
            });
            let Some((q, d)) = found else {
                path.push(start);
                break;
            };
            if p == start && first == Some(q) {
                break;
            }
            if first.is_none() {
                first = Some(q);
            }
            let prev_d = (d as isize - step_dir).rem_euclid(8) as usize;
            let delta = (DIRS8[prev_d].0 - DIRS8[d].0, DIRS8[prev_d].1 - DIRS8[d].1);
            let back = DIRS8
                .iter()
                .position(|&v| v == delta)
                .unwrap_or((d + 4) % 8);
            search = (back as isize + step_dir).rem_euclid(8) as usize;
            p = q;
            path.push(p);
        }
    } else {
        let mut search = fstep / 2;
        for step in 0..max_steps {
            cx.poll(step)?;
            if path.len() >= max_n.unwrap_or(usize::MAX) {
                break;
            }
            let found = (0..4).find_map(|offset| {
                let d = (search as isize + offset * step_dir).rem_euclid(4) as usize;
                let rr = p.0 as isize + DIRS4[d].0;
                let cc = p.1 as isize + DIRS4[d].1;
                if rr >= 0 && cc >= 0 && rr < rows as isize && cc < cols as isize {
                    let q = (rr as usize, cc as usize);
                    if fg[q.1 * rows + q.0] {
                        return Some((q, d));
                    }
                }
                None
            });
            let Some((q, d)) = found else {
                path.push(start);
                break;
            };
            if p == start && first == Some(q) {
                break;
            }
            if first.is_none() {
                first = Some(q);
            }
            search = (d as isize - step_dir).rem_euclid(4) as usize;
            p = q;
            path.push(p);
        }
    }

    if let Some(limit) = max_n {
        path.truncate(limit);
    }
    let mut data = Vec::with_capacity(path.len() * 2);
    for &(r, _) in &path {
        data.push((r + 1) as f64);
    }
    for &(_, c) in &path {
        data.push((c + 1) as f64);
    }
    double(path.len(), 2, data)
}

/// Rasterize the pixel-corner convex hull (shared with `regionprops` `ConvexImage`)
/// for foreground linear indices `list` into `out`.
fn fill_pixel_hull(cx: &Cx, list: &[usize], rows: usize, out: &mut [bool]) -> Result<()> {
    if list.is_empty() {
        return Ok(());
    }
    let (mut min_r, mut max_r, mut min_c, mut max_c) = (usize::MAX, 0, usize::MAX, 0);
    for (i, &idx) in list.iter().enumerate() {
        cx.poll(i)?;
        let (r, c) = (idx % rows, idx / rows);
        min_r = min_r.min(r);
        max_r = max_r.max(r);
        min_c = min_c.min(c);
        max_c = max_c.max(c);
    }
    let h = max_r - min_r + 1;
    let w = max_c - min_c + 1;
    let hull = super::region_geometry::pixel_hull(cx, list, rows)?;
    let bbox = [min_c as f64 + 0.5, min_r as f64 + 0.5, w as f64, h as f64];
    let (_, Some(sub)) = super::region_geometry::convex_raster(cx, &hull, bbox, true)? else {
        return Ok(());
    };
    for dc in 0..w {
        cx.poll(dc)?;
        let dst_col = (min_c + dc) * rows + min_r;
        let src_col = dc * h;
        for dr in 0..h {
            if sub.data[src_col + dr] != 0 {
                out[dst_col + dr] = true;
            }
        }
    }
    Ok(())
}

pub(super) fn bwconvhull(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.is_empty() || args.len() > 3 {
        return cx.err(
            "expected bwconvhull(BW), bwconvhull(BW, method), or bwconvhull(BW, 'objects', conn)",
        );
    }
    let (rows, cols, fg) = mask_2d(cx, &args[0])?;
    let objects_mode = match args.get(1) {
        None => false,
        Some(v) => match text_of(v).map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("union") => false,
            Some("objects") => true,
            _ => return cx.err("method must be 'union' or 'objects'"),
        },
    };
    if !objects_mode && args.len() == 3 {
        return cx.err("connectivity is only supported with 'objects'");
    }
    let mut out = vec![false; rows * cols];
    if !objects_mode {
        let mut list = Vec::new();
        for c in 0..cols {
            cx.poll(c)?;
            for r in 0..rows {
                let idx = c * rows + r;
                if fg[idx] {
                    list.push(idx);
                }
            }
        }
        fill_pixel_hull(cx, &list, rows, &mut out)?;
    } else {
        let grid = Grid::new(cx, &[rows, cols], args.get(2), false)?;
        let (labels, n) = if args
            .get(2)
            .is_none_or(|v| v.dims().iter().product::<usize>() == 1)
        {
            let c = match args.get(2) {
                None => 8,
                Some(v) => connectivity(cx, v)?,
            };
            label(cx, rows, cols, &fg, c)?
        } else {
            label_nd(cx, &grid, &fg)?
        };
        let mut obj_lists = vec![Vec::new(); n];
        for c in 0..cols {
            cx.poll(c)?;
            for r in 0..rows {
                let idx = c * rows + r;
                let l = labels[idx];
                if l != 0 {
                    obj_lists[l as usize - 1].push(idx);
                }
            }
        }
        for (i, list) in obj_lists.iter().enumerate() {
            cx.poll(i)?;
            fill_pixel_hull(cx, list, rows, &mut out)?;
        }
    }
    mask_value(cx, rows, cols, &out)
}
