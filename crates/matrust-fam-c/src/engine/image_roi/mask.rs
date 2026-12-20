//! `createMask` and `inROI`.
//!
//! Pixel rule of `createMask`: a pixel is in the mask when its centre is
//! inside the ROI. A centre exactly on the boundary counts only when the ROI
//! lies towards smaller x (then smaller y) of it, so a boundary through pixel
//! centres keeps the pixels of its right and bottom edges and drops those of
//! its left and top edges: the result the `poly2mask` reference page shows
//! for a square with corners at pixel centres. Circles and ellipses are
//! tested as exact conics, not as their outline polygon.
//!
//! A Line ROI marks the pixels of the digital (Bresenham) line between its
//! end points rounded to the nearest pixel.
//!
//! `inROI` counts the boundary as inside (the reference example reports a
//! corner point of a rectangle as inside).
use super::super::graphics_handles::handle;
use super::super::image_color::{arity, bounded, nums};
use super::{Engine, Value, scalar, shape_of, with_roi};
use crate::plot::{ImageObject, RoiOutline, RoiShape};
use crate::{Array, GraphicsKind, LogicalMatrix, Result};

pub(super) fn has_interior(shape: RoiShape) -> bool {
    shape.outline() == RoiOutline::Closed || shape == RoiShape::Polyline
}
pub(super) fn has_mask(shape: RoiShape) -> bool {
    shape != RoiShape::Cuboid && (has_interior(shape) || shape == RoiShape::Line)
}

/// Where the pixel centres of an image are: `x = x0 + column * dx`,
/// `y = y0 + row * dy` for zero-based indices.
#[derive(Clone, Copy)]
struct Reference {
    rows: usize,
    cols: usize,
    origin: [f64; 2],
    step: [f64; 2],
}

impl Reference {
    fn of(image: &ImageObject) -> Self {
        let step = |range: [f64; 2], n: usize| {
            let d = if n > 1 {
                (range[1] - range[0]) / (n - 1) as f64
            } else {
                1.
            };
            if d.is_finite() && d != 0. { d } else { 1. }
        };
        Self {
            rows: image.rows,
            cols: image.cols,
            origin: [image.x[0], image.y[0]],
            step: [step(image.x, image.cols), step(image.y, image.rows)],
        }
    }
    /// Intrinsic coordinates: pixel (r, c) is centred at x = c, y = r.
    fn intrinsic(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            origin: [1., 1.],
            step: [1., 1.],
        }
    }
    /// Zero-based fractional pixel index of a coordinate.
    fn index(&self, axis: usize, value: f64) -> f64 {
        (value - self.origin[axis]) / self.step[axis]
    }
    /// The zero-based index range that can hold `range`, within `limit`.
    fn span(&self, axis: usize, range: [f64; 2], limit: usize) -> std::ops::Range<usize> {
        let (a, b) = (self.index(axis, range[0]), self.index(axis, range[1]));
        let clamp = |v: f64| v.clamp(0., limit as f64) as usize;
        clamp(a.min(b).floor() - 1.)..clamp(a.max(b).ceil() + 2.)
    }
}

fn dimension(value: &Value, what: &str) -> Result<usize> {
    let v = nums("createMask", value)?;
    if v.len() != 1 || !v[0].is_finite() || v[0] < 1. || v[0].fract() != 0. || v[0] > 1e9 {
        return Err(format!("createMask: {what} must be a positive integer"));
    }
    Ok(v[0] as usize)
}

/// `createMask(roi)`, `createMask(roi, m, n)`, `createMask(roi, I)` and
/// `createMask(roi, hImage)`.
pub(in crate::engine) fn create_mask(e: &mut Engine, a: &[Value]) -> Result<Value> {
    const F: &str = "createMask";
    arity(F, a, 1, 3)?;
    let h = scalar(F, &a[0])?;
    let shape = shape_of(h);
    if !has_mask(shape) {
        return Err(format!(
            "createMask is not defined for {} objects",
            shape.class_name()
        ));
    }
    // The ROI and the image shown in its axes (the topmost one).
    let (roi, associated) = with_roi(e, h, |roi, axes| {
        Ok((roi.clone(), axes.extras.images.last().map(Reference::of)))
    })?;
    let mut reference = associated;
    let size = match &a[1..] {
        [] => None,
        [m, n] => Some((dimension(m, "m")?, dimension(n, "n")?)),
        [target @ Value::Container(Array::Graphics(_))] => {
            let image = handle(target)
                .ok()
                .filter(|h| h.kind() == GraphicsKind::Image)
                .ok_or(
                    "createMask: the second argument must be an image array or one Image object",
                )?;
            let located = e
                .locate_graphics(image)
                .map_err(|_| "createMask: the Image object was deleted".to_owned())?;
            let found = e
                .graphics_figure(located.figure)?
                .all_axes()
                .flat_map(|(_, axes)| axes.extras.images.iter())
                .find(|i| i.identity.same_object(&image.object))
                .map(Reference::of)
                .ok_or("createMask: the Image object was deleted")?;
            reference = Some(found);
            Some((found.rows, found.cols))
        }
        [
            Value::Matrix(_)
            | Value::Logical(_)
            | Value::Complex(_)
            | Value::Container(Array::Typed(_) | Array::Numeric(_) | Array::Logical(_)),
        ] => {
            let dims = a[1].dims();
            Some((dims[0], dims[1]))
        }
        _ => {
            return Err(
                "createMask: use createMask(roi), createMask(roi,m,n), createMask(roi,I) or createMask(roi,hImage)"
                    .into(),
            );
        }
    };
    let (rows, cols) = match (size, reference) {
        (Some(size), _) => size,
        (None, Some(image)) => (image.rows, image.cols),
        (None, None) => {
            return Err(
                "createMask: the axes of the ROI shows no image; give the mask size as createMask(roi,m,n)"
                    .into(),
            );
        }
    };
    if !roi.is_defined() {
        return Err("createMask: the ROI has no position yet".into());
    }
    let count = rows
        .checked_mul(cols)
        .ok_or("createMask: the mask size is too large")?;
    bounded(e, F, count, 2)?;
    // Pixels beyond the associated image stay false (the mask is zero-padded).
    let grid = reference.unwrap_or(Reference::intrinsic(rows, cols));
    let (limit_rows, limit_cols) = (rows.min(grid.rows), cols.min(grid.cols));
    let mut data = vec![0u8; count];
    if matches!(
        shape,
        RoiShape::Polygon | RoiShape::Freehand | RoiShape::AssistedFreehand
    ) && !roi.is_open_path()
    {
        let points = roi.vertices();
        let x: Vec<_> = points.iter().map(|p| grid.index(0, p[0]) + 1.).collect();
        let y: Vec<_> = points.iter().map(|p| grid.index(1, p[1]) + 1.).collect();
        if x.iter().chain(&y).any(|v| !v.is_finite() || v.abs() > 1e12) {
            return Err("createMask: polygon coordinates exceed the 1e12 pixel limit".into());
        }
        let bits =
            super::super::image_roi_math::polygon_mask(e, F, &x, &y, limit_rows, limit_cols)?;
        for c in 0..limit_cols {
            data[c * rows..c * rows + limit_rows]
                .copy_from_slice(&bits[c * limit_rows..(c + 1) * limit_rows]);
        }
    } else if let Some(region) = roi.region() {
        let (xs, ys) = region.bounds();
        let row_span = grid.span(1, ys, limit_rows);
        for c in grid.span(0, xs, limit_cols) {
            if c % 64 == 0 {
                e.check_cancel()?;
            }
            let x = grid.origin[0] + c as f64 * grid.step[0];
            for r in row_span.clone() {
                let y = grid.origin[1] + r as f64 * grid.step[1];
                data[r + c * rows] = u8::from(region.mask_contains([x, y]));
            }
        }
    } else {
        let end = |i: usize| -> Result<[i64; 2]> {
            let c = grid.index(0, roi.position[2 * i]).round();
            let r = grid.index(1, roi.position[2 * i + 1]).round();
            if c.abs() > 1e7 || r.abs() > 1e7 {
                return Err("createMask: the line end points are too far outside the mask".into());
            }
            Ok([r as i64, c as i64])
        };
        let mut work = 0usize;
        for segment in 0..roi.position.len() / 2 - 1 {
            e.check_cancel()?;
            let (from, to) = (end(segment)?, end(segment + 1)?);
            let steps = (to[0] - from[0]).abs().max((to[1] - from[1]).abs()) as usize + 1;
            work = work.saturating_add(steps);
            if work > 20_000_000 {
                return Err(
                    "createMask: line segments exceed the 20000000 pixel work limit".into(),
                );
            }
            bounded(e, F, steps, 2)?;
            raster_line(from, to, |i, [r, c]| {
                if i % 65_536 == 0 {
                    e.check_cancel()?;
                }
                if (0..limit_rows as i64).contains(&r) && (0..limit_cols as i64).contains(&c) {
                    data[r as usize + c as usize * rows] = 1;
                }
                Ok(())
            })?;
        }
    }
    Ok(Value::Logical(LogicalMatrix::from_column_vec(
        rows, cols, data, &e.cancel,
    )?))
}

/// Bresenham's line between two pixels, both included, as [row, column].
fn raster_line(
    from: [i64; 2],
    to: [i64; 2],
    mut emit: impl FnMut(usize, [i64; 2]) -> Result<()>,
) -> Result<()> {
    let (mut major, mut minor) = (from[1], from[0]);
    let (mut d_major, mut d_minor) = ((to[1] - from[1]).abs(), (to[0] - from[0]).abs());
    let (mut s_major, mut s_minor) = ((to[1] - from[1]).signum(), (to[0] - from[0]).signum());
    // The major axis is the one with more steps: columns unless the line is steep.
    let steep = d_minor > d_major;
    if steep {
        std::mem::swap(&mut major, &mut minor);
        std::mem::swap(&mut d_major, &mut d_minor);
        std::mem::swap(&mut s_major, &mut s_minor);
    }
    let mut error = 2 * d_minor - d_major;
    for i in 0..d_major {
        emit(
            i as usize,
            if steep {
                [major, minor]
            } else {
                [minor, major]
            },
        )?;
        while error >= 0 {
            minor += s_minor;
            error -= 2 * d_major;
        }
        major += s_major;
        error += 2 * d_minor;
    }
    emit(d_major as usize, to)
}

#[cfg(test)]
fn digital_line(from: [i64; 2], to: [i64; 2]) -> Vec<[i64; 2]> {
    let mut pixels = Vec::new();
    raster_line(from, to, |_, p| {
        pixels.push(p);
        Ok(())
    })
    .unwrap();
    pixels
}

/// `tf = inROI(roi, x, y)`: one logical per point, as a column.
pub(super) fn in_roi(e: &mut Engine, a: &[Value]) -> Result<Value> {
    const F: &str = "inROI";
    arity(F, a, 3, 4)?;
    let h = scalar(F, &a[0])?;
    let shape = shape_of(h);
    if a.len() == 4 && shape != RoiShape::Cuboid {
        return Err(format!(
            "inROI(roi,x,y,z) is for images.roi.Cuboid objects, not {}",
            shape.class_name()
        ));
    }
    if shape == RoiShape::Cuboid && a.len() != 4 {
        return Err("inROI: Cuboid needs x, y and z coordinates".into());
    }
    if !has_interior(shape) {
        return Err(format!(
            "inROI is not defined for {} objects",
            shape.class_name()
        ));
    }
    let numeric = |v: &Value| match v {
        Value::Text(_) | Value::Complex(_) => Err("inROI: x and y must be real numeric".to_owned()),
        _ => nums(F, v),
    };
    let (x, y) = (numeric(&a[1])?, numeric(&a[2])?);
    if x.len() != y.len() {
        return Err("inROI: x and y must have the same number of elements".into());
    }
    let z = if shape == RoiShape::Cuboid {
        Some(numeric(&a[3])?)
    } else {
        None
    };
    if z.as_ref().is_some_and(|z| z.len() != x.len()) {
        return Err("inROI: x, y and z must have the same number of elements".into());
    }
    bounded(e, F, x.len(), 2)?;
    let roi = with_roi(e, h, |roi, _| {
        if !roi.is_defined() {
            return Err("inROI: the ROI has no position yet".into());
        }
        Ok(roi.clone())
    })?;
    let region = roi.region();
    let points = if region.is_none() && shape != RoiShape::Cuboid {
        roi.vertices()
    } else {
        Vec::new()
    };
    if x.len().saturating_mul(points.len()) > 50_000_000 {
        return Err("inROI: polygon queries exceed the 50000000 edge-test work limit".into());
    }
    let basis = roi.cuboid_basis();
    let mut data = Vec::with_capacity(x.len());
    for (i, (&x, &y)) in x.iter().zip(&y).enumerate() {
        if i % 64 == 0 {
            e.check_cancel()?;
        }
        let inside = if let Some(z) = &z {
            roi.cuboid_contains([x, y, z[i]], &basis)
        } else if let Some(region) = &region {
            region.contains([x, y])
        } else {
            path_contains(&points, [x, y], !roi.is_open_path())
        };
        data.push(u8::from(inside));
    }
    Ok(Value::Logical(LogicalMatrix::from_column_vec(
        data.len(),
        1,
        data,
        &e.cancel,
    )?))
}

/// Even-odd polygon membership, including the boundary. Open paths contain
/// only points on their segments; the mask uses the separate digital rule.
fn path_contains(vertices: &[[f64; 2]], p: [f64; 2], closed: bool) -> bool {
    if p.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let mut inside = false;
    let edges = if closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    for i in 0..edges {
        let (a, b) = (vertices[i], vertices[(i + 1) % vertices.len()]);
        let cross = (p[0] - a[0]) * (b[1] - a[1]) - (p[1] - a[1]) * (b[0] - a[0]);
        if cross == 0.
            && (a[0].min(b[0])..=a[0].max(b[0])).contains(&p[0])
            && (a[1].min(b[1])..=a[1].max(b[1])).contains(&p[1])
        {
            return true;
        }
        if closed
            && (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roi_digital_line_matches_bresenham_in_every_octant() {
        // skimage.draw.line (tool/refs/image/image_roi.py prints these).
        assert_eq!(
            digital_line([1, 1], [4, 8]),
            [
                [1, 1],
                [1, 2],
                [2, 3],
                [2, 4],
                [3, 5],
                [3, 6],
                [4, 7],
                [4, 8]
            ]
        );
        assert_eq!(
            digital_line([6, 2], [0, 0]),
            [[6, 2], [5, 2], [4, 1], [3, 1], [2, 1], [1, 0], [0, 0]]
        );
        assert_eq!(digital_line([3, 3], [3, 3]), [[3, 3]]);
        assert_eq!(
            digital_line([0, 4], [0, 1]),
            [[0, 4], [0, 3], [0, 2], [0, 1]]
        );
    }
}
