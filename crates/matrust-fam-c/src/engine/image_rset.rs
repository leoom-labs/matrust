//! Clean-room `phantom` and `rsetwrite` implementations.
//!
//! `phantom` ellipse tables:
//! - Shepp-Logan: L. A. Shepp and B. F. Logan, "The Fourier Reconstruction of a
//!   Head Section," IEEE Transactions on Nuclear Science, vol. NS-21, no. 3,
//!   pp. 21-43, June 1974 (Table 1).
//! - Modified Shepp-Logan: P. A. Toft, "The Radon Transform - Theory and
//!   Implementation," Ph.D. thesis, Technical University of Denmark, 1996,
//!   p. 199 (higher-contrast intensity weights for visual perception).
//!
//! `rsetwrite` builds a reduced-resolution HDF5 pyramid (.rset) using the
//! engine's `h5create`/`h5write` builtins (the reader-module helpers are private).
//! Each pyramid level is stored as a chunked dataset `/L0`, `/L1`, ..., halving
//! dimensions via 2x2 box averaging (`ceil(h/2)` x `ceil(w/2)`) until
//! `min(h, w) < 2 * TILE` (`TILE = 512`).
//!
//! All working arrays are bounded by engine limits; long loops poll the engine
//! cancellation flag.

#[cfg(not(target_arch = "wasm32"))]
use super::files_more::FilesMoreExt;
use super::image_basic as basic;
#[cfg(not(target_arch = "wasm32"))]
use super::image_basic::Kind;
use super::{Engine, Execution, Value};
#[cfg(not(target_arch = "wasm32"))]
use crate::NumericClass;
#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
use crate::{Array, CharacterRow};
use crate::{Matrix, Result};

/// Default Shepp-Logan phantom image size (256 x 256).
const DEFAULT_PHANTOM_N: usize = 256;

/// Tile/chunk side length for R-Set HDF5 pyramids.
const RSET_TILE: usize = 512;

/// Maximum chunk size allowed by `crate::files::hdf5_data::h5_create` (8 MiB).
const MAX_CHUNK_BYTES: usize = 8 * 1024 * 1024;

const MAX_PHANTOM_ELLIPSES: usize = 4096;
const MAX_PHANTOM_WORK: usize = 1 << 30;

/// Original Shepp & Logan (1974), Table 1: `[A, a, b, x0, y0, phi_deg]`.
const SHEPP_LOGAN: &[[f64; 6]] = &[
    [1.0, 0.69, 0.92, 0.0, 0.0, 0.0],
    [-0.98, 0.6624, 0.8740, 0.0, -0.0184, 0.0],
    [-0.02, 0.1100, 0.3100, 0.22, 0.0, -18.0],
    [-0.02, 0.1600, 0.4100, -0.22, 0.0, 18.0],
    [0.01, 0.2100, 0.2500, 0.0, 0.35, 0.0],
    [0.01, 0.0460, 0.0460, 0.0, 0.1, 0.0],
    [0.01, 0.0460, 0.0460, 0.0, -0.1, 0.0],
    [0.01, 0.0460, 0.0230, -0.08, -0.605, 0.0],
    [0.01, 0.0230, 0.0230, 0.0, -0.606, 0.0],
    [0.01, 0.0230, 0.0460, 0.06, -0.605, 0.0],
];

/// Modified Shepp-Logan (Toft 1996, p. 199): `[A, a, b, x0, y0, phi_deg]`.
const MODIFIED_SHEPP_LOGAN: &[[f64; 6]] = &[
    [1.0, 0.69, 0.92, 0.0, 0.0, 0.0],
    [-0.8, 0.6624, 0.8740, 0.0, -0.0184, 0.0],
    [-0.2, 0.1100, 0.3100, 0.22, 0.0, -18.0],
    [-0.2, 0.1600, 0.4100, -0.22, 0.0, 18.0],
    [0.1, 0.2100, 0.2500, 0.0, 0.35, 0.0],
    [0.1, 0.0460, 0.0460, 0.0, 0.1, 0.0],
    [0.1, 0.0460, 0.0460, 0.0, -0.1, 0.0],
    [0.1, 0.0460, 0.0230, -0.08, -0.605, 0.0],
    [0.1, 0.0230, 0.0230, 0.0, -0.606, 0.0],
    [0.1, 0.0230, 0.0460, 0.06, -0.605, 0.0],
];

pub fn handles(name: &str) -> bool {
    matches!(name, "phantom" | "rsetwrite")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    match name {
        "phantom" => phantom(e, a, count),
        "rsetwrite" => {
            if cfg!(target_arch = "wasm32")
                || e.host_io
                    .as_ref()
                    .is_some_and(|host| host.lock().is_ok_and(|host| host.is_browser()))
            {
                return Err(browser_error());
            }
            rsetwrite(e, a, count, out)
        }
        _ => Err(format!("{name}: unsupported function")),
    }
}

/// Error message returned by `rsetwrite` in browser (wasm32) builds.
fn browser_error() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        super::browser::NO_FILES.into()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "Files are not available in the browser version.".into()
    }
}

fn phantom(e: &Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 2 {
        return Err("phantom: too many output arguments".into());
    }
    let (ellipses, n) = parse_phantom_args(e, a)?;
    basic::admit("phantom", n, n, 1)?;
    let scratch = n
        .saturating_mul(n)
        .saturating_add(n)
        .saturating_add(ellipses.len().saturating_mul(12))
        .saturating_mul(8);
    if scratch > super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes()) {
        return Err(super::limits::memory_error(
            &format!("phantom: the {n}-by-{n} image"),
            &e.limits,
        ));
    }
    if n.saturating_mul(n).saturating_mul(ellipses.len()) > MAX_PHANTOM_WORK {
        return Err("phantom: ellipse rasterization work limit exceeded".into());
    }

    let p = rasterize_phantom(e, &ellipses, n)?;
    let mut values = vec![Value::Matrix(p)];
    if count == 2 {
        values.push(Value::Matrix(ellipses_matrix(&ellipses)?));
    }
    Ok(values)
}

fn parse_phantom_args(e: &Engine, a: &[Value]) -> Result<(Vec<[f64; 6]>, usize)> {
    match a {
        [] => Ok((MODIFIED_SHEPP_LOGAN.to_vec(), DEFAULT_PHANTOM_N)),
        [arg] => {
            if let Some(name) = basic::text(e, arg) {
                Ok((phantom_table(&name)?, DEFAULT_PHANTOM_N))
            } else if is_scalar_value(arg) {
                let n = parse_phantom_n(arg)?;
                Ok((MODIFIED_SHEPP_LOGAN.to_vec(), n))
            } else {
                let ellipses = parse_ellipse_matrix(e, arg)?;
                Ok((ellipses, DEFAULT_PHANTOM_N))
            }
        }
        [first, second] => {
            let ellipses = if let Some(name) = basic::text(e, first) {
                phantom_table(&name)?
            } else {
                parse_ellipse_matrix(e, first)?
            };
            let n = parse_phantom_n(second)?;
            Ok((ellipses, n))
        }
        _ => Err("phantom: expected at most two input arguments".into()),
    }
}

fn phantom_table(name: &str) -> Result<Vec<[f64; 6]>> {
    match name.trim().to_ascii_lowercase().as_str() {
        "modified shepp-logan" => Ok(MODIFIED_SHEPP_LOGAN.to_vec()),
        "shepp-logan" => Ok(SHEPP_LOGAN.to_vec()),
        _ => Err(format!(
            "phantom: unknown phantom definition '{name}'; use 'Modified Shepp-Logan' or 'Shepp-Logan'"
        )),
    }
}

fn is_scalar_value(v: &Value) -> bool {
    let dims = v.dims();
    dims.len() == 2 && dims[0] == 1 && dims[1] == 1
}

fn parse_phantom_n(v: &Value) -> Result<usize> {
    if !is_scalar_value(v) {
        return Err("phantom: n must be a nonnegative integer scalar".into());
    }
    let vals =
        basic::numbers(v).ok_or_else(|| "phantom: n must be a real numeric scalar".to_owned())?;
    let x = vals[0];
    if !x.is_finite() || x < 0.0 || x.fract() != 0.0 || x > (usize::MAX as f64) {
        return Err("phantom: n must be a nonnegative integer scalar".into());
    }
    Ok(x as usize)
}

fn parse_ellipse_matrix(e: &Engine, v: &Value) -> Result<Vec<[f64; 6]>> {
    let dims = v.dims();
    if dims.len() != 2 || dims[1] != 6 {
        return Err(
            "phantom: ellipse specification E must be an M-by-6 real numeric matrix".into(),
        );
    }
    let rows = dims[0];
    if rows > MAX_PHANTOM_ELLIPSES {
        return Err("phantom: ellipse table exceeds the 4096-ellipse limit".into());
    }
    if rows.saturating_mul(96)
        > super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
    {
        return Err("phantom: ellipse table exceeds workspace memory limit".into());
    }
    let vals = basic::numbers(v).ok_or_else(|| {
        "phantom: ellipse specification E must be an M-by-6 real numeric matrix".to_owned()
    })?;
    if vals.iter().any(|x| !x.is_finite()) {
        return Err("phantom: ellipse parameters must be finite".into());
    }
    let mut out = Vec::with_capacity(rows);
    for r in 0..rows {
        if r % 256 == 0 {
            e.check_cancel()?;
        }
        let mut row = [0.0; 6];
        for c in 0..6 {
            row[c] = vals[c * rows + r];
        }
        out.push(row);
    }
    Ok(out)
}

fn ellipses_matrix(ellipses: &[[f64; 6]]) -> Result<Matrix> {
    let rows = ellipses.len();
    let mut data = Vec::with_capacity(rows * 6);
    for c in 0..6 {
        for row in ellipses {
            data.push(row[c]);
        }
    }
    Matrix::from_column_vec(rows, 6, data)
}

fn rasterize_phantom(e: &Engine, ellipses: &[[f64; 6]], n: usize) -> Result<Matrix> {
    if n == 0 {
        return Matrix::from_column_vec(0, 0, Vec::new());
    }
    let mut coords = Vec::with_capacity(n);
    if n == 1 {
        coords.push(0.0);
    } else {
        let denom = (n - 1) as f64;
        for i in 0..n {
            let v = if i == n - 1 {
                1.0
            } else {
                -1.0 + 2.0 * (i as f64) / denom
            };
            coords.push(v);
        }
    }

    let mut data = vec![0.0_f64; n * n];
    for &[amp, a, b, x0, y0, phi] in ellipses {
        if a == 0.0 || b == 0.0 || amp == 0.0 {
            continue;
        }
        let rad = phi.to_radians();
        let cos = rad.cos();
        let sin = rad.sin();
        let inv_a2 = 1.0 / (a * a);
        let inv_b2 = 1.0 / (b * b);

        for (j, &xj) in coords.iter().enumerate() {
            basic::poll_column(e, j, n)?;
            let dx = xj - x0;
            let dx_cos = dx * cos;
            let dx_nsin = -dx * sin;
            let col = &mut data[j * n..(j + 1) * n];
            for (i, &yi_neg) in coords.iter().enumerate() {
                let dy = -yi_neg - y0;
                let u = dx_cos + dy * sin;
                let v = dx_nsin + dy * cos;
                if u * u * inv_a2 + v * v * inv_b2 <= 1.0 {
                    col[i] += amp;
                }
            }
        }
    }

    Matrix::from_column_vec(n, n, data)
}

#[cfg(target_arch = "wasm32")]
fn rsetwrite(_: &mut Engine, _: &[Value], _: usize, _: &mut Execution) -> Result<Vec<Value>> {
    Err(browser_error())
}

#[cfg(not(target_arch = "wasm32"))]
fn rsetwrite(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if count > 1 {
        return Err("rsetwrite: too many output arguments".into());
    }
    let (imagefile, output_name) = parse_rsetwrite_args(e, a)?;
    let out_path = e.file_path(&output_name, "")?;

    // imread's codecs do not cover NITF; use the existing bounded NITF reader
    // for the documented filename form, without changing another dispatcher.
    let input_path = e.files_read_path(&imagefile, "")?;
    let mut signature = [0u8; 9];
    let mut input = std::fs::File::open(&input_path)
        .map_err(|err| format!("rsetwrite: cannot open '{imagefile}': {err}"))?;
    let nread = std::io::Read::read(&mut input, &mut signature)
        .map_err(|err| format!("rsetwrite: cannot read '{imagefile}': {err}"))?;
    drop(input);
    if out_path == input_path
        || (out_path.exists() && out_path.canonicalize().ok() == input_path.canonicalize().ok())
    {
        return Err("rsetwrite: input and output filenames must differ".into());
    }
    let img_val = if nread == 9 && matches!(&signature, b"NITF02.00" | b"NITF02.10" | b"NSIF01.00")
    {
        super::image_nitf::call(e, "nitfread", &[Value::Text(imagefile)], 1, out)?.remove(0)
    } else {
        e.fl2_call("imread", &[Value::Text(imagefile)], out)?
            .ok_or_else(|| "rsetwrite: imread did not return an image".to_owned())?
    };
    // Account for the decoded image, full double working copy, next level,
    // and the bounded tile copies made by the HDF5 builtins before copying.
    let dims = img_val.dims().into_owned();
    let samples = dims
        .iter()
        .try_fold(1usize, |n, &d| n.checked_mul(d))
        .ok_or("rsetwrite: image size overflows")?;
    let tile_samples = dims[0]
        .min(RSET_TILE)
        .saturating_mul(dims[1].min(RSET_TILE))
        .saturating_mul(dims.get(2).copied().unwrap_or(1));
    let scratch = samples
        .saturating_mul(24)
        .saturating_add(tile_samples.saturating_mul(64));
    if scratch > super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes()) {
        return Err("rsetwrite: workspace memory limit exceeded by image and HDF5 tiles".into());
    }
    let img = basic::image(e, "rsetwrite", &img_val)?;
    drop(img_val);
    if img.h == 0 || img.w == 0 || img.c == 0 {
        return Err("rsetwrite: input image must be nonempty".into());
    }
    let h5_class = h5_datatype(img.kind);

    #[cfg(feature = "mat-v73")]
    {
        write_rset_hdf5(e, &out_path, img.h, img.w, img.c, img.data, h5_class, out)?;
        let text = CharacterRow::from_text(&output_name, &e.cancel)?;
        Ok(vec![Value::Container(Array::Character(text))])
    }
    #[cfg(not(feature = "mat-v73"))]
    {
        let _ = (out_path, h5_class);
        Err("rsetwrite: HDF5 support is not enabled in this build".into())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_rsetwrite_args(e: &Engine, a: &[Value]) -> Result<(String, String)> {
    if a.is_empty() {
        return Err("rsetwrite: expected rsetwrite(imagefile[, outputfilename])".into());
    }
    let Some(imagefile) = basic::text(e, &a[0]).filter(|s| !s.is_empty()) else {
        return Err(
            "rsetwrite: imagefile must be a nonempty character vector or string scalar (ImageAdapter inputs are not supported)"
                .into(),
        );
    };

    let mut idx = 1usize;
    let mut output_name: Option<String> = None;
    if let Some(arg1) = a.get(1) {
        let txt = basic::text(e, arg1).ok_or_else(|| {
            "rsetwrite: outputfilename must be a nonempty character vector or string scalar"
                .to_owned()
        })?;
        if !txt.eq_ignore_ascii_case("waitbar") {
            if txt.is_empty() {
                return Err(
                    "rsetwrite: outputfilename must be a nonempty character vector or string scalar"
                        .into(),
                );
            }
            output_name = Some(txt);
            idx = 2;
        }
    }

    // Optional Name-Value pairs (currently 'WaitBar').
    let rest = &a[idx..];
    if !rest.len().is_multiple_of(2) {
        return Err("rsetwrite: optional arguments must be name-value pairs".into());
    }
    for pair in rest.as_chunks::<2>().0 {
        let key = basic::text(e, &pair[0])
            .ok_or_else(|| "rsetwrite: option name must be text".to_owned())?;
        if key.eq_ignore_ascii_case("waitbar") {
            if !is_scalar_value(&pair[1]) || basic::numbers(&pair[1]).is_none() {
                return Err("rsetwrite: WaitBar must be a logical or numeric scalar".into());
            }
        } else {
            return Err(format!("rsetwrite: unsupported option '{key}'"));
        }
    }

    let output_name = match output_name {
        Some(name) => name,
        None => {
            let stem = std::path::Path::new(&imagefile)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!("rsetwrite: cannot derive output filename from '{imagefile}'")
                })?;
            format!("{stem}.rset")
        }
    };
    Ok((imagefile, output_name))
}

#[cfg(not(target_arch = "wasm32"))]
fn h5_datatype(kind: Kind) -> &'static str {
    match kind {
        Kind::Double => "double",
        Kind::Logical => "uint8",
        Kind::Typed(class) => match class {
            NumericClass::Single => "single",
            NumericClass::Int8 => "int8",
            NumericClass::Int16 => "int16",
            NumericClass::Int32 => "int32",
            NumericClass::Int64 => "int64",
            NumericClass::Uint8 => "uint8",
            NumericClass::Uint16 => "uint16",
            NumericClass::Uint32 => "uint32",
            NumericClass::Uint64 => "uint64",
        },
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
struct RsetTempGuard(Option<std::path::PathBuf>);

#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
impl Drop for RsetTempGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
fn rset_temp_path(out_path: &std::path::Path) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = out_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let name = out_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{name}.{}.{seq}.tmp", std::process::id()))
}

#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
#[allow(clippy::too_many_arguments)] // Keeps the local writer inputs explicit at this call boundary.
fn write_rset_hdf5(
    e: &mut Engine,
    out_path: &std::path::Path,
    mut h: usize,
    mut w: usize,
    c: usize,
    mut data: Vec<f64>,
    h5_class: &str,
    out: &mut Execution,
) -> Result<()> {
    let temp_path = rset_temp_path(out_path);
    let mut guard = RsetTempGuard(Some(temp_path.clone()));

    let mut level = 0usize;
    loop {
        e.check_cancel()?;
        let ds_name = format!("/L{level}");
        let dims = if c == 1 { vec![h, w] } else { vec![h, w, c] };
        let chunk = rset_chunk_dims(h, w, c);
        let file = Value::Text(temp_path.to_string_lossy().into_owned());
        rset_h5_builtin(
            e,
            "h5create",
            vec![
                file.clone(),
                Value::Text(ds_name.clone()),
                rset_dims(&dims)?,
                Value::Text("Datatype".into()),
                Value::Text(h5_class.into()),
                Value::Text("ChunkSize".into()),
                rset_dims(&chunk)?,
                Value::Text("Deflate".into()),
                Value::Matrix(Matrix::scalar(1.0)),
            ],
            out,
        )?;

        let has_next = h.min(w) >= 2 * RSET_TILE;
        let next = if has_next {
            Some(box_decimate_2x2(e, &data, h, w, c)?)
        } else {
            None
        };

        // Hyperslab writes bound conversion scratch and poll cancellation per tile.
        for ch in 0..c {
            for col in (0..w).step_by(RSET_TILE) {
                for row in (0..h).step_by(RSET_TILE) {
                    e.check_cancel()?;
                    let (th, tw) = ((h - row).min(RSET_TILE), (w - col).min(RSET_TILE));
                    let mut tile = Vec::with_capacity(th * tw);
                    for dc in col..col + tw {
                        let start = ch * h * w + dc * h + row;
                        tile.extend_from_slice(&data[start..start + th]);
                    }
                    let (start, count) = if c == 1 {
                        (vec![row + 1, col + 1], vec![th, tw])
                    } else {
                        (vec![row + 1, col + 1, ch + 1], vec![th, tw, 1])
                    };
                    rset_h5_builtin(
                        e,
                        "h5write",
                        vec![
                            file.clone(),
                            Value::Text(ds_name.clone()),
                            Value::Matrix(Matrix::from_column_vec(th, tw, tile)?),
                            rset_dims(&start)?,
                            rset_dims(&count)?,
                        ],
                        out,
                    )?;
                }
            }
        }

        match next {
            Some((nh, nw, ndata)) => {
                h = nh;
                w = nw;
                data = ndata;
                level += 1;
            }
            None => break,
        }
    }
    std::fs::rename(&temp_path, out_path)
        .map_err(|err| format!("rsetwrite: cannot replace '{}': {err}", out_path.display()))?;
    guard.0 = None;
    Ok(())
}

#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
fn rset_dims(dims: &[usize]) -> Result<Value> {
    Matrix::from_column_vec(1, dims.len(), dims.iter().map(|&d| d as f64).collect())
        .map(Value::Matrix)
}

/// Invoke the zero-output HDF5 builtins through an isolated anonymous frame.
/// This uses their normal validation without injecting temporary caller variables
/// or changing the visibility of src/engine/readers/hdf5.rs helpers.
#[cfg(all(not(target_arch = "wasm32"), feature = "mat-v73"))]
fn rset_h5_builtin(
    e: &mut Engine,
    name: &str,
    args: Vec<Value>,
    out: &mut Execution,
) -> Result<()> {
    use crate::{
        FunctionHandle,
        syntax::{AnonymousFunction, Expr},
    };
    let params: Vec<_> = (0..args.len()).map(|i| format!("rset_arg_{i}")).collect();
    let handle = FunctionHandle::anonymous(
        std::sync::Arc::new(AnonymousFunction {
            body: Expr::Call(
                name.into(),
                params.iter().cloned().map(Expr::Name).collect(),
            ),
            params,
            text: format!("rsetwrite:{name}"),
        }),
        Vec::new(),
    );
    e.call_handle(&handle, args, 0, None, out)
        .map(|_| ())
        .map_err(|err| format!("rsetwrite: {err}"))
}

/// Chunk dimensions for an R-Set level, clamped to dataset size and the 8 MiB HDF5 chunk cap.
#[cfg_attr(
    not(all(not(target_arch = "wasm32"), feature = "mat-v73")),
    allow(dead_code)
)]
fn rset_chunk_dims(h: usize, w: usize, c: usize) -> Vec<usize> {
    let mut ch = h.clamp(1, RSET_TILE);
    let mut cw = w.clamp(1, RSET_TILE);
    if c == 1 {
        while ch.saturating_mul(cw).saturating_mul(8) > MAX_CHUNK_BYTES && (ch > 1 || cw > 1) {
            if ch >= cw {
                ch = ch.div_ceil(2);
            } else {
                cw = cw.div_ceil(2);
            }
        }
        vec![ch, cw]
    } else {
        let mut cc = c;
        while ch.saturating_mul(cw).saturating_mul(cc).saturating_mul(8) > MAX_CHUNK_BYTES {
            if cc > 1 {
                cc = 1;
            } else if ch >= cw && ch > 1 {
                ch = ch.div_ceil(2);
            } else if cw > 1 {
                cw = cw.div_ceil(2);
            } else {
                break;
            }
        }
        vec![ch, cw, cc]
    }
}

/// 2x2 box averaging decimation on column-major `h x w x c` f64 buffer.
/// Output dimensions are `ceil(h/2) x ceil(w/2) x c`; odd-sized edges average
/// the available 1x2, 2x1, or 1x1 pixels.
#[cfg_attr(
    not(all(not(target_arch = "wasm32"), feature = "mat-v73")),
    allow(dead_code)
)]
fn box_decimate_2x2(
    e: &Engine,
    src: &[f64],
    h: usize,
    w: usize,
    c: usize,
) -> Result<(usize, usize, Vec<f64>)> {
    let nh = h.div_ceil(2);
    let nw = w.div_ceil(2);
    let mut dst = vec![0.0_f64; nh * nw * c];
    let src_plane_stride = h * w;
    let dst_plane_stride = nh * nw;

    for ch in 0..c {
        let s_plane = &src[ch * src_plane_stride..(ch + 1) * src_plane_stride];
        let d_plane = &mut dst[ch * dst_plane_stride..(ch + 1) * dst_plane_stride];
        for dc in 0..nw {
            basic::poll_column(e, ch * nw + dc, nh)?;
            let sc0 = 2 * dc;
            let sc1 = sc0 + 1;
            let has_c1 = sc1 < w;
            let col0 = &s_plane[sc0 * h..(sc0 + 1) * h];
            let dst_col = &mut d_plane[dc * nh..(dc + 1) * nh];

            if has_c1 {
                let col1 = &s_plane[sc1 * h..(sc1 + 1) * h];
                let pairs = h / 2;
                for (dr, dst) in dst_col.iter_mut().enumerate().take(pairs) {
                    let sr0 = 2 * dr;
                    let sr1 = sr0 + 1;
                    *dst = 0.25 * (col0[sr0] + col0[sr1] + col1[sr0] + col1[sr1]);
                }
                if h % 2 == 1 {
                    dst_col[pairs] = 0.5 * (col0[h - 1] + col1[h - 1]);
                }
            } else {
                let pairs = h / 2;
                for (dr, dst) in dst_col.iter_mut().enumerate().take(pairs) {
                    let sr0 = 2 * dr;
                    *dst = 0.5 * (col0[sr0] + col0[sr0 + 1]);
                }
                if h % 2 == 1 {
                    dst_col[pairs] = col0[h - 1];
                }
            }
        }
    }
    Ok((nh, nw, dst))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_rset` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_rset, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_rset::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_rset::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_build_error_text_matches_no_files() {
        assert_eq!(
            browser_error(),
            "Files are not available in the browser version."
        );
    }

    #[test]
    fn chunk_dims_respect_tile_and_cap() {
        assert_eq!(rset_chunk_dims(1024, 1024, 1), vec![512, 512]);
        assert_eq!(rset_chunk_dims(200, 300, 1), vec![200, 300]);
        assert_eq!(rset_chunk_dims(1024, 1024, 3), vec![512, 512, 3]);
        assert_eq!(rset_chunk_dims(1024, 1024, 8), vec![512, 512, 1]);
    }
}
