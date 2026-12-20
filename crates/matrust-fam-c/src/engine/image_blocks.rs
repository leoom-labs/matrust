//! Block and neighbourhood processing: im2col, col2im, colfilt, nlfilter,
//! bestblk and blockproc. Behaviour follows the public MathWorks reference
//! pages (block order, padding values, output classes, block struct fields);
//! no MathWorks code. Expected values: tool/refs/image/image_blocks.py (NumPy
//! slicing and padding, SciPy ndimage.generic_filter).
//!
//! Every working array is checked against the element and memory limits before
//! it is made; user callbacks run through `call_handle`, which polls the
//! cancellation flag and counts against the evaluation depth.
use super::image_basic::filters::{Boundary, source};
use super::image_basic::{self as basic, Img, Kind};
use super::{Engine, Execution, Value};
use crate::{Array, FunctionHandle, Matrix, NumericClass, Result, StructArray};
use std::sync::Arc;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "im2col" | "col2im" | "colfilt" | "nlfilter" | "bestblk" | "blockproc"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = if name == "bestblk" { 2 } else { 1 };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    let values = match name {
        "im2col" => vec![im2col_call(e, a)?],
        "col2im" => vec![col2im_call(e, a)?],
        "colfilt" => vec![colfilt(e, a, out)?],
        "nlfilter" => vec![nlfilter(e, a, out)?],
        "bestblk" => bestblk(a, count)?,
        "blockproc" => vec![blockproc(e, a, out)?],
        _ => unreachable!("claimed name"),
    };
    e.check_cancel()?;
    Ok(values)
}

// ------------------------------------------------------------------ helpers

fn need(name: &str, a: &[Value], lo: usize) -> Result<()> {
    if a.len() < lo {
        return Err(format!("{name}: not enough input arguments"));
    }
    Ok(())
}

/// A [m n] block size of positive integers.
fn block_size(name: &str, what: &str, v: &Value) -> Result<(usize, usize)> {
    let n = basic::numbers(v).unwrap_or_default();
    if n.len() != 2 || n.iter().any(|&x| !(x >= 1. && x.fract() == 0. && x <= 1e9)) {
        return Err(format!(
            "{name}: {what} must be a two-element vector of positive integers"
        ));
    }
    Ok((n[0] as usize, n[1] as usize))
}

/// A [m n] size of nonnegative integers.
fn sizes(name: &str, what: &str, v: &Value) -> Result<(usize, usize)> {
    let n = basic::numbers(v).unwrap_or_default();
    if n.len() != 2
        || n.iter()
            .any(|&x| !(x >= 0. && x.fract() == 0. && x <= 1e15))
    {
        return Err(format!(
            "{name}: {what} must be a two-element vector of nonnegative integers"
        ));
    }
    Ok((n[0] as usize, n[1] as usize))
}

fn lower_text(e: &Engine, v: &Value) -> Option<String> {
    basic::text(e, v).map(|s| s.to_ascii_lowercase())
}

/// 'distinct' or 'sliding' (any leading part); true for distinct.
fn block_type(e: &Engine, name: &str, v: &Value) -> Result<bool> {
    let t = lower_text(e, v).unwrap_or_default();
    if !t.is_empty() && "distinct".starts_with(&t) {
        Ok(true)
    } else if !t.is_empty() && "sliding".starts_with(&t) {
        Ok(false)
    } else {
        Err(format!(
            "{name}: block type must be 'distinct' or 'sliding'"
        ))
    }
}

/// A 2-D numeric or logical image.
fn plane(e: &Engine, name: &str, v: &Value) -> Result<Img> {
    if v.dims().len() > 2 {
        return Err(format!("{name}: expected a 2-D matrix"));
    }
    if basic::text(e, v).is_some() {
        return Err(format!("{name}: expected a numeric or logical matrix"));
    }
    basic::image(e, name, v)
}

fn checked(name: &str, a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| format!("{name}: array size overflows"))
}

/// Admits an output of `rows` by `cols` (by `c`) elements before allocation.
fn admit(e: &Engine, name: &str, rows: usize, cols: usize, c: usize) -> Result<()> {
    basic::admit(name, rows, cols, c)?;
    e.preflight_elements(rows * cols * c)
}

/// The padding value: 1 for indexed single/double images, otherwise 0.
fn pad_value(kind: Kind, indexed: bool) -> f64 {
    let float = matches!(kind, Kind::Double | Kind::Typed(NumericClass::Single));
    if indexed && float { 1. } else { 0. }
}

pub(super) fn handle(e: &Engine, name: &str, v: &Value) -> Result<FunctionHandle> {
    match v {
        Value::Container(Array::Handle(h)) => Ok(h.clone()),
        other => match basic::text(e, other) {
            Some(t) if crate::files::valid_name(&t) => Ok(FunctionHandle::named(&t)),
            _ => Err(format!(
                "{name}: fun must be a function handle or function name"
            )),
        },
    }
}

fn row(values: &[f64]) -> Result<Arc<Array>> {
    Ok(Arc::new(Array::Numeric(Matrix::from_column_vec(
        1,
        values.len(),
        values.to_vec(),
    )?)))
}

fn img(h: usize, w: usize, kind: Kind, data: Vec<f64>) -> Img {
    Img {
        h,
        w,
        c: 1,
        kind,
        data,
    }
}

pub(super) fn first_output(name: &str, mut values: Vec<Value>) -> Result<Value> {
    if values.is_empty() {
        return Err(format!("{name}: fun must return an output"));
    }
    Ok(values.swap_remove(0))
}

// ------------------------------------------------------------ im2col / col2im

/// Columns of m-by-n blocks of a plane, in column-major block order.
fn im2col(
    e: &Engine,
    name: &str,
    a: &Img,
    m: usize,
    n: usize,
    distinct: bool,
    pad: f64,
) -> Result<Img> {
    let (h, w) = (a.h, a.w);
    let rows = checked(name, m, n)?;
    if distinct {
        let (br, bc) = (h.div_ceil(m), w.div_ceil(n));
        let cols = checked(name, br, bc)?;
        admit(e, name, rows, cols, 1)?;
        let mut data = Vec::with_capacity(rows * cols);
        for bj in 0..bc {
            for bi in 0..br {
                basic::poll_column(e, bi + bj * br, rows)?;
                for j in 0..n {
                    for i in 0..m {
                        let (r, c) = (bi * m + i, bj * n + j);
                        data.push(if r < h && c < w {
                            a.data[r + c * h]
                        } else {
                            pad
                        });
                    }
                }
            }
        }
        return Ok(img(rows, cols, a.kind, data));
    }
    if h < m || w < n {
        return Ok(img(rows, 0, a.kind, Vec::new()));
    }
    let (sr, sc) = (h - m + 1, w - n + 1);
    let cols = checked(name, sr, sc)?;
    admit(e, name, rows, cols, 1)?;
    let mut data = Vec::with_capacity(rows * cols);
    for c0 in 0..sc {
        for r0 in 0..sr {
            basic::poll_column(e, r0 + c0 * sr, rows)?;
            for j in 0..n {
                let start = r0 + (c0 + j) * h;
                data.extend_from_slice(&a.data[start..start + m]);
            }
        }
    }
    Ok(img(rows, cols, a.kind, data))
}

/// Inverse of distinct im2col: the blocks tiled and cropped to mm-by-nn.
fn col2im_distinct(name: &str, b: &Img, m: usize, n: usize, mm: usize, nn: usize) -> Result<Img> {
    let (br, bc) = (mm.div_ceil(m), nn.div_ceil(n));
    if b.h != m * n || b.w != br * bc {
        return Err(format!(
            "{name}: for 'distinct' blocks the input must be {}-by-{} (one column per {m}-by-{n} block of a {mm}-by-{nn} image)",
            m * n,
            br * bc
        ));
    }
    let mut data = vec![0.; mm * nn];
    for c in 0..nn {
        for r in 0..mm {
            let k = r / m + (c / n) * br;
            let i = r % m + (c % n) * m;
            data[r + c * mm] = b.data[i + k * b.h];
        }
    }
    Ok(img(mm, nn, b.kind, data))
}

fn im2col_call(e: &mut Engine, a: &[Value]) -> Result<Value> {
    let name = "im2col";
    need(name, a, 2)?;
    let mut at = 1;
    let indexed = lower_text(e, &a[1]).as_deref() == Some("indexed");
    if indexed {
        at = 2;
        need(name, a, 3)?;
    }
    if a.len() > at + 2 {
        return Err(format!("{name}: too many input arguments"));
    }
    let image = plane(e, name, &a[0])?;
    let (m, n) = block_size(name, "the block size", &a[at])?;
    let distinct = match a.get(at + 1) {
        Some(v) => block_type(e, name, v)?,
        None => false,
    };
    let cols = im2col(
        e,
        name,
        &image,
        m,
        n,
        distinct,
        pad_value(image.kind, indexed),
    )?;
    basic::to_value(e, cols)
}

fn col2im_call(e: &mut Engine, a: &[Value]) -> Result<Value> {
    let name = "col2im";
    need(name, a, 3)?;
    if a.len() > 4 {
        return Err(format!("{name}: too many input arguments"));
    }
    let b = plane(e, name, &a[0])?;
    let (m, n) = block_size(name, "the block size", &a[1])?;
    let (mm, nn) = sizes(name, "the image size", &a[2])?;
    let distinct = match a.get(3) {
        Some(v) => block_type(e, name, v)?,
        None => false,
    };
    let result = if distinct {
        admit(e, name, mm, nn, 1)?;
        col2im_distinct(name, &b, m, n, mm, nn)?
    } else {
        if mm < m || nn < n {
            return Err(format!(
                "{name}: the image size must be at least the block size for 'sliding' blocks"
            ));
        }
        let (sr, sc) = (mm - m + 1, nn - n + 1);
        if (b.h != 1 && b.w != 1) || b.data.len() != sr * sc {
            return Err(format!(
                "{name}: for 'sliding' blocks the input must be a vector of {} elements ((mm-m+1)*(nn-n+1))",
                sr * sc
            ));
        }
        img(sr, sc, b.kind, b.data)
    };
    basic::to_value(e, result)
}

// ------------------------------------------------------------------ colfilt

/// Optional 'indexed' flag after the image; returns the next argument index.
fn indexed_flag(e: &Engine, a: &[Value]) -> (bool, usize) {
    match a.get(1).and_then(|v| lower_text(e, v)) {
        Some(t) if t == "indexed" => (true, 2),
        _ => (false, 1),
    }
}

fn colfilt(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "colfilt";
    need(name, a, 4)?;
    let (indexed, mut at) = indexed_flag(e, a);
    need(name, a, at + 3)?;
    let image = plane(e, name, &a[0])?;
    let (m, n) = block_size(name, "the block size", &a[at])?;
    at += 1;
    // colfilt(A,[m n],[mblock nblock],block_type,fun): the block-of-columns
    // size only bounds memory; the whole column matrix is checked against the
    // limits instead, so the result is the same.
    if basic::text(e, &a[at]).is_none() {
        block_size(name, "[mblock nblock]", &a[at])?;
        at += 1;
        need(name, a, at + 2)?;
    }
    let distinct = block_type(e, name, &a[at])?;
    let fun = handle(e, name, &a[at + 1])?;
    let extra = &a[at + 2..];
    let pad = pad_value(image.kind, indexed);
    let (h, w) = (image.h, image.w);
    if h == 0 || w == 0 {
        return basic::to_value(e, image);
    }
    if distinct {
        let cols = im2col(e, name, &image, m, n, true, pad)?;
        let (rows, count) = (cols.h, cols.w);
        let result = apply(e, name, &fun, cols, extra, out)?;
        let r = basic::image(e, name, &result)?;
        if r.data.len() != rows * count {
            return Err(format!(
                "{name}: for 'distinct' blocks fun must return a {rows}-by-{count} matrix"
            ));
        }
        let tiled = col2im_distinct(name, &img(rows, count, r.kind, r.data), m, n, h, w)?;
        return basic::to_value(e, tiled);
    }
    // Zero (or indexed 1) padding with the centre at floor(([m n]+1)/2).
    let (top, left) = ((m - 1) / 2, (n - 1) / 2);
    let (ph, pw) = (h + m - 1, w + n - 1);
    admit(e, name, ph, pw, 1)?;
    let mut padded = vec![pad; ph * pw];
    for c in 0..w {
        let dst = top + (c + left) * ph;
        padded[dst..dst + h].copy_from_slice(&image.data[c * h..(c + 1) * h]);
    }
    let cols = im2col(e, name, &img(ph, pw, image.kind, padded), m, n, false, pad)?;
    let result = apply(e, name, &fun, cols, extra, out)?;
    let r = basic::image(e, name, &result)?;
    if r.data.len() != h * w {
        return Err(format!(
            "{name}: for 'sliding' blocks fun must return a row vector with one value per column ({})",
            h * w
        ));
    }
    basic::to_value(e, img(h, w, r.kind, r.data))
}

fn apply(
    e: &mut Engine,
    name: &str,
    fun: &FunctionHandle,
    cols: Img,
    extra: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let mut args = Vec::with_capacity(1 + extra.len());
    args.push(basic::to_value(e, cols)?);
    args.extend_from_slice(extra);
    first_output(name, e.call_handle(fun, args, 1, None, out)?)
}

// ----------------------------------------------------------------- nlfilter

fn nlfilter(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "nlfilter";
    need(name, a, 3)?;
    let (indexed, at) = indexed_flag(e, a);
    need(name, a, at + 2)?;
    let image = plane(e, name, &a[0])?;
    let (m, n) = block_size(name, "the neighborhood size", &a[at])?;
    let fun = handle(e, name, &a[at + 1])?;
    let extra = &a[at + 2..];
    let pad = pad_value(image.kind, indexed);
    let (h, w) = (image.h, image.w);
    let (top, left) = ((m - 1) / 2, (n - 1) / 2);
    let size = checked(name, m, n)?;
    admit(e, name, m, n, 1)?;
    let mut result = Vec::with_capacity(h * w);
    for c in 0..w {
        for r in 0..h {
            let mut block = Vec::with_capacity(size);
            for j in 0..n {
                let cc = (c + j) as i64 - left as i64;
                for i in 0..m {
                    let rr = (r + i) as i64 - top as i64;
                    block.push(
                        if (0..h as i64).contains(&rr) && (0..w as i64).contains(&cc) {
                            image.data[rr as usize + cc as usize * h]
                        } else {
                            pad
                        },
                    );
                }
            }
            let mut args = Vec::with_capacity(1 + extra.len());
            args.push(basic::to_value(e, img(m, n, image.kind, block))?);
            args.extend_from_slice(extra);
            let v = first_output(name, e.call_handle(&fun, args, 1, None, out)?)?;
            let x = match basic::numbers(&v) {
                Some(x) if x.len() == 1 => x[0],
                _ => {
                    return Err(format!(
                        "{name}: fun must return a numeric or logical scalar"
                    ));
                }
            };
            result.push(x);
        }
    }
    // The output keeps the class of A (integers rounded and saturated).
    basic::to_value(e, img(h, w, image.kind, result))
}

// ------------------------------------------------------------------ bestblk

/// The size in 1..=k (from min(d/10, k/2) up) that needs the least padding;
/// ties go to the larger size. Sizes up to k are used whole.
fn best(d: f64, k: f64) -> Result<f64> {
    if d <= k {
        return Ok(d);
    }
    let lo = (d / 10.).min(k / 2.).ceil().max(1.);
    let hi = k.floor();
    if hi - lo > 1e7 {
        return Err("bestblk: k is too large (at most 1e7 candidate sizes)".into());
    }
    let (mut choice, mut least) = (hi, f64::INFINITY);
    let mut x = lo;
    while x <= hi {
        let pad = (d / x).ceil() * x - d;
        if pad <= least {
            (choice, least) = (x, pad);
        }
        x += 1.;
    }
    Ok(choice)
}

fn bestblk(a: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "bestblk";
    need(name, a, 1)?;
    if a.len() > 2 {
        return Err(format!("{name}: too many input arguments"));
    }
    let siz = basic::numbers(&a[0]).unwrap_or_default();
    if siz.len() != 2
        || siz
            .iter()
            .any(|&x| !(x >= 0. && x.fract() == 0. && x < 9e15))
    {
        return Err(format!(
            "{name}: the image size must be a two-element vector of nonnegative integers"
        ));
    }
    let k = match a.get(1) {
        Some(v) => match basic::numbers(v).as_deref() {
            Some(&[k]) if k >= 1. && k.is_finite() => k,
            _ => return Err(format!("{name}: k must be a finite scalar of at least 1")),
        },
        None => 100.,
    };
    let (mb, nb) = (best(siz[0], k)?, best(siz[1], k)?);
    Ok(if count >= 2 {
        vec![
            Value::Matrix(Matrix::scalar(mb)),
            Value::Matrix(Matrix::scalar(nb)),
        ]
    } else {
        vec![Value::Matrix(Matrix::from_column_vec(1, 2, vec![mb, nb])?)]
    })
}

// ---------------------------------------------------------------- blockproc

struct Options {
    border: (usize, usize),
    trim: bool,
    pad_partial: bool,
    boundary: Boundary,
}

fn flag(e: &Engine, key: &str, v: &Value) -> Result<bool> {
    match basic::numbers(v).as_deref() {
        Some(&[x]) if basic::text(e, v).is_none() && !x.is_nan() => Ok(x != 0.),
        _ => Err(format!("blockproc: {key} must be a logical scalar")),
    }
}

fn options(e: &Engine, a: &[Value]) -> Result<Options> {
    let name = "blockproc";
    if !a.len().is_multiple_of(2) {
        return Err(format!("{name}: options must be name-value pairs"));
    }
    let mut o = Options {
        border: (0, 0),
        trim: true,
        pad_partial: false,
        boundary: Boundary::Constant(0.),
    };
    for pair in a.chunks(2) {
        let key =
            lower_text(e, &pair[0]).ok_or_else(|| format!("{name}: option names must be text"))?;
        let v = &pair[1];
        match key.as_str() {
            "bordersize" => o.border = sizes(name, "BorderSize", v)?,
            "trimborder" => o.trim = flag(e, "TrimBorder", v)?,
            "padpartialblocks" => o.pad_partial = flag(e, "PadPartialBlocks", v)?,
            "padmethod" => {
                o.boundary = match lower_text(e, v).as_deref() {
                    Some("replicate") => Boundary::Replicate,
                    Some("symmetric") => Boundary::Symmetric,
                    Some(_) => {
                        return Err(format!(
                            "{name}: PadMethod must be a numeric scalar, 'replicate' or 'symmetric'"
                        ));
                    }
                    None => match basic::numbers(v).as_deref() {
                        Some(&[x]) => Boundary::Constant(x),
                        _ => {
                            return Err(format!(
                                "{name}: PadMethod must be a numeric scalar, 'replicate' or 'symmetric'"
                            ));
                        }
                    },
                }
            }
            // Accepted for compatibility: blocks always run serially and no
            // waitbar is shown.
            "useparallel" => {
                flag(e, "UseParallel", v)?;
            }
            "displaywaitbar" => {
                flag(e, "DisplayWaitbar", v)?;
            }
            "destination" => {
                return Err(format!(
                    "{name}: the 'Destination' option (writing blocks to a file or blockedImage) is not supported"
                ));
            }
            _ => return Err(format!("{name}: unknown option '{}'", key)),
        }
    }
    Ok(o)
}

fn blockproc(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "blockproc";
    need(name, a, 3)?;
    if basic::text(e, &a[0]).is_some() {
        return Err(format!(
            "{name}: image file inputs are not supported; read the image into an array first"
        ));
    }
    if !matches!(
        &a[0],
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
    ) {
        return Err(format!(
            "{name}: expected a numeric or logical image array (blockedImage and ImageAdapter inputs are not supported)"
        ));
    }
    let image = basic::image(e, name, &a[0])?;
    let (m, n) = block_size(name, "the block size", &a[1])?;
    let fun = handle(e, name, &a[2])?;
    let o = options(e, &a[3..])?;
    let (h, w, ch) = (image.h, image.w, image.c);
    let (bv, bh) = o.border;
    let (br, bc) = (h.div_ceil(m), w.div_ceil(n));
    let image_size: Vec<f64> = a[0].dims().iter().map(|&d| d as f64).collect();
    let names: Vec<String> = ["border", "blockSize", "data", "imageSize", "location"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let mut outputs: Vec<Option<Img>> = Vec::with_capacity(checked(name, br, bc)?);
    let mut retained = 0usize;
    // Blocks run down each column of the grid, then across.
    for bj in 0..bc {
        for bi in 0..br {
            e.check_cancel()?;
            let (r0, c0) = (bi * m, bj * n);
            let (sh, sw) = if o.pad_partial {
                (m, n)
            } else {
                (m.min(h - r0), n.min(w - c0))
            };
            let (dh, dw) = (sh + 2 * bv, sw + 2 * bh);
            admit(e, name, dh, dw, ch)?;
            let mut data = Vec::with_capacity(dh * dw * ch);
            for k in 0..ch {
                let base = k * h * w;
                for j in 0..dw {
                    let col = source(c0 as i64 + j as i64 - bh as i64, w, o.boundary);
                    for i in 0..dh {
                        let row = source(r0 as i64 + i as i64 - bv as i64, h, o.boundary);
                        data.push(match (row, col) {
                            (Some(r), Some(c)) => image.data[base + r + c * h],
                            _ => match o.boundary {
                                Boundary::Constant(x) => x,
                                _ => 0.,
                            },
                        });
                    }
                }
            }
            let block = Img {
                h: dh,
                w: dw,
                c: ch,
                kind: image.kind,
                data,
            };
            let slots = vec![
                row(&[bv as f64, bh as f64])?,
                row(&[sh as f64, sw as f64])?,
                Arc::new(basic::to_value(e, block)?.array(&e.cancel)?),
                row(&image_size)?,
                row(&[(r0 + 1) as f64, (c0 + 1) as f64])?,
            ];
            let info = Value::Container(Array::Struct(StructArray::from_slots(
                1,
                1,
                names.clone(),
                slots,
                &e.cancel,
            )?));
            let v = first_output(name, e.call_handle(&fun, vec![info], 1, None, out)?)?;
            if v.dims().iter().product::<usize>() == 0 {
                outputs.push(None);
                continue;
            }
            if basic::text(e, &v).is_some() {
                return Err(format!(
                    "{name}: fun must return a numeric or logical array"
                ));
            }
            let incoming = v
                .dims()
                .iter()
                .try_fold(1usize, |n, &d| n.checked_mul(d))
                .ok_or_else(|| format!("{name}: array size overflows"))?;
            let total = retained
                .checked_add(incoming)
                .ok_or_else(|| format!("{name}: array size overflows"))?;
            e.preflight_elements(total)
                .map_err(|err| format!("{name}: retained callback outputs: {err}"))?;
            let mut r = basic::image(e, name, &v)?;
            if o.trim && (bv > 0 || bh > 0) {
                r = trim(name, r, bv, bh)?;
            }
            retained = retained
                .checked_add(r.data.len())
                .ok_or_else(|| format!("{name}: array size overflows"))?;
            outputs.push(Some(r));
        }
    }
    assemble(e, name, outputs, br, bc)
}

/// Removes `bv` rows from the top and bottom and `bh` columns from each side.
fn trim(name: &str, r: Img, bv: usize, bh: usize) -> Result<Img> {
    if r.h < 2 * bv || r.w < 2 * bh {
        return Err(format!(
            "{name}: the {}-by-{} block output is smaller than the border to trim; set 'TrimBorder' to false",
            r.h, r.w
        ));
    }
    let (th, tw) = (r.h - 2 * bv, r.w - 2 * bh);
    let mut data = Vec::with_capacity(th * tw * r.c);
    for k in 0..r.c {
        for j in 0..tw {
            let start = k * r.h * r.w + (j + bh) * r.h + bv;
            data.extend_from_slice(&r.data[start..start + th]);
        }
    }
    Ok(Img {
        h: th,
        w: tw,
        c: r.c,
        kind: r.kind,
        data,
    })
}

/// Concatenates block outputs in grid order; blocks in one grid row share a
/// height and blocks in one grid column share a width.
fn assemble(
    e: &Engine,
    name: &str,
    outputs: Vec<Option<Img>>,
    br: usize,
    bc: usize,
) -> Result<Value> {
    if outputs.iter().all(Option::is_none) {
        return Ok(Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?));
    }
    let mut blocks = Vec::with_capacity(outputs.len());
    for o in outputs {
        blocks.push(o.ok_or_else(|| {
            format!("{name}: fun returned an empty output for some blocks but not for others")
        })?);
    }
    let first = &blocks[0];
    let (ch, kind) = (first.c, first.kind);
    let heights: Vec<usize> = (0..br).map(|i| blocks[i].h).collect();
    let widths: Vec<usize> = (0..bc).map(|j| blocks[j * br].w).collect();
    for (k, b) in blocks.iter().enumerate() {
        let (i, j) = (k % br, k / br);
        if b.h != heights[i] || b.w != widths[j] || b.c != ch {
            return Err(format!(
                "{name}: block outputs cannot be concatenated: blocks in one row must have equal heights, blocks in one column equal widths and all the same number of channels"
            ));
        }
    }
    let total_h: usize = heights.iter().sum();
    let total_w: usize = widths.iter().sum();
    admit(e, name, total_h, total_w, ch)?;
    let mut data = vec![0.; total_h * total_w * ch];
    let mut c0 = 0;
    for j in 0..bc {
        let mut r0 = 0;
        for i in 0..br {
            let b = &blocks[i + j * br];
            for k in 0..ch {
                for c in 0..b.w {
                    let src = k * b.h * b.w + c * b.h;
                    let dst = k * total_h * total_w + (c0 + c) * total_h + r0;
                    data[dst..dst + b.h].copy_from_slice(&b.data[src..src + b.h]);
                }
            }
            r0 += heights[i];
        }
        c0 += widths[j];
    }
    basic::to_value(
        e,
        Img {
            h: total_h,
            w: total_w,
            c: ch,
            kind,
            data,
        },
    )
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_blocks` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_blocks, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_blocks::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_blocks::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
