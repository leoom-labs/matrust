//! Image file import/export, implemented from the public MathWorks function pages:
//! hdrread, hdrwrite (Radiance RGBE), interfileinfo, interfileread (Interfile 3.3) and
//! imformats (session-scoped format registry). References: the Radiance file-format notes
//! and Walter's rgbe.c pixel convention (NumPy + OpenCV in tool/refs/image/image_hdr_interfile.py),
//! the Interfile 3.3 paper (header keys, number formats, byte order). No new crates.
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::syntax::Expr;
use crate::{Array, NumericClass, Result, TypedArray};

mod formats;
mod interfile;
mod rgbe;

pub use formats::Registry;

/// Largest .hdr file read (bytes).
const MAX_FILE: u64 = 256 * 1024 * 1024;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "hdrread" | "hdrwrite" | "interfileinfo" | "interfileread" | "imformats"
    )
}

/// Bare `imformats` / `imformats()` statements print the registry table (no output).
pub fn statement(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) if name == "imformats" => Some(name),
        Expr::Call(name, args) if name == "imformats" && args.is_empty() => Some(name),
        _ => None,
    }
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
    let value = match name {
        "hdrread" => hdr_read(e, a)?,
        "hdrwrite" => {
            hdr_write(e, a)?;
            Value::Void
        }
        "interfileinfo" => interfile::info(e, a, out)?,
        "interfileread" => interfile::read(e, a)?,
        "imformats" => formats::call(e, a, count, out)?,
        _ => return Err(format!("{name}: not an image file function")),
    };
    Ok(vec![value])
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(64) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

fn hdr_read(e: &Engine, a: &[Value]) -> Result<Value> {
    let [file] = a else {
        return Err("hdrread: expected one input argument, hdrread(filename)".into());
    };
    let name = basic::text(e, file)
        .ok_or("hdrread: FILENAME must be a character vector or string scalar")?;
    let path = e.files_read_path(&name, "")?;
    if !path.is_file() {
        return Err(format!("hdrread: file \"{}\" does not exist", clip(&name)));
    }
    let bytes = super::files_more::fl2_read_limited(&path, MAX_FILE)
        .map_err(|err| format!("hdrread: {err}"))?;
    let (rows, cols) = rgbe::size(&bytes)?;
    basic::admit("hdrread", rows, cols, 3)?;
    // The f32 image plus the f64 copy made for the typed array.
    super::image_color::bounded(e, "hdrread", rows * cols * 3, 2)?;
    let mut check = || e.check_cancel();
    let d = rgbe::decode(&bytes, &mut check)?;
    Ok(Value::Container(Array::Typed(
        TypedArray::from_reals(
            NumericClass::Single,
            d.rows,
            d.cols * 3,
            d.data.iter().map(|&x| f64::from(x)),
        )?
        .with_dims(&[d.rows, d.cols, 3])?,
    )))
}

fn hdr_write(e: &Engine, a: &[Value]) -> Result<()> {
    let [hdr, file] = a else {
        return Err("hdrwrite: expected two input arguments, hdrwrite(hdr, filename)".into());
    };
    let floating = matches!(hdr, Value::Matrix(_) | Value::Container(Array::Numeric(_)))
        || matches!(hdr, Value::Container(Array::Typed(t)) if t.class() == NumericClass::Single);
    if !floating {
        return Err("hdrwrite: HDR must be a single or double array".into());
    }
    let dims = hdr.dims();
    let [rows, cols, 3] = *dims else {
        return Err("hdrwrite: HDR must be an M-by-N-by-3 array".into());
    };
    if rows == 0 || cols == 0 {
        return Err("hdrwrite: HDR must be nonempty".into());
    }
    let name = basic::text(e, file)
        .ok_or("hdrwrite: FILENAME must be a character vector or string scalar")?;
    super::image_color::bounded(e, "hdrwrite", rows * cols * 3, 2)?;
    let img = basic::image(e, "hdrwrite", hdr)?;
    for (i, &x) in img.data.iter().enumerate() {
        if i % 65_536 == 0 {
            e.check_cancel()?;
        }
        if x < 0. || !x.is_finite() {
            return Err("hdrwrite: HDR values must be finite and nonnegative".into());
        }
        if x >= rgbe::MAX_VALUE {
            return Err(
                "hdrwrite: HDR values must be below 2^127 (about 1.7e38), the largest RGBE value"
                    .into(),
            );
        }
    }
    let path = e.file_path(&name, "")?;
    let n = rows * cols;
    let d = &img.data;
    let pixel = |r: usize, c: usize| {
        let at = c * rows + r;
        [d[at], d[n + at], d[2 * n + at]]
    };
    let mut check = || e.check_cancel();
    let bytes = rgbe::encode(rows, cols, &pixel, &mut check)?;
    crate::files::atomic_write_with_cancel(&path, &bytes, &e.cancel)
        .map_err(|err| format!("hdrwrite: {err}"))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_hdr_interfile` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_hdr_interfile};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_hdr_interfile::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        return image_hdr_interfile::call(engine, name, &values, count, out).map(Some);
    }
    Ok(None)
}
