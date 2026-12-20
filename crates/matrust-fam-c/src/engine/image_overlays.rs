//! Image display overlays and composites: visboundaries, viscircles,
//! imcontour, warp, subimage, truesize, montage and imblend.
//!
//! Behaviour from the public MathWorks Image Processing Toolbox reference
//! pages (text only). Every output is built through the existing plotting
//! calls (line, contour, surf, image/imshow, axis), so the objects behave like
//! any other line, contour, surface or image. Choices where the pages leave a
//! detail open (stated on the help pages too):
//!
//! - There is no hggroup object: visboundaries and viscircles return their
//!   lines (the coloured line, then the white under-line when
//!   EnhanceVisibility is on, LineWidth + 1). All boundaries / circles of one
//!   call share one line, separated by NaN.
//! - The surface has no 'texturemap' FaceColor: warp maps the image onto the
//!   surface vertices (nearest sample when the sizes differ) and colours it
//!   with FaceColor 'interp', EdgeColor 'none' through an indexed colormap
//!   (gray(n), the given map, or rgb2ind(RGB, 256, 'nodither')).
//! - imcontour(I, n): n levels equally spaced strictly inside [min max]
//!   (linspace(min, max, n + 2)(2:end-1), the Octave contourc rule).
//! - montage: thumbnails fill the grid row by row, are resized (aspect kept)
//!   to the thumbnail size and centred in it; each thumbnail is padded by
//!   BorderSize on every side; mixed classes go through im2double; the
//!   result is RGB when any frame is RGB, a colormap is given or the
//!   background is not black.
//! - imblend works on the unit scale (im2double) and stores the result in the
//!   background's class; Overlay uses the background as the base layer;
//!   Poisson solves the discrete Poisson equation (Perez et al. 2003) with
//!   conjugate gradients.
use super::image_basic::{self as basic, Img, Kind};
use super::{Engine, Execution, Value};
use crate::{Array, GraphicsKind, Matrix, NumericClass, Result};

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "visboundaries"
            | "viscircles"
            | "imcontour"
            | "warp"
            | "subimage"
            | "truesize"
            | "montage"
            | "imblend"
    )
}

/// Statement-level calls that draw without setting `ans`.
pub fn statement(name: &str) -> bool {
    handles(name) && name != "imblend"
}

/// Points one visboundaries / viscircles call may draw.
const MAX_POINTS: usize = 4_000_000;
/// Circles one viscircles call may draw.
const MAX_CIRCLES: usize = 100_000;
/// Frames one montage may hold.
const MAX_FRAMES: usize = 10_000;
/// Conjugate-gradient iteration cap for the Poisson modes.
const MAX_CG_ITERATIONS: usize = 20_000;

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = match name {
        "imcontour" => 2,
        "truesize" => 0,
        _ => 1,
    };
    // The single-output dispatcher asks for one value even from truesize.
    if count > max.max(1) {
        return Err(format!("{name}: too many output arguments"));
    }
    if a.is_empty() && name != "truesize" {
        return Err(format!("{name}: not enough input arguments"));
    }
    let mut values = with_restore(e, |e| match name {
        "visboundaries" => with_leading_axes(e, a, out, visboundaries),
        "viscircles" => with_leading_axes(e, a, out, viscircles),
        "imcontour" => imcontour(e, a, count, out),
        "warp" => warp(e, a, out).map(|h| vec![h]),
        "subimage" => subimage(e, a, out).map(|h| vec![h]),
        "truesize" => truesize(e, a).map(|()| vec![Value::Void]),
        "montage" => montage(e, a, out).map(|h| vec![h]),
        "imblend" => imblend(e, a, out).map(|v| vec![v]),
        _ => Err(format!("{name}: unknown function")),
    })?;
    e.check_cancel()?;
    values.truncate(count);
    Ok(values)
}

/// Undo figure changes when drawing fails part-way.
fn with_restore<T>(e: &mut Engine, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let old = (e.current_figure, e.figure.clone(), e.other_figures.clone());
    let r = f(e);
    if r.is_err() {
        (e.current_figure, e.figure, e.other_figures) = old;
    }
    r
}

type Drawer = fn(&mut Engine, &[Value], &mut Execution) -> Result<Vec<Value>>;

/// `f(ax, ...)`: draws into the given axes, otherwise the current one.
fn with_leading_axes(
    e: &mut Engine,
    a: &[Value],
    out: &mut Execution,
    f: Drawer,
) -> Result<Vec<Value>> {
    if let Some(h) = a.first().and_then(axes_handle) {
        return e.with_axes(&h, |e| f(e, &a[1..], out));
    }
    f(e, a, out)
}

fn axes_handle(v: &Value) -> Option<crate::GraphicsHandle> {
    super::graphics_handles::handle(v)
        .ok()
        .filter(|h| h.kind() == GraphicsKind::Axes)
        .cloned()
}

// ------------------------------------------------------------------ values

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn scalar(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}

fn row(v: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        v.len(),
        v.to_vec(),
    )?))
}

fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, data)?))
}

fn is_text(e: &Engine, v: &Value) -> bool {
    basic::text(e, v).is_some()
}

fn nums(name: &str, what: &str, v: &Value) -> Result<Vec<f64>> {
    basic::numbers(v).ok_or_else(|| format!("{name}: {what} must be numeric"))
}

fn finite_scalar(name: &str, what: &str, v: &Value) -> Result<f64> {
    match nums(name, what, v)?.as_slice() {
        [x] if x.is_finite() => Ok(*x),
        _ => Err(format!("{name}: {what} must be a finite scalar")),
    }
}

fn flag(e: &Engine, name: &str, what: &str, v: &Value) -> Result<bool> {
    if let Some(t) = basic::text(e, v) {
        return match t.to_ascii_lowercase().as_str() {
            "on" | "true" => Ok(true),
            "off" | "false" => Ok(false),
            _ => Err(format!("{name}: {what} must be true or false")),
        };
    }
    match nums(name, what, v)?.as_slice() {
        [x] if !x.is_nan() => Ok(*x != 0.),
        _ => Err(format!("{name}: {what} must be a logical scalar")),
    }
}

/// Name-value pairs with lower-case names.
fn pairs<'a>(e: &Engine, name: &str, a: &'a [Value]) -> Result<Vec<(String, &'a Value)>> {
    if !a.len().is_multiple_of(2) {
        return Err(format!("{name}: name-value arguments must come in pairs"));
    }
    a.chunks(2)
        .map(|p| {
            basic::text(e, &p[0])
                .map(|s| (s.to_ascii_lowercase(), &p[1]))
                .ok_or_else(|| format!("{name}: expected a parameter name"))
        })
        .collect()
}

fn unknown(name: &str, key: &str, supported: &str) -> String {
    format!("{name}: unknown parameter '{key}' (supported: {supported})")
}

/// Unit scale of one sample (im2double).
fn unit(kind: Kind, v: f64) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => v / 255.,
        Kind::Typed(NumericClass::Uint16) => v / 65535.,
        Kind::Typed(NumericClass::Int16) => (v + 32768.) / 65535.,
        _ => v,
    }
}

/// Inverse of [`unit`]; integer rounding/saturation happens in to_value.
fn from_unit(kind: Kind, v: f64) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => v * 255.,
        Kind::Typed(NumericClass::Uint16) => v * 65535.,
        Kind::Typed(NumericClass::Int16) => v * 65535. - 32768.,
        _ => v,
    }
}

fn unit_img(img: &Img) -> Img {
    Img {
        h: img.h,
        w: img.w,
        c: img.c,
        kind: Kind::Double,
        data: img.data.iter().map(|&v| unit(img.kind, v)).collect(),
    }
}

/// RGB triplet from a colour name, short name, hex code or triplet.
fn color(e: &Engine, name: &str, what: &str, v: &Value) -> Result<[f64; 3]> {
    if let Some(t) = basic::text(e, v) {
        let t = t.trim().to_ascii_lowercase();
        let named = match t.as_str() {
            "red" | "r" => Some([1., 0., 0.]),
            "green" | "g" => Some([0., 1., 0.]),
            "blue" | "b" => Some([0., 0., 1.]),
            "cyan" | "c" => Some([0., 1., 1.]),
            "magenta" | "m" => Some([1., 0., 1.]),
            "yellow" | "y" => Some([1., 1., 0.]),
            "black" | "k" => Some([0., 0., 0.]),
            "white" | "w" => Some([1., 1., 1.]),
            _ => None,
        };
        if let Some(c) = named {
            return Ok(c);
        }
        if let Some(hex) = t.strip_prefix('#') {
            let digits: Vec<u32> = hex.chars().filter_map(|c| c.to_digit(16)).collect();
            if digits.len() == hex.len() {
                match digits.as_slice() {
                    [r, g, b] => return Ok([*r, *g, *b].map(|d| f64::from(d * 17) / 255.)),
                    [r1, r2, g1, g2, b1, b2] => {
                        return Ok([(r1, r2), (g1, g2), (b1, b2)]
                            .map(|(h, l)| f64::from(h * 16 + l) / 255.));
                    }
                    _ => {}
                }
            }
        }
        return Err(format!("{name}: unknown {what} '{t}'"));
    }
    match nums(name, what, v)?.as_slice() {
        [r, g, b] if [r, g, b].iter().all(|c| (0. ..=1.).contains(*c)) => Ok([*r, *g, *b]),
        _ => Err(format!(
            "{name}: {what} must be a colour name, hex code or RGB triplet in [0, 1]"
        )),
    }
}

// ------------------------------------------------------ line overlays

struct LineStyle {
    color: Value,
    style: String,
    width: f64,
    enhance: bool,
}

fn line_style(e: &Engine, name: &str, nv: &[Value]) -> Result<LineStyle> {
    let mut s = LineStyle {
        color: text("red"),
        style: "-".into(),
        width: 2.,
        enhance: true,
    };
    for (key, v) in pairs(e, name, nv)? {
        match key.as_str() {
            "color" => {
                color(e, name, "Color", v)?;
                s.color = v.clone();
            }
            "linestyle" => {
                let t =
                    basic::text(e, v).ok_or_else(|| format!("{name}: LineStyle must be text"))?;
                if !matches!(t.as_str(), "-" | "--" | ":" | "-." | "none") {
                    return Err(format!(
                        "{name}: LineStyle must be '-', '--', ':', '-.' or 'none'"
                    ));
                }
                s.style = t;
            }
            "linewidth" => {
                let w = finite_scalar(name, "LineWidth", v)?;
                if w <= 0. {
                    return Err(format!("{name}: LineWidth must be positive"));
                }
                s.width = w;
            }
            "enhancevisibility" => s.enhance = flag(e, name, "EnhanceVisibility", v)?,
            _ => {
                return Err(unknown(
                    name,
                    &key,
                    "Color, LineStyle, LineWidth, EnhanceVisibility",
                ));
            }
        }
    }
    Ok(s)
}

/// Draws the NaN-separated polyline: the coloured line first, then the white
/// under-line (below it in stacking order) when EnhanceVisibility is on.
fn draw_lines(
    e: &mut Engine,
    out: &mut Execution,
    x: Vec<f64>,
    y: Vec<f64>,
    s: &LineStyle,
) -> Result<Vec<Value>> {
    let (x, y) = if x.is_empty() {
        (vec![f64::NAN], vec![f64::NAN])
    } else {
        (x, y)
    };
    let (xv, yv) = (row(&x)?, row(&y)?);
    let mut handles = Vec::with_capacity(2);
    if s.enhance {
        handles.push(e.call(
            "line",
            vec![
                xv.clone(),
                yv.clone(),
                text("Color"),
                text("white"),
                text("LineStyle"),
                text(&s.style),
                text("LineWidth"),
                scalar(s.width + 1.),
            ],
            out,
        )?);
    }
    let top = e.call(
        "line",
        vec![
            xv,
            yv,
            text("Color"),
            s.color.clone(),
            text("LineStyle"),
            text(&s.style),
            text("LineWidth"),
            scalar(s.width),
        ],
        out,
    )?;
    handles.insert(0, top);
    let h = if handles.len() == 1 {
        handles.remove(0)
    } else {
        e.call("vertcat", handles, out)?
    };
    Ok(vec![h])
}

fn visboundaries(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let name = "visboundaries";
    let first = a
        .first()
        .ok_or("visboundaries: not enough input arguments")?;
    let style = line_style(e, name, &a[1..])?;
    let cell = match first {
        Value::Container(Array::Cell(c)) => c.clone(),
        _ => {
            let dims = first.dims();
            if dims.len() != 2 {
                return Err(format!("{name}: BW must be a 2-D binary image"));
            }
            basic::numbers(first)
                .ok_or_else(|| format!("{name}: BW must be a 2-D logical or numeric image"))?;
            match e.call("bwboundaries", vec![first.clone()], out)? {
                Value::Container(Array::Cell(c)) => c,
                _ => return Err(format!("{name}: bwboundaries returned no cell array")),
            }
        }
    };
    let (mut x, mut y) = (Vec::new(), Vec::new());
    for i in 0..cell.len() {
        e.check_cancel()?;
        let item = Value::from(cell.get_linear(i)?.as_ref().clone());
        let dims = item.dims();
        let p = basic::numbers(&item).filter(|_| dims.len() == 2 && dims[1] == 2);
        let Some(p) = p else {
            return Err(format!(
                "{name}: each boundary must be a Q-by-2 matrix of [row column] points"
            ));
        };
        let q = dims[0];
        if x.len() + q + 1 > MAX_POINTS {
            return Err(format!("{name}: more than {MAX_POINTS} boundary points"));
        }
        if !x.is_empty() {
            x.push(f64::NAN);
            y.push(f64::NAN);
        }
        x.extend_from_slice(&p[q..]);
        y.extend_from_slice(&p[..q]);
    }
    draw_lines(e, out, x, y, &style)
}

/// Segments drawn for a circle of radius r (about one per pixel of perimeter).
fn circle_segments(r: f64) -> usize {
    ((2. * std::f64::consts::PI * r).ceil() as usize).clamp(32, 1024)
}

fn viscircles(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let name = "viscircles";
    if a.len() < 2 {
        return Err(format!("{name}: expected viscircles(centers, radii, ...)"));
    }
    let style = line_style(e, name, &a[2..])?;
    let cdims = a[0].dims();
    let centers = nums(name, "centers", &a[0])?;
    if cdims.len() != 2 || (cdims[1] != 2 && !centers.is_empty()) {
        return Err(format!("{name}: centers must be an N-by-2 matrix of [x y]"));
    }
    let n = if centers.is_empty() { 0 } else { cdims[0] };
    let radii = nums(name, "radii", &a[1])?;
    if radii.len() != n && !(radii.len() == 1 && n > 0) {
        return Err(format!(
            "{name}: radii must have one value per center (or one value for all)"
        ));
    }
    if n > MAX_CIRCLES {
        return Err(format!("{name}: at most {MAX_CIRCLES} circles per call"));
    }
    if centers.iter().chain(&radii).any(|v| !v.is_finite()) || radii.iter().any(|&r| r < 0.) {
        return Err(format!(
            "{name}: centers must be finite and radii finite and nonnegative"
        ));
    }
    let (mut x, mut y) = (Vec::new(), Vec::new());
    for i in 0..n {
        e.check_cancel()?;
        let r = if radii.len() == 1 { radii[0] } else { radii[i] };
        let (cx, cy) = (centers[i], centers[i + n]);
        let k = circle_segments(r);
        if x.len() + k + 2 > MAX_POINTS {
            return Err(format!("{name}: more than {MAX_POINTS} circle points"));
        }
        if i > 0 {
            x.push(f64::NAN);
            y.push(f64::NAN);
        }
        for j in 0..=k {
            let t = 2. * std::f64::consts::PI * (j % k) as f64 / k as f64;
            x.push(cx + r * t.cos());
            y.push(cy + r * t.sin());
        }
    }
    draw_lines(e, out, x, y, &style)
}

// ------------------------------------------------------------ imcontour

/// x or y of imcontour: [lo hi] spans the image, n values are used as given.
fn axis_vector(name: &str, what: &str, v: &Value, n: usize) -> Result<Vec<f64>> {
    let d = nums(name, what, v)?;
    if d.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: {what} must be finite"));
    }
    match d.len() {
        len if len == n => Ok(d),
        2 => Ok((0..n)
            .map(|i| {
                if n == 1 {
                    d[0]
                } else {
                    d[0] + (d[1] - d[0]) * i as f64 / (n - 1) as f64
                }
            })
            .collect()),
        _ => Err(format!(
            "{name}: {what} must have 2 elements or one per image {}",
            if what == "x" { "column" } else { "row" }
        )),
    }
}

fn imcontour(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    let name = "imcontour";
    let (numeric, spec) = match a.split_last() {
        Some((last, rest)) if is_text(e, last) => (rest, Some(last.clone())),
        _ => (a, None),
    };
    if numeric.iter().any(|v| is_text(e, v)) {
        return Err(format!("{name}: LineSpec must be the last argument"));
    }
    let (xy, image, levels) = match numeric {
        [i] => (None, i, None),
        [i, l] => (None, i, Some(l)),
        [x, y, i] => (Some((x, y)), i, None),
        [x, y, i, l] => (Some((x, y)), i, Some(l)),
        _ => {
            return Err(format!(
                "{name}: use imcontour(I), imcontour(I, n), imcontour(I, V), imcontour(x, y, ...) or imcontour(..., LineSpec)"
            ));
        }
    };
    let img = basic::image(e, name, image)?;
    if img.c != 1 || image.dims().len() != 2 {
        return Err(format!("{name}: I must be a 2-D grayscale image"));
    }
    if img.h < 2 || img.w < 2 {
        return Err(format!("{name}: I must be at least 2-by-2"));
    }
    let (xs, ys) = match xy {
        Some((x, y)) => (
            axis_vector(name, "x", x, img.w)?,
            axis_vector(name, "y", y, img.h)?,
        ),
        None => (
            (1..=img.w).map(|v| v as f64).collect(),
            (1..=img.h).map(|v| v as f64).collect(),
        ),
    };
    let z = matrix(img.h, img.w, img.data.clone())?;
    let level_values: Option<Vec<f64>> = match levels {
        None => None,
        Some(l) => {
            let v = nums(name, "levels", l)?;
            match v.as_slice() {
                [n] => {
                    if !(n.is_finite() && *n >= 1. && n.fract() == 0. && *n <= 1000.) {
                        return Err(format!(
                            "{name}: the number of levels must be an integer in 1..1000"
                        ));
                    }
                    let finite = img.data.iter().copied().filter(|v| v.is_finite());
                    let lo = finite.clone().fold(f64::INFINITY, f64::min);
                    let hi = finite.fold(f64::NEG_INFINITY, f64::max);
                    if !lo.is_finite() {
                        return Err(format!("{name}: I has no finite values"));
                    }
                    let n = *n as usize;
                    Some(
                        (1..=n)
                            .map(|k| lo + (hi - lo) * k as f64 / (n + 1) as f64)
                            .collect(),
                    )
                }
                [] => return Err(format!("{name}: V must not be empty")),
                _ if v.iter().any(|x| !x.is_finite()) => {
                    return Err(format!("{name}: V must be finite"));
                }
                _ => Some(v),
            }
        }
    };
    // A one-element level vector would read as a count: [v v] draws one level.
    let level_arg = |v: &[f64]| -> Result<Value> {
        if v.len() == 1 {
            row(&[v[0], v[0]])
        } else {
            row(v)
        }
    };
    let mut args = vec![row(&xs)?, row(&ys)?, z];
    if let Some(v) = &level_values {
        args.push(level_arg(v)?);
    }
    if let Some(s) = spec {
        args.push(s);
    }
    // Both outputs of contour: the contour matrix and the contour object.
    let mut both = super::plots_2d_more::call(e, "contour", &args, 2, out)?;
    if both.len() != 2 {
        return Err(format!("{name}: contour returned no contour object"));
    }
    let h = both.pop().expect("two outputs");
    let c = both.pop().expect("two outputs");
    e.call("axis", vec![text("ij")], out)?;
    e.call("axis", vec![text("image")], out)?;
    Ok(if count < 2 { vec![c] } else { vec![c, h] })
}

// ------------------------------------------------------------------ warp

/// Indexed colouring of a texture: per-vertex index (1-based) and colormap.
struct Texture {
    index: Img,
    map: Vec<[f64; 3]>,
}

fn colormap_rows(name: &str, v: &Value) -> Result<Vec<[f64; 3]>> {
    let d = nums(name, "map", v)?;
    let dims = v.dims();
    if dims.len() != 2 || dims[1] != 3 || dims[0] == 0 {
        return Err(format!("{name}: map must be a c-by-3 colormap"));
    }
    let m = dims[0];
    if m > crate::plot::MAX_COLORMAP_ROWS {
        return Err(format!(
            "{name}: map has more than {} rows",
            crate::plot::MAX_COLORMAP_ROWS
        ));
    }
    if d.iter().any(|c| !(0. ..=1.).contains(c)) {
        return Err(format!("{name}: map values must be in [0, 1]"));
    }
    Ok((0..m).map(|i| [d[i], d[i + m], d[i + 2 * m]]).collect())
}

fn looks_like_map(v: &Value) -> bool {
    let dims = v.dims();
    dims.len() == 2
        && dims[1] == 3
        && dims[0] >= 1
        && basic::numbers(v).is_some_and(|d| d.iter().all(|c| (0. ..=1.).contains(c)))
}

fn class_range(kind: Kind) -> [f64; 2] {
    match kind {
        Kind::Typed(NumericClass::Uint8) => [0., 255.],
        Kind::Typed(NumericClass::Uint16) => [0., 65535.],
        Kind::Typed(NumericClass::Int16) => [-32768., 32767.],
        _ => [0., 1.],
    }
}

/// 1-based colormap rows of an indexed image (doubles from 1, integers
/// from 0), clamped to the map.
fn index_rows(img: &Img, m: usize) -> Vec<f64> {
    let zero = !matches!(img.kind, Kind::Double | Kind::Typed(NumericClass::Single));
    img.data
        .iter()
        .map(|&v| {
            let k = if v.is_nan() {
                1.
            } else {
                v.round() + f64::from(u8::from(zero))
            };
            k.clamp(1., m as f64)
        })
        .collect()
}

fn warp(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "warp";
    if a.iter().any(|v| is_text(e, v)) {
        return Err(format!("{name}: name-value arguments are not supported"));
    }
    // Trailing gray-level count or colormap.
    let (rest, levels, map) = match a.split_last() {
        Some((last, r)) if !r.is_empty() && last.dims().iter().product::<usize>() == 1 => {
            let n = finite_scalar(name, "n", last)?;
            if !(1. ..=4096.).contains(&n) || n.fract() != 0. {
                return Err(format!("{name}: n must be an integer in 1..4096"));
            }
            (r, Some(n as usize), None)
        }
        Some((last, r)) if !r.is_empty() && looks_like_map(last) => {
            (r, None, Some(colormap_rows(name, last)?))
        }
        _ => (a, None, None),
    };
    let (grid, image) = match rest {
        [i] => (None, i),
        [z, i] => (Some((None, z)), i),
        [x, y, z, i] => (Some((Some((x, y)), z)), i),
        _ => {
            return Err(format!(
                "{name}: use warp(I[,n]), warp(X,map), warp(RGB), warp(Z,...) or warp(X,Y,Z,...)"
            ));
        }
    };
    let img = basic::image(e, name, image)?;
    if img.h == 0 || img.w == 0 {
        return Err(format!("{name}: the image must not be empty"));
    }
    if img.c != 1 && img.c != 3 {
        return Err(format!("{name}: the image must be M-by-N or M-by-N-by-3"));
    }
    if img.c == 3 && (map.is_some() || levels.is_some()) {
        return Err(format!(
            "{name}: a truecolor image takes no map or gray levels"
        ));
    }
    let texture = if let Some(map) = map {
        let mut index = img.clone();
        index.data = index_rows(&img, map.len());
        index.kind = Kind::Double;
        Texture { index, map }
    } else if img.c == 3 {
        let rgb = basic::to_value(e, img.clone())?;
        let mut v =
            super::image_basic::rgb2ind::rgb2ind(e, &[rgb, scalar(256.), text("nodither")], 2)?;
        let map_value = v.pop().ok_or("warp: rgb2ind returned no map")?;
        let map = colormap_rows(name, &map_value)?;
        let x = basic::image(e, name, &v[0])?;
        let mut index = x.clone();
        index.data = index_rows(&x, map.len());
        index.kind = Kind::Double;
        Texture { index, map }
    } else {
        // Gray (n levels over the class range, default 64) or binary (2).
        let n = if img.kind == Kind::Logical {
            levels.unwrap_or(2)
        } else {
            levels.unwrap_or(64)
        };
        let [lo, hi] = class_range(img.kind);
        let mut index = img.clone();
        index.kind = Kind::Double;
        index.data = img
            .data
            .iter()
            .map(|&v| {
                let t = if v.is_nan() {
                    0.
                } else {
                    ((v - lo) / (hi - lo)).clamp(0., 1.)
                };
                ((t * n as f64).floor() + 1.).min(n as f64)
            })
            .collect();
        let map = (0..n)
            .map(|k| {
                let g = if n == 1 {
                    0.
                } else {
                    k as f64 / (n - 1) as f64
                };
                [g; 3]
            })
            .collect();
        Texture { index, map }
    };
    // Surface grid: Z (and X, Y) or the image's own size, flat.
    let (zh, zw, z) = match &grid {
        Some((_, z)) => {
            let dims = z.dims();
            if dims.len() != 2 {
                return Err(format!("{name}: Z must be a 2-D matrix"));
            }
            (dims[0], dims[1], Value::clone(z))
        }
        None => (img.h, img.w, matrix(img.h, img.w, vec![0.; img.h * img.w])?),
    };
    if zh < 2 || zw < 2 {
        return Err(format!(
            "{name}: the surface needs at least 2-by-2 vertices"
        ));
    }
    // Nearest texture sample at each vertex (the image stretches over the grid).
    let t = &texture.index;
    let sample = |i: usize, n: usize, m: usize| -> usize {
        if n == 1 {
            0
        } else {
            ((i as f64) * (m - 1) as f64 / (n - 1) as f64).round() as usize
        }
    };
    let mut c = Vec::with_capacity(zh * zw);
    for j in 0..zw {
        let sj = sample(j, zw, t.w);
        for i in 0..zh {
            c.push(t.data[sj * t.h + sample(i, zh, t.h)]);
        }
    }
    let c = matrix(zh, zw, c)?;
    let (xv, yv) = match grid {
        Some((Some((x, y)), _)) => (x.clone(), y.clone()),
        _ => (
            row(&(1..=zw).map(|v| v as f64).collect::<Vec<_>>())?,
            row(&(1..=zh).map(|v| v as f64).collect::<Vec<_>>())?,
        ),
    };
    let flat = grid.is_none();
    let h = e.call(
        "surf",
        vec![
            xv,
            yv,
            z,
            c,
            text("EdgeColor"),
            text("none"),
            text("FaceColor"),
            text("interp"),
        ],
        out,
    )?;
    let m = texture.map.len();
    let map_data: Vec<f64> = (0..3)
        .flat_map(|k| texture.map.iter().map(move |r| r[k]))
        .collect();
    e.call("colormap", vec![matrix(m, 3, map_data)?], out)?;
    e.call("clim", vec![row(&[1., m as f64 + 1.])?], out)?;
    if flat {
        e.call("view", vec![scalar(2.)], out)?;
    }
    e.call("axis", vec![text("ij")], out)?;
    Ok(h)
}

// ------------------------------------------------------------- subimage

/// subimage's truecolor conversion: the image as an RGB array in [0, 1]
/// (truecolor input is kept in its class).
fn truecolor(e: &Engine, name: &str, img: &Img, map: Option<&[[f64; 3]]>) -> Result<Img> {
    let n = img.h * img.w;
    if img.c == 3 {
        if map.is_some() {
            return Err(format!("{name}: an indexed image must be 2-D"));
        }
        return Ok(img.clone());
    }
    if img.c != 1 {
        return Err(format!("{name}: the image must be M-by-N or M-by-N-by-3"));
    }
    let mut data = vec![0.; 3 * n];
    match map {
        Some(map) => {
            for (p, k) in index_rows(img, map.len()).into_iter().enumerate() {
                basic::poll(e, p)?;
                let rgb = map[k as usize - 1];
                for c in 0..3 {
                    data[c * n + p] = rgb[c];
                }
            }
        }
        None => {
            for p in 0..n {
                basic::poll(e, p)?;
                let v = unit(img.kind, img.data[p]);
                let v = if v.is_nan() { 0. } else { v.clamp(0., 1.) };
                for c in 0..3 {
                    data[c * n + p] = v;
                }
            }
        }
    }
    Ok(Img {
        h: img.h,
        w: img.w,
        c: 3,
        kind: Kind::Double,
        data,
    })
}

fn subimage(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "subimage";
    if a.iter().any(|v| is_text(e, v)) {
        return Err(format!("{name}: name-value arguments are not supported"));
    }
    let (xy, rest) = if a.len() >= 3 {
        (Some((&a[0], &a[1])), &a[2..])
    } else {
        (None, a)
    };
    let (image, map) = match rest {
        [i] => (i, None),
        [x, m] => (x, Some(colormap_rows(name, m)?)),
        _ => {
            return Err(format!(
                "{name}: use subimage(I), subimage(X, map), subimage(RGB) or subimage(x, y, ...)"
            ));
        }
    };
    let img = basic::image(e, name, image)?;
    let rgb = truecolor(e, name, &img, map.as_deref())?;
    let rgb = basic::to_value(e, rgb)?;
    let mut args = Vec::with_capacity(3);
    if let Some((x, y)) = xy {
        args.push(x.clone());
        args.push(y.clone());
    }
    args.push(rgb);
    let h = e.call("image", args, out)?;
    e.call("axis", vec![text("image")], out)?;
    Ok(h)
}

// ------------------------------------------------------------- truesize

/// Smallest image side below which truesize keeps the figure size (as imshow).
const TINY: usize = 32;

fn truesize(e: &mut Engine, a: &[Value]) -> Result<()> {
    let name = "truesize";
    let (fig, size) = match a {
        [] => (None, None),
        [v] if v.dims().iter().product::<usize>() == 2 => (None, Some(v)),
        [f] => (Some(f), None),
        [f, s] => (Some(f), Some(s)),
        _ => {
            return Err(format!(
                "{name}: use truesize, truesize(fig), truesize([mrows ncols]) or truesize(fig, [mrows ncols])"
            ));
        }
    };
    let size = match size {
        Some(v) => match nums(name, "[mrows ncols]", v)?.as_slice() {
            [r, c] if r.is_finite() && c.is_finite() && *r >= 1. && *c >= 1. => Some((*r, *c)),
            _ => {
                return Err(format!(
                    "{name}: [mrows ncols] must be two finite values of at least 1"
                ));
            }
        },
        None => None,
    };
    let target = match fig {
        None => {
            if e.figure.is_none() {
                return Err(format!("{name}: no current figure"));
            }
            e.current_figure
        }
        Some(f) => match super::graphics_handles::handle(f) {
            Ok(h) if h.kind() == GraphicsKind::Figure => e.locate_graphics(h)?.figure,
            Ok(_) => return Err(format!("{name}: fig must be a figure handle")),
            Err(_) => {
                let n = finite_scalar(name, "fig", f)?;
                let id = n as u32;
                if n != f64::from(id)
                    || !(id == e.current_figure || e.other_figures.contains_key(&id))
                {
                    return Err(format!("{name}: fig must be an open figure"));
                }
                id
            }
        },
    };
    let old = e.current_figure;
    e.select_figure(target)?;
    let result = (|| {
        let figure = e.figure.as_mut().expect("selected figure");
        let (rows, cols) =
            match size {
                Some(s) => s,
                None => {
                    let img =
                        figure.axes.extras.images.last().ok_or_else(|| {
                            format!("{name}: the figure's current axes has no image")
                        })?;
                    (img.rows as f64, img.cols as f64)
                }
            };
        if rows.min(cols) < TINY as f64 {
            return Ok(());
        }
        let norm = figure
            .normalized_axes_positions()
            .into_iter()
            .find(|(p, _)| *p == figure.active_position())
            .map_or([0., 0., 1., 1.], |(_, r)| r);
        figure.position[2] = (cols / norm[2].max(1e-6)).max(1.);
        figure.position[3] = (rows / norm[3].max(1e-6)).max(1.);
        figure.validate()
    })();
    if old != target && old != 0 {
        e.select_figure(old)?;
    }
    result
}

// -------------------------------------------------------------- montage

fn kind_of(v: &Value) -> Option<Kind> {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Some(Kind::Double),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Some(Kind::Logical),
        Value::Container(Array::Typed(t)) => Some(Kind::Typed(t.class())),
        _ => None,
    }
}

/// Frames of a multiframe array: M-by-N-by-K and M-by-N-by-1-by-K are gray,
/// M-by-N-by-3-by-K is colour.
fn frames_of_array(e: &Engine, name: &str, v: &Value) -> Result<Vec<Img>> {
    let dims = v.dims().into_owned();
    let kind = kind_of(v).ok_or_else(|| format!("{name}: I must be a numeric or logical array"))?;
    if dims.len() > 4 {
        return Err(format!("{name}: I must have at most 4 dimensions"));
    }
    let (h, w) = (dims[0], dims[1]);
    let (c, k) = match dims.len() {
        2 => (1, 1),
        3 => (1, dims[2]),
        _ if dims[2] == 1 || dims[2] == 3 => (dims[2], dims[3]),
        _ => {
            return Err(format!(
                "{name}: a 4-D I must be M-by-N-by-1-by-K or M-by-N-by-3-by-K"
            ));
        }
    };
    if k > MAX_FRAMES {
        return Err(format!("{name}: at most {MAX_FRAMES} frames"));
    }
    let max = super::limits::memory_units(&e.limits);
    if h.saturating_mul(w).saturating_mul(c).saturating_mul(k) > max {
        return Err(super::limits::memory_error(
            &format!("{name}: the {h}-by-{w}-by-{c}-by-{k} image"),
            &e.limits,
        ));
    }
    let data = basic::numbers(v).ok_or_else(|| format!("{name}: I must be numeric"))?;
    let size = h * w * c;
    Ok((0..k)
        .map(|f| Img {
            h,
            w,
            c,
            kind,
            data: data[f * size..(f + 1) * size].to_vec(),
        })
        .collect())
}

fn frame_of(e: &mut Engine, name: &str, v: &Value, out: &mut Execution) -> Result<Img> {
    let v = match basic::text(e, v) {
        Some(file) => e.call("imread", vec![text(&file)], out)?,
        None => v.clone(),
    };
    let img = basic::image(e, name, &v)?;
    if img.c != 1 && img.c != 3 {
        return Err(format!("{name}: each image must be M-by-N or M-by-N-by-3"));
    }
    Ok(img)
}

struct MontageOptions {
    size: Option<[f64; 2]>,
    indices: Option<Vec<usize>>,
    display_range: Option<Value>,
    border: [usize; 2],
    background: [f64; 3],
    thumb: Option<[usize; 2]>,
    parent: Option<crate::GraphicsHandle>,
    thumb_method: String,
}

fn montage_options(e: &Engine, name: &str, nv: &[Value]) -> Result<MontageOptions> {
    let mut o = MontageOptions {
        size: None,
        indices: None,
        display_range: None,
        border: [0, 0],
        background: [0.; 3],
        thumb: None,
        parent: None,
        thumb_method: "bicubic".into(),
    };
    let positive_ints = |what: &str, v: &Value| -> Result<Vec<usize>> {
        nums(name, what, v)?
            .into_iter()
            .map(|x| {
                if x.is_finite() && x >= 0. && x.fract() == 0. && x <= 1e9 {
                    Ok(x as usize)
                } else {
                    Err(format!("{name}: {what} must hold nonnegative integers"))
                }
            })
            .collect()
    };
    for (key, v) in pairs(e, name, nv)? {
        match key.as_str() {
            "size" => match nums(name, "Size", v)?.as_slice() {
                [r, c]
                    if [r, c].iter().all(|x| {
                        x.is_nan() || x.is_infinite() || (**x >= 1. && x.fract() == 0.)
                    }) && !([r, c].iter().all(|x| !x.is_finite())) =>
                {
                    o.size = Some([*r, *c]);
                }
                [r, c] if !r.is_finite() && !c.is_finite() => o.size = None,
                _ => {
                    return Err(format!(
                        "{name}: Size must be [nrows ncols] of positive integers, NaN or Inf"
                    ));
                }
            },
            "indices" => {
                let idx = positive_ints("Indices", v)?;
                if idx.contains(&0) {
                    return Err(format!("{name}: Indices must be positive integers"));
                }
                o.indices = Some(idx);
            }
            "displayrange" => {
                let d = nums(name, "DisplayRange", v)?;
                match d.as_slice() {
                    [] => {}
                    [lo, hi] if lo.is_finite() && hi.is_finite() && lo < hi => {}
                    _ => {
                        return Err(format!(
                            "{name}: DisplayRange must be [] or [low high] with low < high"
                        ));
                    }
                }
                o.display_range = Some(v.clone());
            }
            "bordersize" => {
                o.border = match positive_ints("BorderSize", v)?.as_slice() {
                    [b] => [*b, *b],
                    [r, c] => [*r, *c],
                    _ => {
                        return Err(format!(
                            "{name}: BorderSize must be a nonnegative integer or a 1-by-2 vector"
                        ));
                    }
                };
                if o.border.iter().any(|&b| b > 10_000) {
                    return Err(format!("{name}: BorderSize is too large"));
                }
            }
            "backgroundcolor" => o.background = color(e, name, "BackgroundColor", v)?,
            "thumbnailsize" => {
                let t = positive_ints("ThumbnailSize", v)?;
                o.thumb = match t.as_slice() {
                    [] => None,
                    [h, w] if *h >= 1 && *w >= 1 => Some([*h, *w]),
                    _ => {
                        return Err(format!(
                            "{name}: ThumbnailSize must be [height width] of positive integers"
                        ));
                    }
                };
            }
            "parent" => {
                o.parent =
                    Some(axes_handle(v).ok_or_else(|| format!("{name}: Parent must be an axes"))?);
            }
            "interpolation" => {
                let t = basic::text(e, v).unwrap_or_default().to_ascii_lowercase();
                if !matches!(t.as_str(), "nearest" | "bilinear") {
                    return Err(format!(
                        "{name}: Interpolation must be 'nearest' or 'bilinear'"
                    ));
                }
            }
            "thumbnailinterpolation" => {
                let t = basic::text(e, v).unwrap_or_default().to_ascii_lowercase();
                if !matches!(
                    t.as_str(),
                    "nearest" | "bilinear" | "bicubic" | "lanczos2" | "lanczos3"
                ) {
                    return Err(format!(
                        "{name}: ThumbnailInterpolation must be 'nearest', 'bilinear', 'bicubic', 'lanczos2' or 'lanczos3'"
                    ));
                }
                o.thumb_method = t;
            }
            _ => {
                return Err(unknown(
                    name,
                    &key,
                    "Size, Indices, DisplayRange, BorderSize, BackgroundColor, ThumbnailSize, Parent, Interpolation, ThumbnailInterpolation",
                ));
            }
        }
    }
    Ok(o)
}

/// Grid [rows cols] for n thumbnails of h-by-w pixels.
fn montage_grid(n: usize, h: usize, w: usize, size: Option<[f64; 2]>) -> [usize; 2] {
    let n = n.max(1);
    match size {
        Some([r, c]) if r.is_finite() && c.is_finite() => [r as usize, c as usize],
        Some([r, _]) if r.is_finite() => {
            let r = r as usize;
            [r, n.div_ceil(r)]
        }
        Some([_, c]) => {
            let c = c as usize;
            [n.div_ceil(c), c]
        }
        None => {
            // About square: rows * h close to cols * w.
            let cols = ((n as f64 * h as f64 / w as f64).sqrt().ceil() as usize).clamp(1, n);
            let rows = n.div_ceil(cols);
            [rows, n.div_ceil(rows)]
        }
    }
}

fn resize(
    e: &mut Engine,
    img: Img,
    h: usize,
    w: usize,
    method: &str,
    out: &mut Execution,
) -> Result<Img> {
    if img.h == h && img.w == w {
        return Ok(img);
    }
    let v = basic::to_value(e, img)?;
    let r = e.call(
        "imresize",
        vec![v, row(&[h as f64, w as f64])?, text(method)],
        out,
    )?;
    basic::image(e, "montage", &r)
}

fn montage(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "montage";
    let first = &a[0];
    let (map, nv) = match a.get(1) {
        Some(m) if !is_text(e, m) => (Some(colormap_rows(name, m)?), &a[2..]),
        _ => (None, &a[1..]),
    };
    let o = montage_options(e, name, nv)?;
    // The image list.
    let mut frames = match first {
        Value::Container(Array::Cell(cell)) => {
            if cell.len() > MAX_FRAMES {
                return Err(format!("{name}: at most {MAX_FRAMES} images"));
            }
            let items: Vec<Value> = (0..cell.len())
                .map(|i| Ok(Value::from(cell.get_linear(i)?.as_ref().clone())))
                .collect::<Result<_>>()?;
            let mut f = Vec::with_capacity(items.len());
            for v in &items {
                e.check_cancel()?;
                f.push(frame_of(e, name, v, out)?);
            }
            f
        }
        Value::Container(Array::Str(s)) if s.len() != 1 => {
            let files: Vec<String> = s
                .data()
                .iter()
                .map(|x| {
                    x.as_deref()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("{name}: missing file name"))
                })
                .collect::<Result<_>>()?;
            if files.len() > MAX_FRAMES {
                return Err(format!("{name}: at most {MAX_FRAMES} images"));
            }
            let mut f = Vec::with_capacity(files.len());
            for file in &files {
                f.push(frame_of(e, name, &text(file), out)?);
            }
            f
        }
        v if is_text(e, v) => vec![frame_of(e, name, v, out)?],
        v => frames_of_array(e, name, v)?,
    };
    if let Some(idx) = &o.indices {
        if let Some(&bad) = idx.iter().find(|&&i| i > frames.len()) {
            return Err(format!(
                "{name}: index {bad} exceeds the {} images",
                frames.len()
            ));
        }
        frames = idx.iter().map(|&i| frames[i - 1].clone()).collect();
    }
    if frames.is_empty() {
        return Err(format!("{name}: no images to display"));
    }
    if frames.iter().any(|f| f.h == 0 || f.w == 0) {
        return Err(format!("{name}: images must not be empty"));
    }
    // Colormap: gray and binary images are indexed images.
    if let Some(map) = &map {
        for f in &mut frames {
            if f.c == 1 {
                *f = truecolor(e, name, f, Some(map))?;
            }
        }
    }
    let rgb = frames.iter().any(|f| f.c == 3) || o.background != [0.; 3];
    let same = frames.iter().all(|f| f.kind == frames[0].kind);
    let mut kind = if same { frames[0].kind } else { Kind::Double };
    if rgb && kind == Kind::Logical {
        kind = Kind::Double;
    }
    let [th, tw] = o.thumb.unwrap_or([frames[0].h, frames[0].w]);
    let [rows, cols] = montage_grid(frames.len(), th, tw, o.size);
    let [br, bc] = o.border;
    let (ch, cw) = (th + 2 * br, tw + 2 * bc);
    let (oh, ow, oc) = (
        rows.checked_mul(ch)
            .ok_or("montage: output size overflows")?,
        cols.checked_mul(cw)
            .ok_or("montage: output size overflows")?,
        if rgb { 3 } else { 1 },
    );
    basic::admit(name, oh, ow, oc)?;
    let plane = oh * ow;
    let mut data = vec![0.; plane * oc];
    for k in 0..oc {
        let fill = from_unit(kind, o.background[k]);
        data[k * plane..(k + 1) * plane].fill(fill);
    }
    for (i, f) in frames.into_iter().enumerate().take(rows * cols) {
        e.check_cancel()?;
        // Fit inside the thumbnail, aspect kept.
        let scale = (th as f64 / f.h as f64).min(tw as f64 / f.w as f64);
        let (nh, nw) = if f.h <= th && f.w <= tw && o.thumb.is_none() {
            (f.h, f.w)
        } else {
            (
                ((f.h as f64 * scale).round() as usize).clamp(1, th),
                ((f.w as f64 * scale).round() as usize).clamp(1, tw),
            )
        };
        let f = resize(e, f, nh, nw, &o.thumb_method, out)?;
        let (r0, c0) = (
            (i / cols) * ch + br + (th - f.h) / 2,
            (i % cols) * cw + bc + (tw - f.w) / 2,
        );
        let fp = f.h * f.w;
        for k in 0..oc {
            let src = if f.c == 3 { k } else { 0 };
            for col in 0..f.w {
                let dst = k * plane + (c0 + col) * oh + r0;
                let s = src * fp + col * f.h;
                for r in 0..f.h {
                    let v = f.data[s + r];
                    data[dst + r] = if f.kind == kind {
                        v
                    } else {
                        from_unit(kind, unit(f.kind, v))
                    };
                }
            }
        }
    }
    let b = basic::to_value(
        e,
        Img {
            h: oh,
            w: ow,
            c: oc,
            kind,
            data,
        },
    )?;
    let mut args = vec![b];
    if !rgb && let Some(r) = o.display_range {
        args.push(r);
    }
    match o.parent {
        Some(ax) => e.with_axes(&ax, |e| e.call("imshow", args, out)),
        None => e.call("imshow", args, out),
    }
}

// --------------------------------------------------------------- imblend

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Alpha,
    Guided,
    Poisson,
    PoissonMix,
    Min,
    Max,
    Average,
    Overlay,
}

const MODES: [(&str, Mode); 8] = [
    ("alpha", Mode::Alpha),
    ("guided", Mode::Guided),
    ("poisson", Mode::Poisson),
    ("poissonmixgradients", Mode::PoissonMix),
    ("min", Mode::Min),
    ("max", Mode::Max),
    ("average", Mode::Average),
    ("overlay", Mode::Overlay),
];

fn blend_image(e: &Engine, name: &str, what: &str, v: &Value) -> Result<Img> {
    let img = basic::image(e, name, v)?;
    let ok = matches!(
        img.kind,
        Kind::Double
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Int16
            )
    );
    if !ok {
        return Err(format!(
            "{name}: {what} must be single, double, int16, uint8 or uint16"
        ));
    }
    if img.c != 1 && img.c != 3 {
        return Err(format!(
            "{name}: {what} must be a 2-D grayscale or RGB image"
        ));
    }
    if img.h == 0 || img.w == 0 {
        return Err(format!("{name}: {what} must not be empty"));
    }
    Ok(img)
}

const GRAY: [f64; 3] = [0.298936021293775, 0.587043074451121, 0.114020904255103];

/// Unit-scale image with `c` channels (gray repeated, RGB through rgb2gray).
fn channels(img: &Img, c: usize) -> Img {
    let u = unit_img(img);
    if u.c == c {
        return u;
    }
    let n = u.h * u.w;
    let data = if c == 3 {
        (0..3).flat_map(|_| u.data.iter().copied()).collect()
    } else {
        (0..n)
            .map(|p| (0..3).map(|k| GRAY[k] * u.data[k * n + p]).sum())
            .collect()
    };
    Img { c, data, ..u }
}

fn imblend(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "imblend";
    if a.len() < 2 {
        return Err(format!("{name}: expected imblend(fg, bg[, mask], ...)"));
    }
    let fg = blend_image(e, name, "fg", &a[0])?;
    let bg = blend_image(e, name, "bg", &a[1])?;
    let (mask_value, nv) = match a.get(2) {
        Some(v) if !is_text(e, v) => (Some(v), &a[3..]),
        _ => (None, &a[2..]),
    };
    let mut mode = Mode::Alpha;
    let mut location = [1., 1.];
    let mut opacity = 0.7;
    let mut opacity_set = false;
    let mut filter = [3usize, 3];
    let mut filter_set = false;
    for (key, v) in pairs(e, name, nv)? {
        match key.as_str() {
            "mode" | "blendmode" => {
                let t = basic::text(e, v)
                    .ok_or_else(|| format!("{name}: Mode must be text"))?
                    .to_ascii_lowercase();
                mode = MODES
                    .iter()
                    .find(|(n, _)| *n == t)
                    .map(|(_, m)| *m)
                    .ok_or_else(|| {
                        format!(
                            "{name}: Mode must be \"Alpha\", \"Guided\", \"Poisson\", \"PoissonMixGradients\", \"Min\", \"Max\", \"Average\" or \"Overlay\""
                        )
                    })?;
            }
            "location" => match nums(name, "Location", v)?.as_slice() {
                [x, y] if x.is_finite() && y.is_finite() && x.abs() < 1e9 && y.abs() < 1e9 => {
                    location = [*x, *y]
                }
                _ => return Err(format!("{name}: Location must be a finite 1-by-2 vector")),
            },
            "foregroundopacity" | "opacity" => {
                let o = finite_scalar(name, "ForegroundOpacity", v)?;
                if !(o > 0. && o <= 1.) {
                    return Err(format!("{name}: ForegroundOpacity must be in (0, 1]"));
                }
                opacity = o;
                opacity_set = true;
            }
            "filtersize" => {
                filter = match nums(name, "FilterSize", v)?.as_slice() {
                    [r, c]
                        if [r, c]
                            .iter()
                            .all(|x| **x >= 1. && x.fract() == 0. && **x <= 1e4) =>
                    {
                        [*r as usize, *c as usize]
                    }
                    _ => {
                        return Err(format!(
                            "{name}: FilterSize must be a 2-element vector of positive integers"
                        ));
                    }
                };
                filter_set = true;
            }
            _ => {
                return Err(unknown(
                    name,
                    &key,
                    "Mode, Location, ForegroundOpacity, FilterSize",
                ));
            }
        }
    }
    if opacity_set && mode != Mode::Alpha {
        return Err(format!(
            "{name}: ForegroundOpacity applies only with Mode \"Alpha\""
        ));
    }
    if filter_set && mode != Mode::Guided {
        return Err(format!(
            "{name}: FilterSize applies only with Mode \"Guided\""
        ));
    }
    // Mask on the foreground grid.
    let mask: Vec<bool> = match mask_value {
        None => vec![true; fg.h * fg.w],
        Some(v) => {
            let dims = v.dims();
            let d = basic::numbers(v)
                .ok_or_else(|| format!("{name}: mask must be numeric or logical"))?;
            if d.len() == 1 {
                vec![d[0] != 0. && !d[0].is_nan(); fg.h * fg.w]
            } else if dims.len() == 2 && dims[0] == fg.h && dims[1] == fg.w {
                d.iter().map(|&x| x != 0. && !x.is_nan()).collect()
            } else {
                return Err(format!("{name}: mask must be the size of the foreground"));
            }
        }
    };
    let c = bg.c;
    let f = channels(&fg, c);
    let b = unit_img(&bg);
    let (h, w) = (b.h, b.w);
    let plane = h * w;
    // Foreground sample at background pixel (r, col): fg's top-left pixel
    // sits at Location [x y]; fractional offsets interpolate bilinearly.
    let (oy, ox) = (location[1] - 1., location[0] - 1.);
    let integral = oy.fract() == 0. && ox.fract() == 0.;
    let fh = f.h as f64;
    let fw = f.w as f64;
    // fv[p], mv[p] for every background pixel: foreground value (per channel) and mask.
    let mut inside = vec![false; plane];
    let mut fv = vec![0.; plane * c];
    let mut mv = vec![false; plane];
    for col in 0..w {
        basic::poll_column(e, col, h)?;
        for r in 0..h {
            let (fr, fc) = (r as f64 - oy, col as f64 - ox);
            if fr <= -1. || fc <= -1. || fr >= fh || fc >= fw {
                continue;
            }
            let p = col * h + r;
            if integral {
                if fr < 0. || fc < 0. {
                    continue;
                }
                let q = fc as usize * f.h + fr as usize;
                inside[p] = true;
                mv[p] = mask[q];
                for k in 0..c {
                    fv[k * plane + p] = f.data[k * f.h * f.w + q];
                }
            } else {
                // Bilinear over the foreground grid (clamped at its edges);
                // the mask takes the nearest foreground pixel.
                if fr < -0.5 || fc < -0.5 || fr > fh - 0.5 || fc > fw - 0.5 {
                    continue;
                }
                let nr = (fr.round().max(0.) as usize).min(f.h - 1);
                let nc = (fc.round().max(0.) as usize).min(f.w - 1);
                inside[p] = true;
                mv[p] = mask[nc * f.h + nr];
                let r0 = fr.floor().clamp(0., fh - 1.) as usize;
                let c0 = fc.floor().clamp(0., fw - 1.) as usize;
                let r1 = (r0 + 1).min(f.h - 1);
                let c1 = (c0 + 1).min(f.w - 1);
                let tr = (fr - r0 as f64).clamp(0., 1.);
                let tc = (fc - c0 as f64).clamp(0., 1.);
                for k in 0..c {
                    let base = k * f.h * f.w;
                    let at = |rr: usize, cc: usize| f.data[base + cc * f.h + rr];
                    fv[k * plane + p] = (1. - tr) * ((1. - tc) * at(r0, c0) + tc * at(r0, c1))
                        + tr * ((1. - tc) * at(r1, c0) + tc * at(r1, c1));
                }
            }
        }
    }
    let mut res = b.data.clone();
    match mode {
        Mode::Alpha | Mode::Min | Mode::Max | Mode::Average | Mode::Overlay => {
            for p in 0..plane {
                basic::poll(e, p)?;
                if !(inside[p] && mv[p]) {
                    continue;
                }
                for k in 0..c {
                    let (fx, bx) = (fv[k * plane + p], b.data[k * plane + p]);
                    res[k * plane + p] = match mode {
                        Mode::Alpha => opacity * fx + (1. - opacity) * bx,
                        Mode::Min => fx.min(bx),
                        Mode::Max => fx.max(bx),
                        Mode::Average => (fx + bx) / 2.,
                        _ => {
                            if bx < 0.5 {
                                2. * fx * bx
                            } else {
                                1. - 2. * (1. - fx) * (1. - bx)
                            }
                        }
                    };
                }
            }
        }
        Mode::Guided => {
            // Soft mask: the binary mask (on the background grid) smoothed by
            // imguidedfilter with the foreground (gray) as guide.
            let guide: Vec<f64> = (0..plane)
                .map(|p| {
                    if c == 3 {
                        (0..3).map(|k| GRAY[k] * fv[k * plane + p]).sum()
                    } else {
                        fv[p]
                    }
                })
                .collect();
            let m: Vec<f64> = (0..plane)
                .map(|p| f64::from(u8::from(inside[p] && mv[p])))
                .collect();
            let soft = e.call(
                "imguidedfilter",
                vec![
                    matrix(h, w, m)?,
                    matrix(h, w, guide)?,
                    text("NeighborhoodSize"),
                    row(&[filter[0] as f64, filter[1] as f64])?,
                ],
                out,
            )?;
            let soft = basic::numbers(&soft).ok_or("imblend: guided filter failed")?;
            for p in 0..plane {
                if !inside[p] {
                    continue;
                }
                let s = soft[p].clamp(0., 1.);
                for k in 0..c {
                    let i = k * plane + p;
                    res[i] = s * fv[i] + (1. - s) * b.data[i];
                }
            }
        }
        Mode::Poisson | Mode::PoissonMix => {
            let omega: Vec<bool> = (0..plane).map(|p| inside[p] && mv[p]).collect();
            for k in 0..c {
                let u = poisson(
                    e,
                    h,
                    w,
                    &omega,
                    &inside,
                    &fv[k * plane..(k + 1) * plane],
                    &b.data[k * plane..(k + 1) * plane],
                    mode == Mode::PoissonMix,
                )?;
                res[k * plane..(k + 1) * plane].copy_from_slice(&u);
            }
        }
    }
    let kind = bg.kind;
    for v in &mut res {
        *v = from_unit(kind, *v);
    }
    basic::to_value(
        e,
        Img {
            h,
            w,
            c,
            kind,
            data: res,
        },
    )
}

/// Seamless cloning (Perez, Gangnet & Blake 2003): inside Omega solve
/// sum_q (u_p - u_q) = sum_q v_pq over the 4-neighbours q in the image, with
/// u_q = b_q for q outside Omega. v_pq = f_p - f_q where both pixels have
/// foreground (else b_p - b_q); the mixed variant keeps the larger of the
/// foreground and background differences. Conjugate gradients, SPD system.
#[allow(clippy::too_many_arguments)]
fn poisson(
    e: &Engine,
    h: usize,
    w: usize,
    omega: &[bool],
    has_fg: &[bool],
    f: &[f64],
    b: &[f64],
    mix: bool,
) -> Result<Vec<f64>> {
    let plane = h * w;
    let mut id = vec![usize::MAX; plane];
    let mut pix = Vec::new();
    for p in 0..plane {
        if omega[p] {
            id[p] = pix.len();
            pix.push(p);
        }
    }
    let n = pix.len();
    let mut out = b.to_vec();
    if n == 0 {
        return Ok(out);
    }
    let neighbours = |p: usize| {
        let (r, c) = (p % h, p / h);
        let mut q = [usize::MAX; 4];
        if r > 0 {
            q[0] = p - 1;
        }
        if r + 1 < h {
            q[1] = p + 1;
        }
        if c > 0 {
            q[2] = p - h;
        }
        if c + 1 < w {
            q[3] = p + h;
        }
        q
    };
    let mut rhs = vec![0.; n];
    let mut degree = vec![0.; n];
    for (i, &p) in pix.iter().enumerate() {
        for q in neighbours(p).into_iter().filter(|&q| q != usize::MAX) {
            degree[i] += 1.;
            let fd = if has_fg[q] { f[p] - f[q] } else { b[p] - b[q] };
            let bd = b[p] - b[q];
            rhs[i] += if mix && bd.abs() > fd.abs() { bd } else { fd };
            if !omega[q] {
                rhs[i] += b[q];
            }
        }
    }
    let apply = |x: &[f64], y: &mut [f64]| {
        for (i, &p) in pix.iter().enumerate() {
            let mut s = degree[i] * x[i];
            for q in neighbours(p).into_iter().filter(|&q| q != usize::MAX) {
                if id[q] != usize::MAX {
                    s -= x[id[q]];
                }
            }
            y[i] = s;
        }
    };
    // Start from the foreground values.
    let mut x: Vec<f64> = pix.iter().map(|&p| f[p]).collect();
    let mut ax = vec![0.; n];
    apply(&x, &mut ax);
    let mut r: Vec<f64> = (0..n).map(|i| rhs[i] - ax[i]).collect();
    let mut d = r.clone();
    let mut rr: f64 = r.iter().map(|v| v * v).sum();
    let norm = rhs.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-300);
    let mut ad = vec![0.; n];
    for _ in 0..MAX_CG_ITERATIONS {
        e.check_cancel()?;
        if rr.sqrt() <= 1e-12 * norm {
            break;
        }
        apply(&d, &mut ad);
        let alpha = rr / d.iter().zip(&ad).map(|(a, b)| a * b).sum::<f64>();
        for i in 0..n {
            x[i] += alpha * d[i];
            r[i] -= alpha * ad[i];
        }
        let next: f64 = r.iter().map(|v| v * v).sum();
        let beta = next / rr;
        rr = next;
        for i in 0..n {
            d[i] = r[i] + beta * d[i];
        }
    }
    for (i, &p) in pix.iter().enumerate() {
        out[p] = x[i];
    }
    Ok(out)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_overlays` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_overlays, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_overlays::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_overlays::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
