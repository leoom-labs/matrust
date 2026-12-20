//! Camera RAW files: rawinfo, rawread, raw2planar, planar2raw.
//!
//! Clean-room, from the public MathWorks function pages (behaviour only) and
//! open standards: Adobe DNG Specification 1.4.0.0, TIFF 6.0, TIFF/EP CFA
//! tags, Exif 2.3 and ITU-T T.81 Annex H (lossless JPEG). DNG is the one
//! container read; other RAW formats are named in the error. No LibRaw.
//! Expected values: tool/refs/image/image_raw.py (NumPy, tifffile).
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, Result};

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod dng;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod ljpeg;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod tiff;

pub fn handles(name: &str) -> bool {
    matches!(name, "rawinfo" | "rawread" | "raw2planar" | "planar2raw")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let result = match name {
        "raw2planar" => raw2planar(e, a),
        "planar2raw" => planar2raw(e, a),
        _ => file_call(e, name, a, out),
    };
    // Reader errors carry no function name; cancellation keeps its exact text.
    result.map(|v| vec![v]).map_err(|err| {
        if err == "Calculation cancelled" || err.starts_with(&format!("{name}:")) {
            err
        } else {
            format!("{name}: {err}")
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn file_call(_: &mut Engine, _: &str, _: &[Value], _: &mut Execution) -> Result<Value> {
    Err(super::browser::NO_FILES.into())
}

#[cfg(not(target_arch = "wasm32"))]
fn file_call(e: &mut Engine, name: &str, a: &[Value], out: &mut Execution) -> Result<Value> {
    if name == "rawinfo" {
        let [file] = a else {
            return Err("expected one input argument, rawinfo(filename)".into());
        };
        let mut d = dng::open(e, name, file)?;
        return dng::info(e, &mut d, out);
    }
    let visible = match a {
        [_] => true,
        [_, key, value] => {
            let key =
                basic::text(e, key).ok_or("expected the parameter name 'VisibleImageOnly'")?;
            if !key.eq_ignore_ascii_case("VisibleImageOnly") {
                return Err(format!(
                    "unknown parameter '{key}'; the only parameter is 'VisibleImageOnly'"
                ));
            }
            match basic::numbers(value).as_deref() {
                Some(&[x]) if x == 0. || x == 1. => x == 1.,
                _ => return Err("VisibleImageOnly must be true or false".into()),
            }
        }
        _ => {
            return Err(
                "expected rawread(filename) or rawread(filename, 'VisibleImageOnly', tf)".into(),
            );
        }
    };
    let mut d = dng::open(e, name, &a[0])?;
    dng::read(e, &mut d, visible)
}

/// 2-by-2 cell position (row-major: 0 top-left, 1 top-right, 2 bottom-left,
/// 3 bottom-right) of each output plane. Without a layout the planes follow
/// the cell positions, as documented. With a sensor layout the planes are
/// red, first green, second green (raster order) and blue, so 'rggb' equals
/// the default.
fn plane_positions(e: &Engine, layout: Option<&Value>) -> Result<[usize; 4]> {
    let Some(v) = layout else {
        return Ok([0, 1, 2, 3]);
    };
    let expected = "expected 'rggb', 'bggr', 'grbg' or 'gbrg'";
    let text =
        basic::text(e, v).ok_or_else(|| format!("the sensor layout must be text; {expected}"))?;
    let lower = text.to_ascii_lowercase();
    if !matches!(lower.as_str(), "rggb" | "bggr" | "grbg" | "gbrg") {
        return Err(format!("unknown sensor layout '{text}'; {expected}"));
    }
    let find = |c: u8, skip: usize| {
        lower
            .bytes()
            .enumerate()
            .filter(|&(_, x)| x == c)
            .nth(skip)
            .map_or(0, |(i, _)| i)
    };
    Ok([find(b'r', 0), find(b'g', 0), find(b'g', 1), find(b'b', 0)])
}

/// Applies a gather to a real numeric array, keeping its class exactly.
fn gather(
    e: &Engine,
    v: &Value,
    what: &str,
    rows: usize,
    cols: usize,
    dims: &[usize],
    positions: &[usize],
) -> Result<Value> {
    Ok(match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            let data = m.data();
            Value::Matrix(
                Matrix::from_column_vec(rows, cols, positions.iter().map(|&p| data[p]).collect())?
                    .with_dims(dims)?,
            )
        }
        Value::Container(Array::Typed(t)) => Value::Container(Array::Typed(
            t.select_with_cancel(rows, cols, positions, &e.cancel)?
                .with_dims(dims)?,
        )),
        _ => return Err(format!("{what} must be a real numeric array")),
    })
}

fn admit(e: &Engine, name: &str, h: usize, w: usize, c: usize) -> Result<()> {
    basic::admit(name, h, w, c)?;
    // Index list plus the output.
    if (h * w * c).saturating_mul(2) > super::limits::memory_units(&e.limits) {
        return Err(super::limits::memory_error(
            &format!("the {h}-by-{w}-by-{c} array"),
            &e.limits,
        ));
    }
    Ok(())
}

/// planar = raw2planar(cfa[, layout]): M-by-N mosaic to (M/2)-by-(N/2)-by-4.
fn raw2planar(e: &Engine, a: &[Value]) -> Result<Value> {
    let (cfa, layout) = match a {
        [cfa] => (cfa, None),
        [cfa, layout] => (cfa, Some(layout)),
        _ => return Err("expected raw2planar(cfa) or raw2planar(cfa, layout)".into()),
    };
    let positions = plane_positions(e, layout)?;
    let dims = cfa.dims();
    let &[m, n] = &dims[..] else {
        return Err("the CFA image must be a 2-D numeric matrix".into());
    };
    if m % 2 != 0 || n % 2 != 0 {
        return Err(format!(
            "the CFA image must have an even number of rows and columns; it is {m}-by-{n}"
        ));
    }
    let (h, w) = (m / 2, n / 2);
    admit(e, "raw2planar", h, w, 4)?;
    let mut index = Vec::with_capacity(h * w * 4);
    for position in positions {
        let (dy, dx) = (position / 2, position % 2);
        for x in 0..w {
            basic::poll_column(e, x, h)?;
            let column = (2 * x + dx) * m + dy;
            index.extend((0..h).map(|y| column + 2 * y));
        }
    }
    gather(e, cfa, "the CFA image", h, w * 4, &[h, w, 4], &index)
}

/// cfa = planar2raw(planar[, layout]): M-by-N-by-4 planes to a 2M-by-2N mosaic.
fn planar2raw(e: &Engine, a: &[Value]) -> Result<Value> {
    let (planar, layout) = match a {
        [planar] => (planar, None),
        [planar, layout] => (planar, Some(layout)),
        _ => return Err("expected planar2raw(planar) or planar2raw(planar, layout)".into()),
    };
    let positions = plane_positions(e, layout)?;
    let dims = planar.dims();
    let &[h, w, 4] = &dims[..] else {
        return Err(format!(
            "the planar image must be an M-by-N-by-4 numeric array; its size is {}",
            dims.iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("-by-")
        ));
    };
    admit(e, "planar2raw", 2 * h, 2 * w, 1)?;
    // plane[p] is the input plane stored at cell position p.
    let mut plane = [0; 4];
    for (k, &position) in positions.iter().enumerate() {
        plane[position] = k;
    }
    let mut index = Vec::with_capacity(4 * h * w);
    for x in 0..2 * w {
        basic::poll_column(e, x, 2 * h)?;
        for y in 0..2 * h {
            let k = plane[(y % 2) * 2 + x % 2];
            index.push((k * w + x / 2) * h + y / 2);
        }
    }
    gather(
        e,
        planar,
        "the planar image",
        2 * h,
        2 * w,
        &[2 * h, 2 * w],
        &index,
    )
}
