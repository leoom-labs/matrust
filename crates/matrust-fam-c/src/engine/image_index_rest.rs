//! Indexed-image conversions and montages: gray2ind, grayslice, ind2gray, imtile.
//!
//! Behaviour follows the public function pages. Numeric checks for the
//! conversions are in tool/refs/image/image_index_rest.py (NumPy). imtile's
//! layout is the page's grid, border, and thumbnail rules; there is no NumPy
//! equivalent. No MathWorks or Octave source.
//!
//! Choices the pages leave open are stated in the task notes: thresholds are
//! sorted ascending, a 3-D array is a stack of planes, and thumbnail aspect
//! bars are numeric zeros while BorderSize uses BackgroundColor.
use super::files_more::FilesMoreExt;
use super::image_basic::geometry::imresize_outputs;
use super::image_basic::{self as basic, Kind};
use super::image_color::{self as color};
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, NumericClass, Result};

const MAX_LEVELS: usize = 1_048_576;
const MAX_GRAY_COLORS: usize = 65_536;
const MAX_FRAMES: usize = 1_048_576;
const NTSC_Y: [f64; 3] = [0.299, 0.587, 0.114];

pub fn handles(name: &str) -> bool {
    matches!(name, "gray2ind" | "grayslice" | "ind2gray" | "imtile")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = if name == "gray2ind" { 2 } else { 1 };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    let mut values = match name {
        "gray2ind" => gray2ind(e, args)?,
        "grayslice" => vec![grayslice(e, args)?],
        "ind2gray" => vec![ind2gray(e, args)?],
        "imtile" => vec![imtile(e, args, out)?],
        _ => unreachable!(),
    };
    e.check_cancel()?;
    values.truncate(count.max(1));
    Ok(values)
}

struct Nd {
    dims: Vec<usize>,
    data: Vec<f64>,
    kind: Kind,
}

fn class_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Double => "double",
        Kind::Logical => "logical",
        Kind::Typed(c) => c.name(),
    }
}

fn is_float(kind: Kind) -> bool {
    matches!(kind, Kind::Double | Kind::Typed(NumericClass::Single))
}

fn image_nd(e: &Engine, name: &str, v: &Value) -> Result<Nd> {
    if matches!(v, Value::Complex(_) | Value::Container(Array::Complex(_))) {
        return Err(format!("{name}: complex images are not supported"));
    }
    let data =
        basic::numbers(v).ok_or_else(|| format!("{name}: expected a numeric or logical image"))?;
    let dims = v.dims().into_owned();
    let n = dims
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .ok_or_else(|| format!("{name}: dimension overflow"))?;
    if data.len() != n {
        return Err(format!("{name}: image data does not match its size"));
    }
    color::bounded(e, name, n, 1)?;
    Ok(Nd {
        dims,
        data,
        kind: color::kind(v),
    })
}

fn gray_family(kind: Kind, logical: bool) -> bool {
    matches!(
        kind,
        Kind::Double
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Int16
                    | NumericClass::Uint8
                    | NumericClass::Uint16
            )
    ) || (logical && kind == Kind::Logical)
}

fn require_gray(name: &str, kind: Kind, logical: bool) -> Result<()> {
    if gray_family(kind, logical) {
        Ok(())
    } else {
        Err(format!(
            "{name}: unsupported image class {}",
            class_name(kind)
        ))
    }
}

fn positive_int(name: &str, what: &str, v: f64, max: usize) -> Result<usize> {
    if v.is_finite() && v >= 1.0 && v.fract() == 0.0 && v <= max as f64 {
        Ok(v as usize)
    } else {
        Err(format!(
            "{name}: {what} must be a positive integer up to {max}"
        ))
    }
}

fn gray_map(colors: usize) -> Result<Value> {
    let mut data = vec![0.0; colors * 3];
    let denom = colors.saturating_sub(1) as f64;
    for i in 0..colors {
        let g = if colors <= 1 { 0.0 } else { i as f64 / denom };
        data[i] = g;
        data[colors + i] = g;
        data[2 * colors + i] = g;
    }
    Ok(Value::Matrix(Matrix::from_column_vec(colors, 3, data)?))
}

fn gray2ind(e: &Engine, args: &[Value]) -> Result<Vec<Value>> {
    color::arity("gray2ind", args, 1, 2)?;
    let mut image = image_nd(e, "gray2ind", &args[0])?;
    require_gray("gray2ind", image.kind, true)?;
    let colors = if args.len() == 2 {
        let n = color::nums("gray2ind", &args[1])?;
        if n.len() != 1 {
            return Err("gray2ind: c must be a positive integer up to 65536".into());
        }
        positive_int("gray2ind", "c", n[0], MAX_GRAY_COLORS)?
    } else if image.kind == Kind::Logical {
        2
    } else {
        64
    };
    let scale = (colors - 1) as f64;
    for (i, v) in image.data.iter_mut().enumerate() {
        basic::poll(e, i)?;
        *v = color::unit(image.kind, *v) * scale;
    }
    let out_kind = if colors <= 256 {
        Kind::Typed(NumericClass::Uint8)
    } else {
        Kind::Typed(NumericClass::Uint16)
    };
    // No clamp to c-1: from_reals saturates to the output integer range.
    let indexed = color::store(e, &image.dims, image.data, out_kind)?;
    Ok(vec![indexed, gray_map(colors)?])
}

fn is_vector(dims: &[usize]) -> bool {
    dims.iter().filter(|&&d| d > 1).count() <= 1
}

enum SliceSpec {
    Levels(usize),
    Thresholds(Vec<f64>),
}

fn slice_spec(v: &Value) -> Result<SliceSpec> {
    let dims = v.dims();
    let n = dims.iter().product::<usize>();
    if n == 0 || !is_vector(&dims) {
        return Err("grayslice: N or thresholds must be a nonempty vector".into());
    }
    let data = color::nums("grayslice", v)?;
    if data.len() == 1 {
        return Ok(SliceSpec::Levels(positive_int(
            "grayslice",
            "N",
            data[0],
            MAX_LEVELS,
        )?));
    }
    if data.iter().any(|x| !x.is_finite()) {
        return Err("grayslice: thresholds must be finite".into());
    }
    Ok(SliceSpec::Thresholds(data))
}

fn max_intensity(kind: Kind) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => 255.0,
        Kind::Typed(NumericClass::Uint16 | NumericClass::Int16) => 65535.0,
        _ => 1.0,
    }
}

/// 0-based bin for `grayslice(I, N)`. The last edge is closed.
fn bin_levels(v: f64, hi: f64, n: usize) -> usize {
    if !v.is_finite() {
        return if v.is_sign_positive() { n - 1 } else { 0 };
    }
    let scaled = v / hi * n as f64;
    if !scaled.is_finite() {
        return if scaled.is_sign_positive() { n - 1 } else { 0 };
    }
    let bin = scaled.floor();
    if bin <= 0.0 {
        0
    } else if bin >= n as f64 {
        n - 1
    } else {
        bin as usize
    }
}

fn grayslice(e: &Engine, args: &[Value]) -> Result<Value> {
    color::arity("grayslice", args, 1, 2)?;
    let image = image_nd(e, "grayslice", &args[0])?;
    require_gray("grayslice", image.kind, false)?;
    let spec = if args.len() == 2 {
        slice_spec(&args[1])?
    } else {
        SliceSpec::Levels(10)
    };
    let (n_thresh, bins) = match spec {
        SliceSpec::Levels(n) => {
            let hi = max_intensity(image.kind);
            let mut bins = Vec::with_capacity(image.data.len());
            for (i, &v) in image.data.iter().enumerate() {
                basic::poll(e, i)?;
                let v = if image.kind == Kind::Typed(NumericClass::Int16) {
                    v + 32768.0
                } else {
                    v
                };
                bins.push(bin_levels(v, hi, n) as f64);
            }
            (n.saturating_sub(1), bins)
        }
        SliceSpec::Thresholds(mut t) => {
            // The page calls this a set of thresholds. Order is not defined.
            t.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut bins = Vec::with_capacity(image.data.len());
            for (i, &v) in image.data.iter().enumerate() {
                basic::poll(e, i)?;
                let v = if image.kind == Kind::Typed(NumericClass::Int16) {
                    v + 32768.0
                } else {
                    v
                };
                let bin = if v.is_nan() {
                    0
                } else {
                    t.partition_point(|&level| level <= v)
                };
                bins.push(bin as f64);
            }
            (t.len(), bins)
        }
    };
    // Fewer than 256 thresholds: uint8, 0-based. Otherwise double, 1-based.
    let wide = n_thresh >= 256;
    let data = if wide {
        bins.into_iter().map(|b| b + 1.0).collect()
    } else {
        bins
    };
    let kind = if wide {
        Kind::Double
    } else {
        Kind::Typed(NumericClass::Uint8)
    };
    color::store(e, &image.dims, data, kind)
}

fn colormap(name: &str, v: &Value) -> Result<(usize, Vec<f64>)> {
    let dims = v.dims();
    if dims.len() != 2 || dims[1] != 3 || dims[0] == 0 {
        return Err(format!("{name}: colormap must be a c-by-3 numeric array"));
    }
    let data = color::nums(name, v)?;
    let colors = dims[0];
    if data.len() != colors * 3 {
        return Err(format!("{name}: colormap must be a c-by-3 numeric array"));
    }
    if data
        .iter()
        .any(|x| !x.is_finite() || !(0.0..=1.0).contains(x))
    {
        return Err(format!("{name}: colormap values must be in [0, 1]"));
    }
    Ok((colors, data))
}

fn index_row(name: &str, v: f64, kind: Kind, colors: usize) -> Result<usize> {
    if !v.is_finite() || v.fract() != 0.0 {
        return Err(format!("{name}: index must be an integer"));
    }
    let row = if is_float(kind) { v - 1.0 } else { v };
    if row < 0.0 || row >= colors as f64 {
        return Err(format!("{name}: index {v} is outside the colormap"));
    }
    Ok(row as usize)
}

fn luminance(map: &[f64], colors: usize, row: usize) -> f64 {
    NTSC_Y[0] * map[row] + NTSC_Y[1] * map[colors + row] + NTSC_Y[2] * map[2 * colors + row]
}

fn ind2gray(e: &Engine, args: &[Value]) -> Result<Value> {
    color::arity("ind2gray", args, 2, 2)?;
    let image = image_nd(e, "ind2gray", &args[0])?;
    if !matches!(
        image.kind,
        Kind::Double
            | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err(format!(
            "ind2gray: unsupported image class {}",
            class_name(image.kind)
        ));
    }
    let (colors, map) = colormap("ind2gray", &args[1])?;
    let scale = match image.kind {
        Kind::Typed(NumericClass::Uint8) => 255.0,
        Kind::Typed(NumericClass::Uint16) => 65535.0,
        _ => 1.0,
    };
    let mut data = Vec::with_capacity(image.data.len());
    for (i, &v) in image.data.iter().enumerate() {
        basic::poll(e, i)?;
        let row = index_row("ind2gray", v, image.kind, colors)?;
        data.push(luminance(&map, colors, row) * scale);
    }
    color::store(e, &image.dims, data, image.kind)
}

#[derive(Clone)]
struct Frame {
    h: usize,
    w: usize,
    c: usize,
    kind: Kind,
    data: Vec<f64>,
    empty: bool,
}

fn empty_frame() -> Frame {
    Frame {
        h: 0,
        w: 0,
        c: 1,
        kind: Kind::Double,
        data: Vec::new(),
        empty: true,
    }
}

fn admit_frame_meta(e: &Engine, name: &str, count: usize) -> Result<()> {
    let budget = super::limits::memory_bytes(&e.limits);
    if count
        .checked_mul(size_of::<Frame>())
        .is_none_or(|bytes| bytes > budget)
    {
        return Err(super::limits::memory_error(name, &e.limits));
    }
    Ok(())
}

fn split_frames(
    e: &Engine,
    name: &str,
    nd: &Nd,
    channels: usize,
    count: usize,
) -> Result<Vec<Frame>> {
    if count > MAX_FRAMES {
        return Err(format!("{name}: at most {MAX_FRAMES} frames are supported"));
    }
    admit_frame_meta(e, name, count)?;
    let stride = nd.dims[0] * nd.dims[1] * channels;
    let mut frames = Vec::with_capacity(count);
    for i in 0..count {
        basic::poll(e, i)?;
        frames.push(Frame {
            h: nd.dims[0],
            w: nd.dims[1],
            c: channels,
            kind: nd.kind,
            data: nd.data[i * stride..(i + 1) * stride].to_vec(),
            empty: false,
        });
    }
    Ok(frames)
}

/// `file_rgb` makes an M-by-N-by-3 array one truecolor image. A raw 3-D array
/// is always a stack of grayscale planes, including three planes.
fn frames_of_array(e: &Engine, name: &str, nd: &Nd, file_rgb: bool) -> Result<Vec<Frame>> {
    let dims = &nd.dims;
    if dims.len() > 4 {
        return Err(format!(
            "{name}: expected a 2-D, 3-D, or 4-D image, not {}-D",
            dims.len()
        ));
    }
    if dims.contains(&0) {
        return Err(format!("{name}: image is empty"));
    }
    match dims.len() {
        2 => split_frames(e, name, nd, 1, 1),
        3 if file_rgb && dims[2] == 3 => split_frames(e, name, nd, 3, 1),
        3 => split_frames(e, name, nd, 1, dims[2]),
        _ => {
            let channels = dims[2];
            if channels != 1 && channels != 3 {
                return Err(format!(
                    "{name}: the third dimension of a 4-D image must be 1 or 3"
                ));
            }
            split_frames(e, name, nd, channels, dims[3])
        }
    }
}

fn one_cell_image(e: &Engine, name: &str, v: &Value) -> Result<Frame> {
    if v.dims().contains(&0) {
        if basic::numbers(v).is_some() {
            return Ok(empty_frame());
        }
        return Err(format!(
            "{name}: each image must be an M-by-N or M-by-N-by-3 numeric or logical array"
        ));
    }
    if basic::numbers(v).is_none() {
        return Err(format!(
            "{name}: each image must be an M-by-N or M-by-N-by-3 numeric or logical array"
        ));
    }
    let nd = image_nd(e, name, v)?;
    let frames = frames_of_array(e, name, &nd, true)?;
    if frames.len() != 1 {
        return Err(format!(
            "{name}: each image must be an M-by-N or M-by-N-by-3 numeric or logical array"
        ));
    }
    Ok(frames.into_iter().next().unwrap_or_else(empty_frame))
}

fn load_frames(e: &mut Engine, name: &str, v: &Value, out: &mut Execution) -> Result<Vec<Frame>> {
    if let Some(files) = basic::text_list(e, v) {
        if files.is_empty() {
            return Err(format!("{name}: image is empty"));
        }
        if files.len() > MAX_FRAMES {
            return Err(format!("{name}: at most {MAX_FRAMES} frames are supported"));
        }
        let mut frames = Vec::new();
        let mut total = 0usize;
        for file in files {
            let loaded = e
                .fl2_call("imread", &[Value::Text(file.clone())], out)
                .map_err(|err| format!("{name}: cannot read '{file}': {err}"))?
                .ok_or_else(|| format!("{name}: cannot read '{file}'"))?;
            if loaded.dims().contains(&0) {
                frames.push(empty_frame());
                continue;
            }
            let nd = image_nd(e, name, &loaded)?;
            let added = frames_of_array(e, name, &nd, true)?;
            if frames.len() + added.len() > MAX_FRAMES {
                return Err(format!("{name}: at most {MAX_FRAMES} frames are supported"));
            }
            admit_frame_meta(e, name, frames.len() + added.len())?;
            total = added
                .iter()
                .try_fold(total, |sum, frame: &Frame| {
                    sum.checked_add(frame.data.len())
                })
                .ok_or("imtile: workspace size overflows")?;
            color::bounded(e, name, total, 2)?;
            frames.extend(added);
        }
        return Ok(frames);
    }
    if let Value::Container(Array::Cell(cell)) = v {
        if cell.is_empty() {
            return Err(format!("{name}: image is empty"));
        }
        if cell.len() > MAX_FRAMES {
            return Err(format!("{name}: at most {MAX_FRAMES} frames are supported"));
        }
        admit_frame_meta(e, name, cell.len())?;
        let mut frames = Vec::with_capacity(cell.len());
        let mut total = 0usize;
        for i in 0..cell.len() {
            basic::poll(e, i)?;
            let item = Value::from(cell.get_linear(i)?.as_ref().clone());
            let frame = one_cell_image(e, name, &item)?;
            total = total
                .checked_add(frame.data.len())
                .ok_or("imtile: workspace size overflows")?;
            color::bounded(e, name, total, 2)?;
            frames.push(frame);
        }
        return Ok(frames);
    }
    let nd = image_nd(e, name, v)?;
    frames_of_array(e, name, &nd, false)
}

fn colormap_shape(v: &Value) -> bool {
    let dims = v.dims();
    dims.len() == 2 && dims[1] == 3 && dims[0] >= 1 && basic::numbers(v).is_some()
}

fn clip_index(v: f64, zero_based: bool, colors: usize) -> usize {
    if colors == 0 || v.is_nan() {
        return 0;
    }
    let max = (colors - 1) as f64;
    let shifted = if zero_based { v } else { v - 1.0 };
    if !shifted.is_finite() {
        return if shifted.is_sign_positive() {
            colors - 1
        } else {
            0
        };
    }
    shifted.floor().clamp(0.0, max) as usize
}

fn paint_map(frame: &Frame, map: &[f64], colors: usize) -> Frame {
    if frame.empty {
        return Frame {
            c: 3,
            kind: Kind::Double,
            ..frame.clone()
        };
    }
    if frame.c == 3 {
        return as_double(frame);
    }
    let n = frame.h * frame.w;
    let mut data = vec![0.0; n * 3];
    let zero_based = !is_float(frame.kind);
    for i in 0..n {
        let row = clip_index(frame.data[i], zero_based, colors);
        data[i] = map[row];
        data[n + i] = map[colors + row];
        data[2 * n + i] = map[2 * colors + row];
    }
    Frame {
        h: frame.h,
        w: frame.w,
        c: 3,
        kind: Kind::Double,
        data,
        empty: false,
    }
}

fn as_double(frame: &Frame) -> Frame {
    if frame.empty || frame.kind == Kind::Double {
        return Frame {
            kind: Kind::Double,
            ..frame.clone()
        };
    }
    Frame {
        h: frame.h,
        w: frame.w,
        c: frame.c,
        kind: Kind::Double,
        data: frame
            .data
            .iter()
            .map(|&v| color::unit(frame.kind, v))
            .collect(),
        empty: false,
    }
}

fn replicate(frame: &Frame) -> Frame {
    if frame.empty || frame.c == 3 {
        return Frame {
            c: if frame.empty { frame.c } else { 3 },
            ..frame.clone()
        };
    }
    let mut data = Vec::with_capacity(frame.data.len() * 3);
    data.extend_from_slice(&frame.data);
    data.extend_from_slice(&frame.data);
    data.extend_from_slice(&frame.data);
    Frame {
        h: frame.h,
        w: frame.w,
        c: 3,
        kind: frame.kind,
        data,
        empty: false,
    }
}

fn frame_indexes(v: &Value, nframes: usize) -> Result<Vec<usize>> {
    if nframes == 0 {
        return Err("imtile: image is empty".into());
    }
    if color::kind(v) == Kind::Logical {
        let mask = basic::numbers(v).ok_or("imtile: Frames must be numeric or logical")?;
        if mask.len() != nframes {
            return Err(format!(
                "imtile: logical Frames must have one entry per frame ({nframes})"
            ));
        }
        let picked: Vec<_> = mask
            .iter()
            .enumerate()
            .filter(|&(_, &on)| on != 0.0)
            .map(|(i, _)| i)
            .collect();
        if picked.is_empty() {
            return Err("imtile: Frames selects no images".into());
        }
        return Ok(picked);
    }
    let data = color::nums("imtile", v)?;
    if data.is_empty() {
        return Err("imtile: Frames selects no images".into());
    }
    let mut picked = Vec::with_capacity(data.len());
    for &x in &data {
        if !x.is_finite() || x.fract() != 0.0 || x < 1.0 || x > nframes as f64 {
            return Err(format!("imtile: Frames index {x} is outside 1:{nframes}"));
        }
        picked.push(x as usize - 1);
    }
    Ok(picked)
}

fn finite_positive(v: f64) -> bool {
    v.is_finite() && v >= 1.0 && v.fract() == 0.0 && v <= 1.0e9
}

fn auto_dim(v: f64) -> bool {
    v.is_nan() || v.is_infinite()
}

fn grid_size(spec: Option<(f64, f64)>, n: usize) -> Result<(usize, usize)> {
    let (rows, cols) = spec.unwrap_or((f64::NAN, f64::NAN));
    let parse = |v: f64| -> Result<Option<usize>> {
        if auto_dim(v) {
            return Ok(None);
        }
        if !finite_positive(v) {
            return Err("imtile: GridSize must be positive integers, NaN, or Inf".into());
        }
        Ok(Some(v as usize))
    };
    let rows = parse(rows)?;
    let cols = parse(cols)?;
    let (rows, cols) = match (rows, cols) {
        (None, None) => {
            // Near-square and slightly wider: columns are ceil(sqrt(n)).
            let cols = (n as f64).sqrt().ceil().max(1.0);
            if !cols.is_finite() || cols > 1.0e9 {
                return Err("imtile: too many frames for a grid".into());
            }
            let cols = cols as usize;
            let rows = n.div_ceil(cols);
            (rows, cols)
        }
        (None, Some(cols)) => (n.div_ceil(cols), cols),
        (Some(rows), None) => (rows, n.div_ceil(rows)),
        (Some(rows), Some(cols)) => (rows, cols),
    };
    Ok((rows.max(1), cols.max(1)))
}

fn thumbnail(spec: Option<&[f64]>, h: usize, w: usize) -> Result<(usize, usize)> {
    let Some(v) = spec else {
        return Ok((h, w));
    };
    if v.is_empty() {
        return Ok((h, w));
    }
    if v.len() != 2 {
        return Err("imtile: ThumbnailSize must be [] or a [rows cols] vector".into());
    }
    let ok = |x: f64| auto_dim(x) || finite_positive(x);
    if !ok(v[0]) || !ok(v[1]) {
        return Err("imtile: ThumbnailSize must be positive integers, NaN, or Inf".into());
    }
    if auto_dim(v[0]) && auto_dim(v[1]) {
        return Ok((h, w));
    }
    let (rows, cols) = if auto_dim(v[0]) {
        let rows = (v[1] * h as f64 / w as f64).round().max(1.0);
        (rows, v[1])
    } else if auto_dim(v[1]) {
        let cols = (v[0] * w as f64 / h as f64).round().max(1.0);
        (v[0], cols)
    } else {
        (v[0], v[1])
    };
    if !rows.is_finite() || !cols.is_finite() || rows > 1.0e9 || cols > 1.0e9 {
        return Err("imtile: ThumbnailSize is too large".into());
    }
    Ok((rows as usize, cols as usize))
}

fn border_size(v: &Value) -> Result<(usize, usize)> {
    let n = color::nums("imtile", v)?;
    let ok = |x: f64| x.is_finite() && x >= 0.0 && x.fract() == 0.0 && x <= 1.0e6;
    match n.as_slice() {
        [b] if ok(*b) => Ok((*b as usize, *b as usize)),
        [rows, cols] if ok(*rows) && ok(*cols) => Ok((*rows as usize, *cols as usize)),
        _ => Err("imtile: BorderSize must be a nonnegative integer or [rows cols]".into()),
    }
}

enum Background {
    Default,
    Scalar(f64),
    Color([f64; 3]),
}

fn named_color(text: &str) -> Option<[f64; 3]> {
    Some(match text {
        "r" | "red" => [1.0, 0.0, 0.0],
        "g" | "green" => [0.0, 1.0, 0.0],
        "b" | "blue" => [0.0, 0.0, 1.0],
        "c" | "cyan" => [0.0, 1.0, 1.0],
        "m" | "magenta" => [1.0, 0.0, 1.0],
        "y" | "yellow" => [1.0, 1.0, 0.0],
        "k" | "black" => [0.0, 0.0, 0.0],
        "w" | "white" => [1.0, 1.0, 1.0],
        _ => return None,
    })
}

fn background(e: &Engine, v: &Value) -> Result<Background> {
    if let Some(text) = basic::text(e, v) {
        let key = text.to_ascii_lowercase();
        return named_color(&key)
            .map(Background::Color)
            .ok_or_else(|| format!("imtile: unknown BackgroundColor '{text}'"));
    }
    let n = color::nums("imtile", v)?;
    let inside = |x: f64| x.is_finite() && (0.0..=1.0).contains(&x);
    match n.as_slice() {
        [s] if inside(*s) => Ok(Background::Scalar(*s)),
        [r, g, b] if inside(*r) && inside(*g) && inside(*b) => {
            Ok(Background::Color([*r, *g, *b]))
        }
        _ => Err(
            "imtile: BackgroundColor must be a color name, a scalar in [0, 1], or an RGB triplet in [0, 1]"
                .into(),
        ),
    }
}

struct TileOpts {
    frames: Option<Value>,
    grid: Option<(f64, f64)>,
    thumb: Option<Vec<f64>>,
    border: (usize, usize),
    background: Background,
}

fn tile_opts(e: &Engine, rest: &[Value]) -> Result<TileOpts> {
    let mut opts = TileOpts {
        frames: None,
        grid: None,
        thumb: None,
        border: (0, 0),
        background: Background::Default,
    };
    for (key, value) in color::pairs(e, "imtile", rest)? {
        match key.as_str() {
            "frames" => opts.frames = Some(value.clone()),
            "gridsize" => {
                let n = color::nums("imtile", value)?;
                if n.len() != 2 {
                    return Err("imtile: GridSize must be a 1-by-2 vector".into());
                }
                opts.grid = Some((n[0], n[1]));
            }
            "thumbnailsize" => opts.thumb = Some(color::nums("imtile", value)?),
            "bordersize" => opts.border = border_size(value)?,
            "backgroundcolor" => opts.background = background(e, value)?,
            other => return Err(format!("imtile: unknown parameter '{other}'")),
        }
    }
    Ok(opts)
}

fn fit_inside(h: usize, w: usize, th: usize, tw: usize) -> (usize, usize) {
    let scale = (th as f64 / h as f64).min(tw as f64 / w as f64);
    let mut nh = (h as f64 * scale).round().max(1.0) as usize;
    let mut nw = (w as f64 * scale).round().max(1.0) as usize;
    nh = nh.min(th).max(1);
    nw = nw.min(tw).max(1);
    (nh, nw)
}

fn resize_frame(e: &mut Engine, frame: &Frame, nh: usize, nw: usize) -> Result<Frame> {
    if frame.h == nh && frame.w == nw {
        return Ok(frame.clone());
    }
    let dims = if frame.c == 1 {
        vec![frame.h, frame.w]
    } else {
        vec![frame.h, frame.w, frame.c]
    };
    let src = color::store(e, &dims, frame.data.clone(), frame.kind)?;
    let size = Value::Matrix(Matrix::from_column_vec(1, 2, vec![nh as f64, nw as f64])?);
    let resized = imresize_outputs(e, &[src, size], 1)?.remove(0);
    let img = basic::image(e, "imtile", &resized)?;
    if img.h != nh || img.w != nw || img.c != frame.c || img.kind != frame.kind {
        return Err(format!(
            "imtile: resize returned a {}-by-{}-by-{} image",
            img.h, img.w, img.c
        ));
    }
    Ok(Frame {
        h: img.h,
        w: img.w,
        c: img.c,
        kind: img.kind,
        data: img.data,
        empty: false,
    })
}

fn scale_sample(kind: Kind, v: f64) -> f64 {
    match kind {
        Kind::Typed(NumericClass::Uint8) => v * 255.0,
        Kind::Typed(NumericClass::Uint16) => v * 65535.0,
        Kind::Typed(NumericClass::Int16) => v * 65535.0 - 32768.0,
        Kind::Logical => {
            if v > 0.5 {
                1.0
            } else {
                0.0
            }
        }
        _ => v,
    }
}

fn background_samples(bg: &Background, kind: Kind, channels: usize) -> Vec<f64> {
    let black = match kind {
        Kind::Typed(NumericClass::Int16) => -32768.0,
        _ => 0.0,
    };
    match bg {
        Background::Default => vec![black; channels],
        Background::Scalar(s) => vec![scale_sample(kind, *s); channels],
        Background::Color(rgb) => (0..channels)
            .map(|c| scale_sample(kind, rgb[c.min(2)]))
            .collect(),
    }
}

fn paint(
    frames: &[Frame],
    rows: usize,
    cols: usize,
    thumb: (usize, usize),
    border: (usize, usize),
    bg: &[f64],
    channels: usize,
) -> Result<Vec<f64>> {
    let (th, tw) = thumb;
    let (brows, bcols) = border;
    let cell_h = th
        .checked_add(brows.saturating_mul(2))
        .ok_or("imtile: output size overflows")?;
    let cell_w = tw
        .checked_add(bcols.saturating_mul(2))
        .ok_or("imtile: output size overflows")?;
    let out_h = rows
        .checked_mul(cell_h)
        .ok_or("imtile: output size overflows")?;
    let out_w = cols
        .checked_mul(cell_w)
        .ok_or("imtile: output size overflows")?;
    basic::admit("imtile", out_h, out_w, channels)?;
    let plane = out_h * out_w;
    let mut canvas = vec![0.0; plane * channels];
    for ch in 0..channels {
        for i in 0..plane {
            canvas[i + ch * plane] = bg[ch];
        }
    }
    let slots = rows * cols;
    for (i, frame) in frames.iter().take(slots).enumerate() {
        if frame.empty {
            continue;
        }
        let grow = i / cols;
        let gcol = i % cols;
        let origin_r = grow * cell_h + brows;
        let origin_c = gcol * cell_w + bcols;
        for ch in 0..channels {
            for c in 0..tw {
                for r in 0..th {
                    canvas[(origin_r + r) + (origin_c + c) * out_h + ch * plane] = 0.0;
                }
            }
        }
        let top = (th - frame.h) / 2;
        let left = (tw - frame.w) / 2;
        for ch in 0..channels.min(frame.c) {
            for c in 0..frame.w {
                for r in 0..frame.h {
                    let src = r + c * frame.h + ch * frame.h * frame.w;
                    let dst = (origin_r + top + r) + (origin_c + left + c) * out_h + ch * plane;
                    canvas[dst] = frame.data[src];
                }
            }
        }
    }
    Ok(canvas)
}

fn imtile(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const NAME: &str = "imtile";
    if args.is_empty() {
        return Err(format!("{NAME}: not enough input arguments"));
    }
    let mut rest = &args[1..];
    let map = if rest.first().is_some_and(colormap_shape) {
        let map = rest[0].clone();
        rest = &rest[1..];
        Some(map)
    } else if rest
        .first()
        .is_some_and(|v| basic::text(e, v).is_none() && basic::numbers(v).is_some())
    {
        return Err(format!("{NAME}: colormap must be a c-by-3 numeric array"));
    } else {
        None
    };
    let opts = tile_opts(e, rest)?;
    let mut frames = load_frames(e, NAME, &args[0], out)?;
    if frames.len() > MAX_FRAMES {
        return Err(format!("{NAME}: at most {MAX_FRAMES} frames are supported"));
    }
    if let Some(map) = &map {
        let (colors, data) = colormap(NAME, map)?;
        for frame in &mut frames {
            *frame = paint_map(frame, &data, colors);
        }
    }
    let picked = if let Some(spec) = &opts.frames {
        frame_indexes(spec, frames.len())?
    } else {
        (0..frames.len()).collect()
    };
    if picked.is_empty() {
        return Err(format!("{NAME}: Frames selects no images"));
    }
    let selected_elements = picked
        .iter()
        .try_fold(0usize, |sum, &i| sum.checked_add(frames[i].data.len()))
        .ok_or("imtile: workspace size overflows")?;
    color::bounded(e, NAME, selected_elements, 4)?;
    let frames: Vec<_> = picked.into_iter().map(|i| frames[i].clone()).collect();
    let (proto_h, proto_w, mut kind) = {
        let proto = frames
            .iter()
            .find(|f| !f.empty)
            .ok_or_else(|| format!("{NAME}: image is empty"))?;
        (proto.h, proto.w, proto.kind)
    };
    let force_rgb = map.is_some() || matches!(opts.background, Background::Color(_));
    let mixed = frames.iter().filter(|f| !f.empty).any(|f| f.kind != kind);
    let mut frames = if mixed || (force_rgb && kind == Kind::Logical) {
        kind = Kind::Double;
        frames.iter().map(as_double).collect()
    } else {
        frames
    };
    let want_rgb = force_rgb || frames.iter().any(|f| !f.empty && f.c == 3);
    if want_rgb {
        frames = frames.iter().map(replicate).collect();
    }
    let channels = if want_rgb { 3 } else { 1 };
    let (th, tw) = thumbnail(opts.thumb.as_deref(), proto_h, proto_w)?;
    let fitted_elements = th
        .checked_mul(tw)
        .and_then(|n| n.checked_mul(channels))
        .and_then(|n| n.checked_mul(frames.len()))
        .ok_or("imtile: workspace size overflows")?;
    color::bounded(e, NAME, fitted_elements, 2)?;
    let mut fitted = Vec::with_capacity(frames.len());
    for (i, frame) in frames.iter().enumerate() {
        basic::poll(e, i)?;
        if frame.empty {
            fitted.push(frame.clone());
            continue;
        }
        let (nh, nw) = fit_inside(frame.h, frame.w, th, tw);
        fitted.push(resize_frame(e, frame, nh, nw)?);
    }
    let (rows, cols) = grid_size(opts.grid, fitted.len())?;
    let bg = background_samples(&opts.background, kind, channels);
    let canvas = paint(&fitted, rows, cols, (th, tw), opts.border, &bg, channels)?;
    let cell_h = th + opts.border.0 * 2;
    let cell_w = tw + opts.border.1 * 2;
    let dims = if channels == 1 {
        vec![rows * cell_h, cols * cell_w]
    } else {
        vec![rows * cell_h, cols * cell_w, channels]
    };
    color::store(e, &dims, canvas, kind)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_index_rest` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_index_rest, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_index_rest::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_index_rest::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
