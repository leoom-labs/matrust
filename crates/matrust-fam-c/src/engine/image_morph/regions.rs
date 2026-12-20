//! Connected components (bwlabel, bwconncomp, labelmatrix) and region
//! measurements (regionprops).
use super::connectivity::euler_number_2d;
use super::morph::dirs;
use super::nd::Grid;
use super::region_geometry::{convex_raster, feret, pixel_hull};
use super::{
    Cx, Img, Kind, check_elements, connectivity, double, image, mask_2d, numbers, scalar, text_of,
    value,
};
use crate::engine::Value;
use crate::table_array::{TableArray, TableParts};
use crate::{
    Array, CellArray, LogicalMatrix, Matrix, NumericClass, Result, StringArray, StructArray,
    TypedArray,
};
use std::sync::Arc;

/// Labels 1..n in the column-major order of each object's first pixel:
/// pixels are scanned in linear-index order and each unlabelled foreground
/// pixel starts a breadth-first fill (Rosenfeld & Pfaltz 1966 give the
/// same partition).
pub(super) fn label(
    cx: &Cx,
    rows: usize,
    cols: usize,
    fg: &[bool],
    conn: u8,
) -> Result<(Vec<u32>, usize)> {
    let mut labels = vec![0u32; rows * cols];
    let mut n = 0u32;
    let mut stack = Vec::new();
    let mut visits = 0usize;
    for start in 0..rows * cols {
        if !fg[start] || labels[start] != 0 {
            continue;
        }
        n += 1;
        labels[start] = n;
        stack.push(start);
        while let Some(p) = stack.pop() {
            visits += 1;
            cx.poll(visits)?;
            let (r, c) = ((p % rows) as isize, (p / rows) as isize);
            for &(dr, dc) in dirs(conn) {
                let (rr, cc) = (r + dr, c + dc);
                if rr < 0 || cc < 0 || rr >= rows as isize || cc >= cols as isize {
                    continue;
                }
                let q = cc as usize * rows + rr as usize;
                if fg[q] && labels[q] == 0 {
                    labels[q] = n;
                    stack.push(q);
                }
            }
        }
    }
    Ok((labels, n as usize))
}

/// Labels 1..n in the column-major order of each object's first pixel for an
/// N-D grid.
// index drives coords and grid.dims
#[allow(clippy::needless_range_loop)]
pub(super) fn label_nd(cx: &Cx, grid: &Grid, fg: &[bool]) -> Result<(Vec<u32>, usize)> {
    let total = fg.len();
    let nd = grid.dims.len();
    let mut labels = vec![0u32; total];
    let mut n = 0u32;
    let mut stack = Vec::new();
    let mut coords = vec![0usize; nd];
    let mut visits = 0usize;
    for start in 0..total {
        if !fg[start] || labels[start] != 0 {
            continue;
        }
        n += 1;
        labels[start] = n;
        stack.push(start);
        while let Some(p) = stack.pop() {
            visits += 1;
            cx.poll(visits)?;
            let mut t = p;
            for k in 0..nd - 1 {
                coords[k] = t % grid.dims[k];
                t /= grid.dims[k];
            }
            coords[nd - 1] = t;
            for off in &grid.offsets {
                let in_bounds =
                    coords
                        .iter()
                        .zip(&off.delta)
                        .zip(&grid.dims)
                        .all(|((&c, &d), &dim)| {
                            let x = c as isize + d;
                            x >= 0 && (x as usize) < dim
                        });
                if !in_bounds {
                    continue;
                }
                let q = (p as isize + off.linear) as usize;
                if fg[q] && labels[q] == 0 {
                    labels[q] = n;
                    stack.push(q);
                }
            }
        }
    }
    Ok((labels, n as usize))
}

fn conn_arg(cx: &Cx, args: &[Value], at: usize) -> Result<u8> {
    match args.get(at) {
        None => Ok(8),
        Some(v) => connectivity(cx, v),
    }
}

pub(super) fn bwlabel(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if args.len() > 2 {
        return cx.err("expected bwlabel(BW) or bwlabel(BW, conn)");
    }
    let (rows, cols, fg) = mask_2d(cx, &args[0])?;
    let conn = conn_arg(cx, args, 1)?;
    let (labels, n) = label(cx, rows, cols, &fg, conn)?;
    let data = labels.iter().map(|&l| f64::from(l)).collect();
    Ok(vec![
        double(rows, cols, data)?,
        Value::Matrix(Matrix::scalar(n as f64)),
    ])
}

/// Pixel lists (0-based linear indices, ascending) of every object.
fn objects(labels: &[u32], n: usize) -> Vec<Vec<usize>> {
    let mut lists = vec![Vec::new(); n];
    for (p, &l) in labels.iter().enumerate() {
        if l != 0 {
            lists[l as usize - 1].push(p);
        }
    }
    lists
}

fn index_column(list: &[usize]) -> Result<Array> {
    let data = list.iter().map(|&p| (p + 1) as f64).collect();
    Ok(Array::Numeric(Matrix::from_column_vec(
        list.len(),
        1,
        data,
    )?))
}

fn conncomp_connectivity_value(cx: &Cx, nd: usize, conn_arg: Option<&Value>) -> Result<Matrix> {
    match conn_arg {
        None => match nd {
            2 => Ok(Matrix::scalar(8.)),
            3 => Ok(Matrix::scalar(26.)),
            _ => {
                let total = 3usize.pow(nd as u32);
                let cols = total / 3;
                Matrix::from_column_vec(3, cols, vec![1.; total])?.with_dims(&vec![3; nd])
            }
        },
        Some(v) if v.dims().iter().product::<usize>() == 1 => {
            Ok(Matrix::scalar(scalar(cx, v, "connectivity")?))
        }
        Some(v) => {
            let data = numbers(cx, v, "connectivity")?;
            let cols = data.len() / 3;
            let m = Matrix::from_column_vec(3, cols, data)?;
            if nd > 2 {
                m.with_dims(&vec![3; nd])
            } else {
                Ok(m)
            }
        }
    }
}

fn conncomp_value(cx: &Cx, dims: &[usize], conn: Matrix, lists: &[Vec<usize>]) -> Result<Value> {
    let cells = lists
        .iter()
        .map(|l| index_column(l).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let cell = CellArray::from_shared(1, lists.len(), cells, cx.cancel)?;
    let names = ["Connectivity", "ImageSize", "NumObjects", "PixelIdxList"]
        .map(String::from)
        .to_vec();
    let slots = vec![
        Arc::new(Array::Numeric(conn)),
        Arc::new(Array::Numeric(Matrix::from_column_vec(
            1,
            dims.len(),
            dims.iter().map(|&d| d as f64).collect(),
        )?)),
        Arc::new(Array::Numeric(Matrix::scalar(lists.len() as f64))),
        Arc::new(Array::Cell(cell)),
    ];
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, cx.cancel,
    )?)))
}

pub(super) fn bwconncomp(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.is_empty() || args.len() > 2 {
        return cx.err("expected bwconncomp(BW) or bwconncomp(BW, conn)");
    }
    let img = image(cx, &args[0])?;
    let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
    if img.dims.len() == 2
        && args
            .get(1)
            .is_none_or(|v| v.dims().iter().product::<usize>() == 1)
    {
        let c = conn_arg(cx, args, 1)?;
        let (labels, n) = label(cx, img.dims[0], img.dims[1], &fg, c)?;
        return conncomp_value(
            cx,
            &img.dims,
            Matrix::scalar(f64::from(c)),
            &objects(&labels, n),
        );
    }
    let grid = Grid::new(cx, &img.dims, args.get(1), false)?;
    let conn_val = conncomp_connectivity_value(cx, img.dims.len(), args.get(1))?;
    let (labels, n) = label_nd(cx, &grid, &fg)?;
    conncomp_value(cx, &img.dims, conn_val, &objects(&labels, n))
}

/// (dims, pixel lists) of a connected-components struct.
fn read_conncomp(cx: &Cx, s: &StructArray) -> Result<(Vec<usize>, Vec<Vec<usize>>)> {
    let field = |name: &str| -> Result<Arc<Array>> {
        match s.field_index(name) {
            Some(f) if s.len() == 1 => Ok(s.get(f, 0)?.clone()),
            _ => cx.err(format!(
                "the connected components struct needs a {name} field"
            )),
        }
    };
    let size = numbers(
        cx,
        &Value::from(field("ImageSize")?.as_ref().clone()),
        "ImageSize",
    )?;
    if size.len() < 2
        || size
            .iter()
            .any(|&d| !d.is_finite() || d < 0. || d.fract() != 0.)
    {
        return cx.err("ImageSize must be a vector of non-negative integers");
    }
    let dims: Vec<usize> = size.iter().map(|&d| d as usize).collect();
    let total = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or("ImageSize overflow")?;
    check_elements(cx, total)?;
    let list = field("PixelIdxList")?;
    let Array::Cell(cell) = list.as_ref() else {
        return cx.err("PixelIdxList must be a cell array");
    };
    let mut lists = Vec::with_capacity(cell.len());
    for i in 0..cell.len() {
        let v = Value::from(cell.get_linear(i)?.as_ref().clone());
        let mut idx = Vec::new();
        for x in numbers(cx, &v, "PixelIdxList")? {
            if !(x >= 1. && x.fract() == 0. && x <= total as f64) {
                return cx.err("PixelIdxList holds an index outside ImageSize");
            }
            idx.push(x as usize - 1);
        }
        lists.push(idx);
    }
    Ok((dims, lists))
}

pub(super) fn labelmatrix(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() != 1 {
        return cx.err("expected labelmatrix(CC)");
    }
    let Value::Container(Array::Struct(s)) = &args[0] else {
        return cx.err("the input must be a connected components struct (from bwconncomp)");
    };
    let (dims, lists) = read_conncomp(cx, s)?;
    let total: usize = dims.iter().product();
    let mut data = vec![0.; total];
    for (k, list) in lists.iter().enumerate() {
        for &p in list {
            data[p] = (k + 1) as f64;
        }
    }
    let rows = dims[0];
    let cols = total
        .checked_div(rows)
        .unwrap_or_else(|| dims[1..].iter().product());
    let nd = dims.len() > 2;
    // The smallest unsigned class that holds the number of objects.
    let n = lists.len() as u64;
    let class = if n <= 255 {
        Some(NumericClass::Uint8)
    } else if n <= 65535 {
        Some(NumericClass::Uint16)
    } else if n <= u64::from(u32::MAX) {
        Some(NumericClass::Uint32)
    } else {
        None
    };
    Ok(match class {
        Some(c) => {
            let t = TypedArray::from_reals(c, rows, cols, data.into_iter())?;
            Value::Container(Array::Typed(if nd { t.with_dims(&dims)? } else { t }))
        }
        None => {
            let m = Matrix::from_column_vec(rows, cols, data)?;
            Value::Matrix(if nd { m.with_dims(&dims)? } else { m })
        }
    })
}

/// The supported 2-D shape properties, in the order 'all' lists them.
const SHAPE: &[&str] = &[
    "Area",
    "Centroid",
    "BoundingBox",
    "SubarrayIdx",
    "MajorAxisLength",
    "MinorAxisLength",
    "Eccentricity",
    "Orientation",
    "ConvexHull",
    "ConvexImage",
    "ConvexArea",
    "Circularity",
    "Image",
    "FilledImage",
    "FilledArea",
    "EulerNumber",
    "Extrema",
    "EquivDiameter",
    "Solidity",
    "Extent",
    "PixelIdxList",
    "PixelList",
    "Perimeter",
    "MaxFeretDiameter",
    "MaxFeretAngle",
    "MaxFeretCoordinates",
    "MinFeretDiameter",
    "MinFeretAngle",
    "MinFeretCoordinates",
    "BoundaryCoordinates",
    "BorderConnections",
    "HasBorderConnections",
];
/// Shape properties supported for N-D (dims.len() > 2) inputs.
const ND_SHAPE: &[&str] = &[
    "Area",
    "Centroid",
    "BoundingBox",
    "SubarrayIdx",
    "Image",
    "FilledImage",
    "FilledArea",
    "PixelIdxList",
    "PixelList",
];
const INTENSITY: &[&str] = &[
    "PixelValues",
    "WeightedCentroid",
    "MeanIntensity",
    "MinIntensity",
    "MaxIntensity",
];

fn property_names(
    cx: &Cx,
    args: &[Value],
    intensity: bool,
    is_nd: bool,
) -> Result<Vec<&'static str>> {
    let mut texts = Vec::new();
    for a in args {
        if let Some(t) = text_of(a) {
            texts.push(t);
        } else if let Value::Container(Array::Cell(c)) = a {
            for i in 0..c.len() {
                match text_of(&Value::from(c.get_linear(i)?.as_ref().clone())) {
                    Some(t) => texts.push(t),
                    None => return cx.err("property names must be text"),
                }
            }
        } else {
            return cx.err("property names must be text or a cell array of text");
        }
    }
    let mut out: Vec<&'static str> = Vec::new();
    let push = |p: &'static str, out: &mut Vec<&'static str>| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    if texts.is_empty() {
        for p in ["Area", "Centroid", "BoundingBox"] {
            push(p, &mut out);
        }
    }
    for t in texts {
        let lower = t.to_ascii_lowercase();
        match lower.as_str() {
            "basic" => {
                for p in ["Area", "Centroid", "BoundingBox"] {
                    push(p, &mut out);
                }
                continue;
            }
            "all" => {
                for p in if is_nd { ND_SHAPE } else { SHAPE } {
                    push(p, &mut out);
                }
                if intensity {
                    for p in INTENSITY {
                        push(p, &mut out);
                    }
                }
                continue;
            }
            "maxferetproperties" | "minferetproperties" => {
                if is_nd {
                    return cx.err(
                        "Feret properties are only supported for 2-D inputs; use regionprops3 for 3-D regions",
                    );
                }
                let names = if lower == "maxferetproperties" {
                    ["MaxFeretDiameter", "MaxFeretAngle", "MaxFeretCoordinates"]
                } else {
                    ["MinFeretDiameter", "MinFeretAngle", "MinFeretCoordinates"]
                };
                for p in names {
                    push(p, &mut out);
                }
                continue;
            }
            "table" | "struct" => {
                return cx.err("the output format ('table' or 'struct') must precede the image");
            }
            _ => {}
        }
        if let Some(p) = SHAPE.iter().find(|p| p.eq_ignore_ascii_case(&t)) {
            if is_nd && !ND_SHAPE.contains(p) {
                return cx.err(format!(
                    "property '{p}' is only supported for 2-D inputs; use regionprops3 for 3-D regions"
                ));
            }
            push(p, &mut out);
        } else if let Some(p) = INTENSITY.iter().find(|p| p.eq_ignore_ascii_case(&t)) {
            if !intensity {
                return cx.err(format!(
                    "the '{p}' property needs an intensity image: regionprops(L, I, '{p}')"
                ));
            }
            push(p, &mut out);
        } else {
            return cx.err(format!("unknown property '{t}'"));
        }
    }
    Ok(out)
}

/// Normalised second central moments with y pointing up (Haralick &
/// Shapiro 1992): uxx and uyy include the 1/12 variance of a unit pixel.
fn ellipse(xs: &[f64], ys: &[f64]) -> (f64, f64, f64, f64) {
    let n = xs.len() as f64;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let mut uxx = 0.;
    let mut uyy = 0.;
    let mut uxy = 0.;
    for (x, y) in xs.iter().zip(ys) {
        let dx = x - mx;
        // Row coordinates grow downwards; the moments use y upwards.
        let dy = -(y - my);
        uxx += dx * dx;
        uyy += dy * dy;
        uxy += dx * dy;
    }
    let uxx = uxx / n + 1. / 12.;
    let uyy = uyy / n + 1. / 12.;
    let uxy = uxy / n;
    let common = ((uxx - uyy).powi(2) + 4. * uxy * uxy).sqrt();
    let major = 2. * 2f64.sqrt() * (uxx + uyy + common).sqrt();
    let minor = 2. * 2f64.sqrt() * (uxx + uyy - common).max(0.).sqrt();
    let ecc = if major > 0. {
        2. * ((major / 2.).powi(2) - (minor / 2.).powi(2)).max(0.).sqrt() / major
    } else {
        0.
    };
    let (num, den) = if uyy > uxx {
        (uyy - uxx + common, 2. * uxy)
    } else {
        (2. * uxy, uxx - uyy + common)
    };
    let orientation = if num == 0. && den == 0. {
        0.
    } else {
        (num / den).atan().to_degrees()
    };
    (major, minor, ecc, orientation)
}

/// Outer boundary of the region containing `start` (its first pixel in
/// column-major order), traced clockwise with Moore neighbourhoods, as
/// 0-based (row, col) points of a closed chain (the start is not repeated).
fn trace(mask: &[bool], rows: usize, cols: usize, start: usize) -> Vec<(isize, isize)> {
    // Clockwise in image coordinates (row down): N, NE, E, SE, S, SW, W, NW.
    const MOORE: [(isize, isize); 8] = [
        (-1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
        (1, 0),
        (1, -1),
        (0, -1),
        (-1, -1),
    ];
    let inside = |r: isize, c: isize| {
        r >= 0
            && c >= 0
            && r < rows as isize
            && c < cols as isize
            && mask[c as usize * rows + r as usize]
    };
    let s = ((start % rows) as isize, (start / rows) as isize);
    // The start is the topmost pixel of the leftmost column: its west
    // neighbour is background. `from` is the direction (from the current
    // pixel) of the background pixel the search starts after.
    let mut points = vec![s];
    let mut p = s;
    let mut from = 6usize;
    let mut first_move: Option<((isize, isize), usize)> = None;
    let limit = 4 * rows * cols + 8;
    for _ in 0..limit {
        let mut found = None;
        for k in 1..=8 {
            let d = (from + k) % 8;
            let q = (p.0 + MOORE[d].0, p.1 + MOORE[d].1);
            if inside(q.0, q.1) {
                found = Some((q, d));
                break;
            }
        }
        let Some((q, d)) = found else {
            return points; // an isolated pixel
        };
        // Jacob's stopping rule: back at the start about to repeat the first move.
        if p == s {
            match first_move {
                None => first_move = Some((q, d)),
                Some(m) if m == (q, d) => {
                    points.pop();
                    return points;
                }
                Some(_) => {}
            }
        }
        // The background pixel examined just before q, seen from q.
        let back = MOORE[(d + 7) % 8];
        let b = (p.0 + back.0 - q.0, p.1 + back.1 - q.1);
        from = MOORE.iter().position(|&m| m == b).unwrap_or(0);
        p = q;
        points.push(p);
    }
    points
}

fn perimeter(points: &[(isize, isize)]) -> f64 {
    if points.len() < 2 {
        return 0.;
    }
    let mut total = 0.;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let (dr, dc) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
        total += if dr + dc == 2 {
            std::f64::consts::SQRT_2
        } else {
            (dr + dc) as f64
        };
    }
    total
}

/// 0-based (first row, last row, first column, last column) of a region.
fn bounds(list: &[usize], rows: usize) -> (usize, usize, usize, usize) {
    let r0 = list.iter().map(|p| p % rows).min().unwrap_or(0);
    let r1 = list.iter().map(|p| p % rows).max().unwrap_or(0);
    let c0 = list.iter().map(|p| p / rows).min().unwrap_or(0);
    let c1 = list.iter().map(|p| p / rows).max().unwrap_or(0);
    (r0, r1, c0, c1)
}

/// Chain length of the outer boundary of a region, traced inside its
/// bounding box (a mask of the whole image per region would cost
/// regions x pixels). The trace starts at the first pixel in column-major
/// order, the topmost pixel of the leftmost column.
fn region_perimeter(list: &[usize], rows: usize) -> f64 {
    let Some(&start) = list.iter().min() else {
        return 0.;
    };
    let (r0, r1, c0, c1) = bounds(list, rows);
    let (h, w) = (r1 - r0 + 1, c1 - c0 + 1);
    let at = |p: usize| (p / rows - c0) * h + p % rows - r0;
    let mut mask = vec![false; h * w];
    for &p in list {
        mask[at(p)] = true;
    }
    perimeter(&trace(&mask, h, w, at(start)))
}

fn array_from_value(v: Value) -> Array {
    match v {
        Value::Matrix(m) => Array::Numeric(m),
        Value::Logical(l) => Array::Logical(l),
        Value::Container(a) => a,
        _ => unreachable!(),
    }
}

/// MATLAB spatial coordinate order: col (x) = dim 1, row (y) = dim 0, z = dim 2, ...
fn matlab_dim(k: usize) -> usize {
    match k {
        0 => 1,
        1 => 0,
        d => d,
    }
}

fn strides_of(dims: &[usize]) -> Result<Vec<usize>> {
    let mut strides = vec![1usize; dims.len()];
    for k in 1..dims.len() {
        strides[k] = strides[k - 1]
            .checked_mul(dims[k - 1])
            .ok_or("image stride overflow")?;
    }
    Ok(strides)
}

/// 0-based (min, max, box_dims) of a region in array dimension order.
fn bounds_nd(
    list: &[usize],
    dims: &[usize],
    strides: &[usize],
) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let nd = dims.len();
    if list.is_empty() {
        return (vec![0; nd], vec![0; nd], vec![0; nd]);
    }
    let mut min_c = vec![usize::MAX; nd];
    let mut max_c = vec![0usize; nd];
    for &p in list {
        for k in 0..nd {
            let c = (p / strides[k]) % dims[k];
            if c < min_c[k] {
                min_c[k] = c;
            }
            if c > max_c[k] {
                max_c[k] = c;
            }
        }
    }
    let box_dims = (0..nd).map(|k| max_c[k] - min_c[k] + 1).collect();
    (min_c, max_c, box_dims)
}

fn region_mask_nd(
    cx: &Cx,
    list: &[usize],
    dims: &[usize],
    strides: &[usize],
    min_c: &[usize],
    box_dims: &[usize],
) -> Result<Vec<bool>> {
    if list.is_empty() {
        return Ok(Vec::new());
    }
    let box_elems = box_dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or("bounding box overflow")?;
    check_elements(cx, box_elems)?;
    let box_strides = strides_of(box_dims)?;
    let mut mask = vec![false; box_elems];
    for &p in list {
        let mut local = 0usize;
        for k in 0..dims.len() {
            let c = (p / strides[k]) % dims[k] - min_c[k];
            local += c * box_strides[k];
        }
        mask[local] = true;
    }
    Ok(mask)
}

fn logical_from_mask(cx: &Cx, box_dims: &[usize], mask: &[bool]) -> Result<Array> {
    if mask.is_empty() || box_dims.contains(&0) {
        return Ok(Array::Logical(LogicalMatrix::from_column_vec(
            0,
            0,
            Vec::new(),
            cx.cancel,
        )?));
    }
    let rows = box_dims[0];
    let cols = mask.len() / rows;
    let bytes = mask.iter().map(|&b| u8::from(b)).collect();
    let m = LogicalMatrix::from_column_vec(rows, cols, bytes, cx.cancel)?;
    Ok(Array::Logical(if box_dims.len() > 2 {
        m.with_dims(box_dims)?
    } else {
        m
    }))
}

/// Binary mask of a region inside its bounding box with holes filled
/// (minimal-connected background: 4-connected in 2-D, 6-connected in 3-D).
// index drives filled plus stride/offset math into seen
#[allow(clippy::needless_range_loop)]
fn filled_mask_nd(
    cx: &Cx,
    list: &[usize],
    dims: &[usize],
    strides: &[usize],
    min_c: &[usize],
    box_dims: &[usize],
) -> Result<(Vec<bool>, usize)> {
    if list.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let nd = dims.len();
    let pad_dims: Vec<usize> = box_dims.iter().map(|&d| d + 2).collect();
    let pad_total = pad_dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or("filled mask overflow")?;
    check_elements(cx, pad_total.saturating_mul(2))?;
    let pad_strides = strides_of(&pad_dims)?;
    let mut fg = vec![false; pad_total];
    for &p in list {
        let mut idx = 0usize;
        for k in 0..nd {
            let c = (p / strides[k]) % dims[k] - min_c[k] + 1;
            idx += c * pad_strides[k];
        }
        fg[idx] = true;
    }
    let mut seen = vec![false; pad_total];
    let mut stack = vec![0usize];
    seen[0] = true;
    let mut visits = 0usize;
    while let Some(p) = stack.pop() {
        visits += 1;
        cx.poll(visits)?;
        for k in 0..nd {
            let c = (p / pad_strides[k]) % pad_dims[k];
            if c > 0 {
                let q = p - pad_strides[k];
                if !fg[q] && !seen[q] {
                    seen[q] = true;
                    stack.push(q);
                }
            }
            if c + 1 < pad_dims[k] {
                let q = p + pad_strides[k];
                if !fg[q] && !seen[q] {
                    seen[q] = true;
                    stack.push(q);
                }
            }
        }
    }
    let box_elems: usize = box_dims.iter().product();
    let box_strides = strides_of(box_dims)?;
    let mut filled = vec![false; box_elems];
    let mut count = 0usize;
    for u in 0..box_elems {
        let mut pad_idx = 0usize;
        for k in 0..nd {
            let c = (u / box_strides[k]) % box_dims[k] + 1;
            pad_idx += c * pad_strides[k];
        }
        if !seen[pad_idx] {
            filled[u] = true;
            count += 1;
        }
    }
    Ok((filled, count))
}

/// 8-by-2 [x, y] pixel-corner extrema in MATLAB regionprops order:
/// [top-left; top-right; right-top; right-bottom; bottom-right; bottom-left; left-bottom; left-top].
fn region_extrema(xs: &[f64], ys: &[f64]) -> Result<Array> {
    if xs.is_empty() {
        return Ok(Array::Numeric(Matrix::from_column_vec(0, 2, Vec::new())?));
    }
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (mut top_min_x, mut top_max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut bot_min_x, mut bot_max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut right_min_y, mut right_max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut left_min_y, mut left_max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for (&x, &y) in xs.iter().zip(ys) {
        if y == min_y {
            top_min_x = top_min_x.min(x);
            top_max_x = top_max_x.max(x);
        }
        if y == max_y {
            bot_min_x = bot_min_x.min(x);
            bot_max_x = bot_max_x.max(x);
        }
        if x == max_x {
            right_min_y = right_min_y.min(y);
            right_max_y = right_max_y.max(y);
        }
        if x == min_x {
            left_min_y = left_min_y.min(y);
            left_max_y = left_max_y.max(y);
        }
    }
    let data = vec![
        top_min_x - 0.5,
        top_max_x + 0.5,
        max_x + 0.5,
        max_x + 0.5,
        bot_max_x + 0.5,
        bot_min_x - 0.5,
        min_x - 0.5,
        min_x - 0.5,
        min_y - 0.5,
        min_y - 0.5,
        right_min_y - 0.5,
        right_max_y + 0.5,
        max_y + 0.5,
        max_y + 0.5,
        left_max_y + 0.5,
        left_min_y - 0.5,
    ];
    Ok(Array::Numeric(Matrix::from_column_vec(8, 2, data)?))
}

/// Closed 8-connected exterior boundary as 1-based [row, col] coordinates
/// (matching bwboundaries(..., 'noholes')).
fn region_boundary_coords(
    list: &[usize],
    rows: usize,
    r0: usize,
    c0: usize,
    h: usize,
    w: usize,
    mask: &[bool],
) -> Result<Array> {
    let Some(&start) = list.iter().min() else {
        return Ok(Array::Numeric(Matrix::from_column_vec(0, 2, Vec::new())?));
    };
    let start_local = (start / rows - c0) * h + (start % rows - r0);
    let pts = trace(mask, h, w, start_local);
    let m = pts.len() + 1;
    let mut data = Vec::with_capacity(2 * m);
    for i in 0..m {
        data.push((r0 as isize + pts[i % pts.len()].0 + 1) as f64);
    }
    for i in 0..m {
        data.push((c0 as isize + pts[i % pts.len()].1 + 1) as f64);
    }
    Ok(Array::Numeric(Matrix::from_column_vec(m, 2, data)?))
}

fn row(values: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(
        1,
        values.len(),
        values.to_vec(),
    )?))
}

struct RegionInput {
    dims: Vec<usize>,
    lists: Vec<Vec<usize>>,
    label_names: Option<Vec<String>>,
}

/// Shared BW / L / CC / categorical interpretation. Numeric label gaps and
/// unused categories retain empty rows.
fn region_input(cx: &Cx, input: &Value) -> Result<RegionInput> {
    Ok(match input {
        Value::Container(Array::Struct(s)) => {
            let (dims, lists) = read_conncomp(cx, s)?;
            RegionInput {
                dims,
                lists,
                label_names: None,
            }
        }
        Value::Container(Array::Categorical(cat)) => {
            let dims = cat.nd_dims().into_owned();
            let cats = cat.categories();
            if cats.len() > 65536 {
                return cx.err("at most 65536 regions are supported");
            }
            let lists = objects(cat.codes(), cats.len());
            RegionInput {
                dims,
                lists,
                label_names: Some(cats.as_ref().clone()),
            }
        }
        Value::Logical(_) => {
            let img = image(cx, input)?;
            let fg: Vec<bool> = img.data.iter().map(|&v| v != 0.).collect();
            let (labels, n) = if img.dims.len() == 2 {
                label(cx, img.dims[0], img.dims[1], &fg, 8)?
            } else {
                let grid = Grid::new(cx, &img.dims, None, false)?;
                label_nd(cx, &grid, &fg)?
            };
            RegionInput {
                dims: img.dims,
                lists: objects(&labels, n),
                label_names: None,
            }
        }
        v => {
            let img = image(cx, v)?;
            let mut max = 0usize;
            for &x in &img.data {
                if !(x >= 0. && x.fract() == 0.) {
                    return cx.err("a label matrix must hold nonnegative integers");
                }
                max = max.max(x as usize);
            }
            if max > 65536 {
                return cx.err("at most 65536 regions are supported");
            }
            let labels: Vec<u32> = img.data.iter().map(|&x| x as u32).collect();
            RegionInput {
                dims: img.dims,
                lists: objects(&labels, max),
                label_names: None,
            }
        }
    })
}

pub(super) fn regionprops(cx: &Cx, args: &[Value]) -> Result<Value> {
    let (table, args) = match text_of(&args[0]).map(|s| s.to_ascii_lowercase()) {
        Some(format) if format == "table" || format == "struct" => {
            if args.len() == 1 {
                return cx.err(
                    "an image or connected components input is required after the output format",
                );
            }
            (format == "table", &args[1..])
        }
        _ => (false, args),
    };
    let input = region_input(cx, &args[0])?;
    let (intensity, rest) = match args.get(1) {
        Some(v) if text_of(v).is_none() && !matches!(v, Value::Container(Array::Cell(_))) => {
            let img = image(cx, v)?;
            if img.dims != input.dims {
                return cx.err("the intensity image must be the same size as the label image");
            }
            (Some(img), &args[2..])
        }
        _ => (None, &args[1..]),
    };
    let is_nd = input.dims.len() > 2;
    let props = property_names(cx, rest, intensity.is_some(), is_nd)?;
    region_measurements(
        cx,
        table,
        &input.dims,
        &input.lists,
        input.label_names.as_deref(),
        intensity.as_ref(),
        &props,
    )
}

// index drives closed-polygon wrap-around hull[i % len] per axis
#[allow(clippy::needless_range_loop)]
fn region_measurements(
    cx: &Cx,
    table: bool,
    dims: &[usize],
    lists: &[Vec<usize>],
    label_names: Option<&[String]>,
    intensity: Option<&Img>,
    props: &[&str],
) -> Result<Value> {
    let n = lists.len();
    let nd = dims.len();
    let rows = dims[0];
    let cols = dims.get(1).copied().unwrap_or(1);
    let strides = strides_of(dims)?;
    let extra = usize::from(label_names.is_some());
    check_elements(cx, n.saturating_mul(props.len() + extra))?;
    let needs_convex = props
        .iter()
        .any(|p| matches!(*p, "ConvexImage" | "ConvexArea" | "Solidity"));
    let needs_feret = props.iter().any(|p| p.contains("Feret"));
    let needs_hull = needs_convex || needs_feret || props.contains(&"ConvexHull");
    let needs_mask = props
        .iter()
        .any(|p| matches!(*p, "Image" | "EulerNumber" | "BoundaryCoordinates"));
    let needs_filled = props
        .iter()
        .any(|p| matches!(*p, "FilledImage" | "FilledArea"));
    let needs_2d_coords = nd == 2
        && props.iter().any(|p| {
            matches!(
                *p,
                "MajorAxisLength" | "MinorAxisLength" | "Eccentricity" | "Orientation" | "Extrema"
            )
        });
    // Bound aggregate work before processing any regions, including widely
    // separated pixels whose bounding boxes are much larger than their lists.
    const MAX_GEOMETRY_WORK: usize = 1 << 28;
    if needs_hull {
        let mut work = 0usize;
        for (i, list) in lists.iter().enumerate() {
            cx.poll(i)?;
            if list.is_empty() {
                continue;
            }
            let (r0, r1, c0, c1) = bounds(list, rows);
            work = work.saturating_add(list.len().saturating_mul(16));
            if needs_convex {
                work = work.saturating_add((c1 - c0 + 1).saturating_mul(2));
                if props.contains(&"ConvexImage") {
                    work = work.saturating_add((c1 - c0 + 1).saturating_mul(r1 - r0 + 1));
                }
            }
            if work > MAX_GEOMETRY_WORK {
                return cx.err(format!(
                    "convex/Feret work exceeds the {MAX_GEOMETRY_WORK}-unit limit; use fewer or smaller regions"
                ));
            }
        }
    }
    let mut slots: Vec<Arc<Array>> = Vec::with_capacity(n * (props.len() + extra));
    let mut output_elements = n.saturating_mul(props.len() + extra);
    for (region_idx, list) in lists.iter().enumerate() {
        // One poll per region: a region costs at most its bounding box.
        cx.check()?;
        if let Some(cats) = label_names {
            slots.push(Arc::new(Array::Str(StringArray::scalar(
                cats[region_idx].as_str(),
            )?)));
        }
        let area = list.len() as f64;
        let (min_c, max_c, box_dims) = bounds_nd(list, dims, &strides);
        let bbox: Vec<f64> = if list.is_empty() {
            let mut b = vec![0.5; nd];
            b.extend(std::iter::repeat_n(0., nd));
            b
        } else {
            let mut b = Vec::with_capacity(2 * nd);
            for k in 0..nd {
                b.push(min_c[matlab_dim(k)] as f64 + 0.5);
            }
            for k in 0..nd {
                b.push(box_dims[matlab_dim(k)] as f64);
            }
            b
        };
        let (xs, ys) = if needs_2d_coords {
            let xs: Vec<f64> = list.iter().map(|p| (p / rows + 1) as f64).collect();
            let ys: Vec<f64> = list.iter().map(|p| (p % rows + 1) as f64).collect();
            (xs, ys)
        } else {
            (Vec::new(), Vec::new())
        };
        let shape = (needs_2d_coords && !list.is_empty()).then(|| ellipse(&xs, &ys));
        let hull = if needs_hull {
            pixel_hull(cx, list, rows)?
        } else {
            Vec::new()
        };
        let (convex_area, convex_image) = if needs_convex {
            let bbox2 = [bbox[0], bbox[1], bbox[2], bbox[3]];
            convex_raster(cx, &hull, bbox2, props.contains(&"ConvexImage"))?
        } else {
            (0, None)
        };
        let feret_values = if needs_feret {
            Some(feret(cx, &hull)?)
        } else {
            None
        };
        let img_mask = if needs_mask {
            Some(region_mask_nd(cx, list, dims, &strides, &min_c, &box_dims)?)
        } else {
            None
        };
        let filled = if needs_filled {
            Some(filled_mask_nd(cx, list, dims, &strides, &min_c, &box_dims)?)
        } else {
            None
        };
        let border_flags = if nd == 2 {
            if list.is_empty() {
                [false; 4]
            } else {
                [
                    min_c[0] == 0,
                    max_c[0] + 1 == rows,
                    min_c[1] == 0,
                    max_c[1] + 1 == cols,
                ]
            }
        } else {
            [false; 4]
        };
        for p in props {
            let a: Array = match *p {
                "Area" => Array::Numeric(Matrix::scalar(area)),
                "Centroid" => {
                    if list.is_empty() {
                        row(&vec![f64::NAN; nd])?
                    } else {
                        let mut sums = vec![0.; nd];
                        for &q in list {
                            for (k, s) in sums.iter_mut().enumerate() {
                                let d = matlab_dim(k);
                                *s += ((q / strides[d]) % dims[d] + 1) as f64;
                            }
                        }
                        for s in &mut sums {
                            *s /= area;
                        }
                        row(&sums)?
                    }
                }
                "BoundingBox" => row(&bbox)?,
                "SubarrayIdx" => {
                    let mut cells = Vec::with_capacity(nd);
                    for k in 0..nd {
                        let v: Vec<f64> = if list.is_empty() {
                            Vec::new()
                        } else {
                            (min_c[k] + 1..=max_c[k] + 1).map(|i| i as f64).collect()
                        };
                        cells.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
                            1,
                            v.len(),
                            v,
                        )?)));
                    }
                    Array::Cell(CellArray::from_shared(1, nd, cells, cx.cancel)?)
                }
                "PixelIdxList" => index_column(list)?,
                "PixelList" => {
                    let mut data = Vec::with_capacity(list.len() * nd);
                    for k in 0..nd {
                        let d = matlab_dim(k);
                        for &q in list {
                            data.push(((q / strides[d]) % dims[d] + 1) as f64);
                        }
                    }
                    Array::Numeric(Matrix::from_column_vec(list.len(), nd, data)?)
                }
                "Image" => logical_from_mask(cx, &box_dims, img_mask.as_ref().expect("requested"))?,
                "FilledImage" => {
                    let (fmask, _) = filled.as_ref().expect("requested");
                    logical_from_mask(cx, &box_dims, fmask)?
                }
                "FilledArea" => {
                    let (_, farea) = filled.as_ref().expect("requested");
                    Array::Numeric(Matrix::scalar(*farea as f64))
                }
                "EulerNumber" => {
                    let e = if list.is_empty() {
                        0.
                    } else {
                        euler_number_2d(
                            cx,
                            box_dims[0],
                            box_dims[1],
                            img_mask.as_ref().expect("requested"),
                            8,
                        )?
                    };
                    Array::Numeric(Matrix::scalar(e))
                }
                "Extrema" => region_extrema(&xs, &ys)?,
                "BoundaryCoordinates" => region_boundary_coords(
                    list,
                    rows,
                    min_c[0],
                    min_c[1],
                    box_dims[0],
                    box_dims[1],
                    img_mask.as_ref().expect("requested"),
                )?,
                "BorderConnections" => Array::Logical(LogicalMatrix::from_column_vec(
                    1,
                    4,
                    border_flags.iter().map(|&b| u8::from(b)).collect(),
                    cx.cancel,
                )?),
                "HasBorderConnections" => Array::Logical(LogicalMatrix::from_column_vec(
                    1,
                    1,
                    vec![u8::from(border_flags.iter().any(|&b| b))],
                    cx.cancel,
                )?),
                "Extent" => Array::Numeric(Matrix::scalar(area / (bbox[2] * bbox[3]))),
                "EquivDiameter" => {
                    Array::Numeric(Matrix::scalar((4. * area / std::f64::consts::PI).sqrt()))
                }
                "MajorAxisLength" => scalar_or_empty(shape.map(|s| s.0)),
                "MinorAxisLength" => scalar_or_empty(shape.map(|s| s.1)),
                "Eccentricity" => scalar_or_empty(shape.map(|s| s.2)),
                "Orientation" => scalar_or_empty(shape.map(|s| s.3)),
                "Perimeter" => Array::Numeric(Matrix::scalar(region_perimeter(list, rows))),
                "ConvexHull" => {
                    // Closed polygon; the calipers use the open version.
                    let n = if hull.is_empty() { 0 } else { hull.len() + 1 };
                    let mut data = Vec::with_capacity(2 * n);
                    for k in 0..2 {
                        for i in 0..n {
                            data.push(hull[i % hull.len()][k]);
                        }
                    }
                    Array::Numeric(Matrix::from_column_vec(n, 2, data)?)
                }
                "ConvexImage" => Array::Logical(convex_image.as_ref().expect("requested").clone()),
                "ConvexArea" => Array::Numeric(Matrix::scalar(convex_area as f64)),
                "Solidity" => Array::Numeric(Matrix::scalar(area / convex_area as f64)),
                "Circularity" => {
                    let p = region_perimeter(list, rows);
                    // The documented R2023a correction, algebraically simplified
                    // for p > 0. The formula is undefined for zero perimeter.
                    let v = if p == 0. {
                        f64::NAN
                    } else {
                        (4. * std::f64::consts::PI * area / (p + std::f64::consts::PI).powi(2))
                            .min(1.)
                    };
                    Array::Numeric(Matrix::scalar(v))
                }
                "MaxFeretDiameter"
                | "MaxFeretAngle"
                | "MaxFeretCoordinates"
                | "MinFeretDiameter"
                | "MinFeretAngle"
                | "MinFeretCoordinates" => {
                    let f = feret_values.as_ref().expect("requested")
                        [usize::from(p.starts_with("Min"))];
                    if p.ends_with("Diameter") {
                        Array::Numeric(Matrix::scalar(f.diameter))
                    } else if p.ends_with("Angle") {
                        Array::Numeric(Matrix::scalar(f.angle))
                    } else {
                        Array::Numeric(Matrix::from_column_vec(
                            2,
                            2,
                            vec![
                                f.coordinates[0][0],
                                f.coordinates[1][0],
                                f.coordinates[0][1],
                                f.coordinates[1][1],
                            ],
                        )?)
                    }
                }
                "MeanIntensity" | "MaxIntensity" | "MinIntensity" | "PixelValues"
                | "WeightedCentroid" => {
                    let img = intensity.expect("checked");
                    intensity_property(cx, p, img, list, dims, &strides)?
                }
                _ => unreachable!("checked property"),
            };
            output_elements = output_elements.saturating_add(a.len());
            check_elements(cx, output_elements)?;
            slots.push(Arc::new(a));
        }
    }
    let mut names: Vec<String> = Vec::with_capacity(props.len() + extra);
    if label_names.is_some() {
        names.push("LabelName".to_string());
    }
    names.extend(props.iter().map(|p| p.to_string()));
    let stride = props.len() + extra;
    if table {
        let mut columns = Vec::with_capacity(stride);
        if let Some(cats) = label_names {
            let data = cats
                .iter()
                .map(|s| Some(Arc::<str>::from(s.as_str())))
                .collect();
            columns.push(Array::Str(StringArray::new(n, 1, data)?));
        }
        for (j, prop) in props.iter().enumerate() {
            let values: Vec<Arc<Array>> = (0..n)
                .map(|i| slots[i * stride + j + extra].clone())
                .collect();
            if matches!(
                *prop,
                "PixelIdxList"
                    | "PixelList"
                    | "ConvexHull"
                    | "ConvexImage"
                    | "MaxFeretCoordinates"
                    | "MinFeretCoordinates"
                    | "Extrema"
                    | "Image"
                    | "FilledImage"
                    | "SubarrayIdx"
                    | "PixelValues"
                    | "BoundaryCoordinates"
            ) {
                columns.push(Array::Cell(CellArray::from_shared(
                    n, 1, values, cx.cancel,
                )?));
            } else if *prop == "BorderConnections" || *prop == "HasBorderConnections" {
                let width = if *prop == "BorderConnections" { 4 } else { 1 };
                check_elements(cx, n.saturating_mul(width))?;
                let mut bytes = vec![0u8; n * width];
                for (i, v) in values.iter().enumerate() {
                    if let Array::Logical(l) = v.as_ref() {
                        for (k, &b) in l.data().iter().take(width).enumerate() {
                            bytes[k * n + i] = b;
                        }
                    }
                }
                columns.push(Array::Logical(LogicalMatrix::from_column_vec(
                    n, width, bytes, cx.cancel,
                )?));
            } else if matches!(*prop, "MaxIntensity" | "MinIntensity") {
                let img = intensity.expect("checked");
                let fill = match img.kind {
                    Kind::Double | Kind::Single => f64::NAN,
                    Kind::Logical | Kind::Int(_) => 0.,
                };
                let mut data = vec![fill; n];
                for (i, v) in values.iter().enumerate() {
                    let nums = numbers(cx, &Value::from(v.as_ref().clone()), prop)?;
                    if let Some(&x) = nums.first() {
                        data[i] = x;
                    }
                }
                columns.push(array_from_value(value(
                    cx,
                    Img {
                        dims: vec![n, 1],
                        data,
                        kind: img.kind,
                    },
                )?));
            } else {
                let width = match *prop {
                    "Centroid" | "WeightedCentroid" => nd,
                    "BoundingBox" => 2 * nd,
                    _ => 1,
                };
                check_elements(cx, n.saturating_mul(width))?;
                let mut data = vec![f64::NAN; n * width];
                for (i, v) in values.iter().enumerate() {
                    let nums = numbers(cx, &Value::from(v.as_ref().clone()), prop)?;
                    for (k, x) in nums.into_iter().take(width).enumerate() {
                        data[k * n + i] = x;
                    }
                }
                columns.push(Array::Numeric(Matrix::from_column_vec(n, width, data)?));
            }
        }
        return Ok(Value::Container(Array::Table(TableArray::new(
            TableParts::new(names, columns, n),
        )?)));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        n, 1, names, slots, cx.cancel,
    )?)))
}

/// The same geometry as regionprops, with the documented short column names.
pub(super) fn bwferet(cx: &Cx, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if args.len() > 2 {
        return cx.err("expected bwferet(BW|CC|L, properties)");
    }
    let property = match args.get(1) {
        None => "MaxFeretProperties".to_owned(),
        Some(v) => text_of(v).ok_or_else(|| format!("{}: properties must be text", cx.name))?,
    };
    let groups: &[&str] = match property.to_ascii_lowercase().as_str() {
        "maxferetproperties" => &["MaxFeretProperties"],
        "minferetproperties" => &["MinFeretProperties"],
        "all" => &["MaxFeretProperties", "MinFeretProperties"],
        _ => {
            return cx
                .err("properties must be 'MaxFeretProperties', 'MinFeretProperties', or 'all'");
        }
    };
    let props = property_names(
        cx,
        &groups
            .iter()
            .map(|s| Value::Text((*s).into()))
            .collect::<Vec<_>>(),
        false,
        false,
    )?;
    let input = region_input(cx, &args[0])?;
    if input.dims.len() != 2 {
        return cx.err("the image must be 2-D (got an N-D array)");
    }
    let (rows, cols) = (input.dims[0], input.dims[1]);
    let Value::Container(Array::Table(table)) =
        region_measurements(cx, true, &input.dims, &input.lists, None, None, &props)?
    else {
        unreachable!()
    };
    let names = table
        .names()
        .iter()
        .map(|s| s.replace("Feret", ""))
        .collect();
    let mut out = vec![Value::Container(Array::Table(TableArray::new(
        TableParts::new(names, table.columns().to_vec(), input.lists.len()),
    )?))];
    if count > 1 {
        check_elements(cx, rows.saturating_mul(cols))?;
        let mut labels = vec![0.; rows * cols];
        let mut visits = 0;
        for (i, list) in input.lists.iter().enumerate() {
            for &p in list {
                cx.poll(visits)?;
                visits += 1;
                labels[p] = (i + 1) as f64;
            }
        }
        out.push(double(rows, cols, labels)?);
    }
    Ok(out)
}

fn scalar_or_empty(v: Option<f64>) -> Array {
    Array::Numeric(match v {
        Some(v) => Matrix::scalar(v),
        None => Matrix::filled(0, 0, 0.).expect("empty"),
    })
}

fn intensity_property(
    cx: &Cx,
    p: &str,
    img: &Img,
    list: &[usize],
    dims: &[usize],
    strides: &[usize],
) -> Result<Array> {
    let values: Vec<f64> = list.iter().map(|&q| img.data[q]).collect();
    Ok(match p {
        "MeanIntensity" => Array::Numeric(Matrix::scalar(if values.is_empty() {
            f64::NAN
        } else {
            values.iter().sum::<f64>() / values.len() as f64
        })),
        "PixelValues" => array_from_value(value(
            cx,
            Img {
                dims: vec![values.len(), 1],
                data: values,
                kind: img.kind,
            },
        )?),
        "WeightedCentroid" => {
            let nd = dims.len();
            let total: f64 = values.iter().sum();
            let mut out = vec![0.; nd];
            for (k, o) in out.iter_mut().enumerate() {
                let d = matlab_dim(k);
                let num: f64 = list
                    .iter()
                    .zip(&values)
                    .map(|(&q, &v)| ((q / strides[d]) % dims[d] + 1) as f64 * v)
                    .sum();
                *o = num / total;
            }
            row(&out)?
        }
        _ => {
            // Max/Min keep the class of the intensity image. Like MATLAB
            // max/min they ignore NaN unless every value is NaN: the fold
            // starts from NaN, which the first value replaces.
            let pick = if p == "MaxIntensity" {
                values
                    .iter()
                    .copied()
                    .fold(f64::NAN, |a, b| if b > a || a.is_nan() { b } else { a })
            } else {
                values
                    .iter()
                    .copied()
                    .fold(f64::NAN, |a, b| if b < a || a.is_nan() { b } else { a })
            };
            let one = Img {
                dims: if values.is_empty() {
                    vec![0, 0]
                } else {
                    vec![1, 1]
                },
                data: if values.is_empty() {
                    vec![]
                } else {
                    vec![pick]
                },
                kind: img.kind,
            };
            array_from_value(value(cx, one)?)
        }
    })
}
