//! Indexed-image colormap utilities: cmpermute, cmunique, imapprox, rgbplot.
//!
//! Behaviour follows the public MathWorks reference pages; no MathWorks code.
//! Expected values: tool/refs/image/image_indexed_cmap.py (NumPy fancy
//! indexing, `numpy.unique(axis=0)` and nearest-colour search).
//!
//! - `cmpermute(X, map)` reorders the colormap with `randperm` (so `rng(seed)`
//!   makes it reproducible); `cmpermute(X, map, index)` uses `map(index, :)`.
//!   `index` must be a permutation of 1..size(map, 1). Y keeps the class of X
//!   and indexes the same colours as X.
//! - `cmunique(X, map)`, `cmunique(RGB)`, `cmunique(I)`: the colours actually
//!   shown, without duplicates, in ascending (R, G, B) order (the row order of
//!   a sorted unique). Y is zero-based uint8 when newmap has at most 256 rows,
//!   otherwise one-based double.
//! - `imapprox(X, map, n | tol | inmap [, 'dither' | 'nodither'])`: rgb2ind of
//!   ind2rgb(X, map) with the same arguments.
//! - `rgbplot(cmap)`: one `plot` call drawing the R, G and B columns of an
//!   M-by-3 colormap in red, green and blue against 1..M.
//!
//! Work is linear in the pixels plus a sort of the distinct colours; loops poll
//! cancellation and outputs are preflighted against the memory limit.
use super::image_basic::{self as basic, Img, Kind};
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};
use std::collections::HashMap;

pub fn handles(name: &str) -> bool {
    matches!(name, "cmpermute" | "cmunique" | "imapprox" | "rgbplot")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    // rgbplot returns nothing; the single-output dispatcher still asks for 1.
    let max = if name == "rgbplot" { 1 } else { 2 };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    let values = match name {
        "cmpermute" => cmpermute(e, a, count, out)?,
        "cmunique" => cmunique(e, a, count)?,
        "imapprox" => imapprox(e, a, count, out)?,
        "rgbplot" => rgbplot(e, a, out)?,
        _ => unreachable!("claimed name"),
    };
    e.check_cancel()?;
    Ok(values)
}

// ------------------------------------------------------------------ helpers

/// An M-by-3 real colormap (double or single, values in [0, 1]) as rows.
fn colormap(e: &Engine, name: &str, v: &Value) -> Result<Vec<[f64; 3]>> {
    let m = basic::image(e, name, v)?;
    if !matches!(m.kind, Kind::Double | Kind::Typed(NumericClass::Single))
        || m.c != 1
        || m.w != 3
        || m.h == 0
    {
        return Err(format!(
            "{name}: the colormap must be a nonempty c-by-3 double array"
        ));
    }
    if m.data.iter().any(|x| !(0. ..=1.).contains(x)) {
        return Err(format!(
            "{name}: colormap values must be in the range [0, 1]"
        ));
    }
    Ok((0..m.h)
        .map(|r| [m.data[r], m.data[m.h + r], m.data[2 * m.h + r]])
        .collect())
}

/// An indexed image: zero-based for integer and logical classes, one-based
/// for double and single.
fn indexed(e: &Engine, name: &str, v: &Value) -> Result<(Img, bool)> {
    let x = basic::image(e, name, v)?;
    if x.c != 1 || v.ndims() > 2 {
        return Err(format!("{name}: X must be a 2-D indexed image"));
    }
    let zero = match x.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => false,
        Kind::Logical | Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16) => true,
        Kind::Typed(c) => {
            return Err(format!(
                "{name}: X must be double, single, uint8, uint16 or logical, not {}",
                c.name()
            ));
        }
    };
    Ok((x, zero))
}

/// The zero-based colormap row of each pixel; errors when an index is not an
/// integer inside the colormap.
fn rows(e: &Engine, name: &str, x: &Img, zero: bool, colors: usize) -> Result<Vec<u32>> {
    let offset = if zero { 0. } else { 1. };
    let mut out = Vec::with_capacity(x.data.len());
    for (i, &v) in x.data.iter().enumerate() {
        basic::poll(e, i)?;
        let r = v - offset;
        if !(r >= 0. && r.fract() == 0. && r < colors as f64) {
            return Err(format!(
                "{name}: index {v} is not a valid row of the {colors}-entry colormap"
            ));
        }
        out.push(r as u32);
    }
    Ok(out)
}

fn map_value(e: &Engine, map: &[[f64; 3]]) -> Result<Value> {
    let k = map.len();
    e.preflight_elements(k.saturating_mul(3))?;
    let mut data = vec![0.; k * 3];
    for (r, c) in map.iter().enumerate() {
        for ch in 0..3 {
            data[ch * k + r] = c[ch];
        }
    }
    Ok(Value::Matrix(Matrix::from_column_vec(k, 3, data)?))
}

/// An index image of the given class and base from zero-based rows.
fn index_value(
    e: &Engine,
    h: usize,
    w: usize,
    kind: Kind,
    zero: bool,
    data: impl Iterator<Item = u32>,
) -> Result<Value> {
    e.preflight_elements(h.saturating_mul(w))?;
    let offset = if zero { 0. } else { 1. };
    let values = data.map(|r| f64::from(r) + offset);
    Ok(match kind {
        Kind::Typed(class) => {
            Value::Container(Array::Typed(TypedArray::from_reals(class, h, w, values)?))
        }
        Kind::Double => Value::Matrix(Matrix::from_column_vec(h, w, values.collect())?),
        // A permuted logical image can point past row 1: uint8 keeps it zero-based.
        Kind::Logical => Value::Container(Array::Typed(TypedArray::from_reals(
            NumericClass::Uint8,
            h,
            w,
            values,
        )?)),
    })
}

// ---------------------------------------------------------------- cmpermute

fn cmpermute(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if a.len() < 2 {
        return Err("cmpermute: not enough input arguments; use cmpermute(X, map) or cmpermute(X, map, index)".into());
    }
    if a.len() > 3 {
        return Err("cmpermute: too many input arguments".into());
    }
    let (x, zero) = indexed(e, "cmpermute", &a[0])?;
    let map = colormap(e, "cmpermute", &a[1])?;
    let m = map.len();
    let index_value = match a.get(2) {
        Some(v) => v.clone(),
        None => e.call(
            "randperm",
            vec![Value::Matrix(Matrix::from_column_vec(
                1,
                1,
                vec![m as f64],
            )?)],
            out,
        )?,
    };
    let index = basic::numbers(&index_value)
        .filter(|_| {
            index_value.ndims() == 2 && index_value.dims().iter().filter(|&&d| d != 1).count() <= 1
        })
        .ok_or("cmpermute: index must be a numeric vector")?;
    if index.len() != m {
        return Err(format!(
            "cmpermute: index must have one entry per colormap row ({m}), not {}",
            index.len()
        ));
    }
    // inverse[old row] = new row.
    let mut inverse = vec![u32::MAX; m];
    for (k, &v) in index.iter().enumerate() {
        if !(v >= 1. && v.fract() == 0. && v <= m as f64) || inverse[v as usize - 1] != u32::MAX {
            return Err(format!("cmpermute: index must be a permutation of 1:{m}"));
        }
        inverse[v as usize - 1] = k as u32;
    }
    let old = rows(e, "cmpermute", &x, zero, m)?;
    let y = index_value_of(e, &x, zero, old.iter().map(|&r| inverse[r as usize]))?;
    let mut values = vec![y];
    if count >= 2 {
        let newmap: Vec<[f64; 3]> = index.iter().map(|&v| map[v as usize - 1]).collect();
        values.push(map_value(e, &newmap)?);
    }
    Ok(values)
}

/// Y in the class and base of X.
fn index_value_of(
    e: &Engine,
    x: &Img,
    zero: bool,
    data: impl Iterator<Item = u32>,
) -> Result<Value> {
    index_value(e, x.h, x.w, x.kind, zero, data)
}

// ----------------------------------------------------------------- cmunique

/// Exact sort/hash key of a colour in [0, 1] (bit order is value order for
/// non-negative doubles; `+ 0.` folds -0 into +0).
fn key(c: &[f64; 3]) -> (u64, u64, u64) {
    (
        (c[0] + 0.).to_bits(),
        (c[1] + 0.).to_bits(),
        (c[2] + 0.).to_bits(),
    )
}

/// Sorted distinct colours and the zero-based new row of each input colour.
fn unique_rows(e: &Engine, colours: &[[f64; 3]]) -> Result<(Vec<[f64; 3]>, Vec<u32>)> {
    let mut first: HashMap<(u64, u64, u64), u32> = HashMap::new();
    let mut distinct: Vec<[f64; 3]> = Vec::new();
    let mut of = Vec::with_capacity(colours.len());
    for (i, c) in colours.iter().enumerate() {
        basic::poll(e, i)?;
        let next = distinct.len() as u32;
        let d = *first.entry(key(c)).or_insert(next);
        if d == next {
            distinct.push(*c);
        }
        of.push(d);
    }
    let mut order: Vec<u32> = (0..distinct.len() as u32).collect();
    order.sort_unstable_by_key(|&d| key(&distinct[d as usize]));
    let mut rank = vec![0u32; distinct.len()];
    for (r, &d) in order.iter().enumerate() {
        rank[d as usize] = r as u32;
    }
    let map = order.iter().map(|&d| distinct[d as usize]).collect();
    Ok((map, of.into_iter().map(|d| rank[d as usize]).collect()))
}

fn cmunique(e: &mut Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    let (h, w, colours, row_of_pixel): (usize, usize, Vec<[f64; 3]>, Option<Vec<u32>>) = match a
        .len()
    {
        0 => {
            return Err("cmunique: not enough input arguments; use cmunique(X, map), cmunique(RGB) or cmunique(I)".into());
        }
        1 => {
            let img = basic::image(e, "cmunique", &a[0])?;
            if !(img.c == 1 || img.c == 3) || a[0].ndims() > 3 {
                return Err(
                    "cmunique: expected an M-by-N grayscale or M-by-N-by-3 truecolor image".into(),
                );
            }
            let scale = |v: f64| -> Result<f64> {
                let s = match img.kind {
                    Kind::Typed(NumericClass::Uint8) => v / 255.,
                    Kind::Typed(NumericClass::Uint16) => v / 65535.,
                    Kind::Typed(NumericClass::Int16) => (v + 32768.) / 65535.,
                    Kind::Double | Kind::Logical | Kind::Typed(NumericClass::Single) => v,
                    Kind::Typed(c) => {
                        return Err(format!(
                            "cmunique: images must be double, single, uint8, uint16, int16 or logical, not {}",
                            c.name()
                        ));
                    }
                };
                if !(0. ..=1.).contains(&s) {
                    return Err(
                        "cmunique: double and single image values must be in the range [0, 1]"
                            .into(),
                    );
                }
                Ok(s)
            };
            let n = img.h * img.w;
            let mut colours = Vec::with_capacity(n);
            for i in 0..n {
                basic::poll(e, i)?;
                colours.push(if img.c == 3 {
                    [
                        scale(img.data[i])?,
                        scale(img.data[n + i])?,
                        scale(img.data[2 * n + i])?,
                    ]
                } else {
                    let g = scale(img.data[i])?;
                    [g, g, g]
                });
            }
            (img.h, img.w, colours, None)
        }
        2 => {
            let (x, zero) = indexed(e, "cmunique", &a[0])?;
            let map = colormap(e, "cmunique", &a[1])?;
            let old = rows(e, "cmunique", &x, zero, map.len())?;
            // Only the colours X uses take part (unused rows are dropped).
            let mut used = vec![false; map.len()];
            for &r in &old {
                used[r as usize] = true;
            }
            let kept: Vec<usize> = (0..map.len()).filter(|&r| used[r]).collect();
            let colours = kept.iter().map(|&r| map[r]).collect();
            let mut slot = vec![0u32; map.len()];
            for (k, &r) in kept.iter().enumerate() {
                slot[r] = k as u32;
            }
            let row_of_pixel = old.into_iter().map(|r| slot[r as usize]).collect();
            (x.h, x.w, colours, Some(row_of_pixel))
        }
        _ => return Err("cmunique: too many input arguments".into()),
    };
    let (newmap, of) = unique_rows(e, &colours)?;
    let small = newmap.len() <= 256;
    let kind = if small {
        Kind::Typed(NumericClass::Uint8)
    } else {
        Kind::Double
    };
    let y = match row_of_pixel {
        Some(rows) => index_value(
            e,
            h,
            w,
            kind,
            small,
            rows.into_iter().map(|r| of[r as usize]),
        )?,
        None => index_value(e, h, w, kind, small, of.into_iter())?,
    };
    let mut values = vec![y];
    if count >= 2 {
        values.push(map_value(e, &newmap)?);
    }
    Ok(values)
}

// ----------------------------------------------------------------- imapprox

fn imapprox(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if a.len() < 3 {
        return Err("imapprox: not enough input arguments; use imapprox(X, map, n), imapprox(X, map, tol) or imapprox(X, map, newmap)".into());
    }
    if a.len() > 4 {
        return Err("imapprox: too many input arguments".into());
    }
    let (x, zero) = indexed(e, "imapprox", &a[0])?;
    let map = colormap(e, "imapprox", &a[1])?;
    rows(e, "imapprox", &x, zero, map.len())?;
    let rgb = e.call("ind2rgb", vec![a[0].clone(), a[1].clone()], out)?;
    let mut args = vec![rgb];
    args.extend_from_slice(&a[2..]);
    super::image_basic::rgb2ind::rgb2ind(e, &args, count.max(1))
        .map_err(|err| err.replacen("rgb2ind:", "imapprox:", 1))
}

// ------------------------------------------------------------------ rgbplot

fn rgbplot(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    if a.len() != 1 {
        return Err("rgbplot: expected one input, an M-by-3 colormap".into());
    }
    let ok = matches!(
        &a[0],
        Value::Matrix(_)
            | Value::Container(Array::Numeric(_) | Array::Typed(_) | Array::Logical(_))
            | Value::Logical(_)
    );
    let dims = a[0].dims().into_owned();
    if !ok || dims.len() != 2 || dims[1] != 3 || dims[0] == 0 {
        return Err("rgbplot: the colormap must be a nonempty M-by-3 real matrix".into());
    }
    let cmap = basic::image(e, "rgbplot", &a[0])?;
    let m = cmap.h;
    let x = Value::Matrix(Matrix::from_column_vec(
        m,
        1,
        (1..=m).map(|i| i as f64).collect(),
    )?);
    let column = |k: usize| -> Result<Value> {
        Ok(Value::Matrix(Matrix::from_column_vec(
            m,
            1,
            cmap.data[k * m..(k + 1) * m].to_vec(),
        )?))
    };
    let text = |s: &str| Value::Text(s.into());
    e.call(
        "plot",
        vec![
            x.clone(),
            column(0)?,
            text("r"),
            x.clone(),
            column(1)?,
            text("g"),
            x,
            column(2)?,
            text("b"),
        ],
        out,
    )?;
    Ok(Vec::new())
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_indexed_cmap` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_indexed_cmap, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_indexed_cmap::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_indexed_cmap::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
