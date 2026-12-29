//! `dicomreadVolume`: assemble a 4-D volume `[Rows, Columns, Samples, Slices]`
//! from a DICOM folder, file list, or `dicomCollection` table row, ordered by
//! projection along the DICOM Image Plane slice normal (PS3.3 C.7.6.2).
use super::custom_dict::Dictionary;
use crate::engine::{Engine, Value};
use crate::typed_array::{NumericClass, TypedArray, TypedData};
use crate::{Array, Matrix, Result, StructArray, TableArray};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const MAX_VOLUME_FILES: usize = 10_000;

struct SliceMeta {
    path: PathBuf,
    file_name: String,
    series_uid: Option<String>,
    ipp: Option<[f64; 3]>,
    iop: Option<[f64; 6]>,
    pixel_spacing: [f64; 2],
    slice_location: Option<f64>,
    instance_number: Option<i64>,
    rows: usize,
    cols: usize,
    samples: usize,
    frames: usize,
    normal: Option<[f64; 3]>,
    proj: Option<f64>,
}

/// Public engine entry point for `dicomreadVolume`.
pub(in crate::engine) fn run(
    engine: &mut Engine,
    args: &[Value],
    nargout: usize,
    file_limit: u64,
) -> Result<Vec<Value>> {
    if args.is_empty() {
        return Err("dicomreadVolume: Not enough input arguments.".into());
    }
    let (candidate_paths, from_folder, option_args) = resolve_source(engine, args)?;
    let make_isotropic = parse_options(engine, option_args)?;
    if candidate_paths.is_empty() {
        return Err("dicomreadVolume: no DICOM files found in source".into());
    }
    if candidate_paths.len() > MAX_VOLUME_FILES {
        return Err(format!(
            "dicomreadVolume: source exceeds the {MAX_VOLUME_FILES}-file limit"
        ));
    }

    let dictionary = engine.ext_ref::<super::custom_dict::Dictionary>().clone();
    let mut slices = Vec::with_capacity(candidate_paths.len());
    for path in candidate_paths {
        crate::dsp::check_cancel(&engine.cancel)?;
        let info_val = match super::info(engine, &path, file_limit, &dictionary) {
            Ok(v) => v,
            Err(e) if from_folder => {
                let _ = e;
                continue;
            }
            Err(e) => {
                return Err(e.replace("dicominfo:", "dicomreadVolume:"));
            }
        };
        let Value::Container(Array::Struct(info)) = info_val else {
            return Err("dicomreadVolume: failed to parse DICOM metadata".into());
        };
        let rows = struct_usize(&info, "Rows");
        let cols = struct_usize(&info, "Columns");
        if rows.is_none() || cols.is_none() {
            if from_folder {
                continue;
            }
            return Err(format!(
                "dicomreadVolume: file '{}' does not contain image pixel dimensions",
                path.display()
            ));
        }
        let rows = rows.unwrap();
        let cols = cols.unwrap();
        if rows == 0 || cols == 0 {
            return Err("dicomreadVolume: image dimensions must be positive".into());
        }
        let samples = struct_usize(&info, "SamplesPerPixel").unwrap_or(1).max(1);
        let frames = struct_usize(&info, "NumberOfFrames").unwrap_or(1).max(1);
        let series_uid = struct_text(&info, "SeriesInstanceUID", &engine.cancel);
        let ipp = struct_f64_vec(&info, "ImagePositionPatient").and_then(|v| {
            if v.len() >= 3 {
                Some([v[0], v[1], v[2]])
            } else {
                None
            }
        });
        let iop = struct_f64_vec(&info, "ImageOrientationPatient").and_then(|v| {
            if v.len() >= 6 {
                Some([v[0], v[1], v[2], v[3], v[4], v[5]])
            } else {
                None
            }
        });
        let pixel_spacing = struct_f64_vec(&info, "PixelSpacing")
            .and_then(|v| {
                if v.len() >= 2 && v[0].is_finite() && v[1].is_finite() {
                    Some([v[0], v[1]])
                } else {
                    None
                }
            })
            .unwrap_or([1.0, 1.0]);
        let slice_location = struct_f64(&info, "SliceLocation");
        let instance_number = struct_f64(&info, "InstanceNumber").map(|x| x.round() as i64);

        let normal = iop.and_then(slice_normal);
        let proj = match (ipp, normal) {
            (Some(p), Some(n)) => Some(dot3(p, n)),
            _ => None,
        };
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        slices.push(SliceMeta {
            path,
            file_name,
            series_uid,
            ipp,
            iop,
            pixel_spacing,
            slice_location,
            instance_number,
            rows,
            cols,
            samples,
            frames,
            normal,
            proj,
        });
    }

    if slices.is_empty() {
        return Err("dicomreadVolume: no DICOM image files found in source".into());
    }

    // Validate consistent SeriesInstanceUID and image geometry.
    validate_consistency(&slices)?;

    // Sort slices by projection along slice normal (ascending), then SliceLocation,
    // then InstanceNumber, then filename.
    slices.sort_by(|a, b| {
        let proj_cmp = match (a.proj, b.proj) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        proj_cmp
            .then_with(|| match (a.slice_location, b.slice_location) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.instance_number.cmp(&b.instance_number))
            .then_with(|| a.file_name.cmp(&b.file_name))
    });

    // Decode pixels and assemble 4-D volume [Rows, Cols, Samples, NumSlices].
    let (mut volume, mut positions, mut spacings, mut orientations, mut num_slices) =
        assemble_volume(engine, &slices, file_limit, &dictionary)?;

    let dim = primary_stack_dim(&slices, &positions);

    if make_isotropic && num_slices >= 2 {
        let projs: Vec<f64> = slices.iter().filter_map(|s| s.proj).collect();
        if projs.len() == num_slices {
            let (iso_vol, iso_pos, iso_sp, iso_ori, iso_n) = resample_isotropic(
                engine,
                &volume,
                &positions,
                &spacings,
                &orientations,
                &projs,
                num_slices,
            )?;
            volume = iso_vol;
            positions = iso_pos;
            spacings = iso_sp;
            orientations = iso_ori;
            num_slices = iso_n;
        }
    }

    let v_val = Value::Container(Array::Typed(volume));
    if nargout <= 1 {
        return Ok(vec![v_val]);
    }

    let spatial_val = build_spatial_struct(
        &positions,
        &spacings,
        &orientations,
        num_slices,
        &engine.cancel,
    )?;
    if nargout == 2 {
        return Ok(vec![v_val, spatial_val]);
    }

    let dim_val = Value::Matrix(Matrix::scalar(dim as f64));
    Ok(vec![v_val, spatial_val, dim_val])
}

fn resolve_source<'a>(
    engine: &Engine,
    args: &'a [Value],
) -> Result<(Vec<PathBuf>, bool, &'a [Value])> {
    match &args[0] {
        Value::Container(Array::Table(table)) => {
            let (selector, opt_args) = match args.len() {
                1 => (None, &args[1..]),
                2 => (Some(&args[1]), &args[2..]),
                3 => (None, &args[1..]),
                4 => (Some(&args[1]), &args[2..]),
                _ => {
                    return Err(
                        "dicomreadVolume: too many input arguments for dicomCollection table"
                            .into(),
                    );
                }
            };
            let paths = paths_from_table(engine, table, selector)?;
            Ok((paths, false, opt_args))
        }
        Value::Container(Array::Cell(cell)) => {
            let mut paths = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                let item = cell.get_linear(i)?;
                let text = array_to_text(item.as_ref(), &engine.cancel).ok_or(
                    "dicomreadVolume: cell array elements must be character vectors or string scalars",
                )?;
                paths.push(resolve_path(engine, &text)?);
            }
            Ok((paths, false, &args[1..]))
        }
        Value::Container(Array::Str(s)) => {
            if s.len() == 1 {
                let text = s.data()[0]
                    .as_ref()
                    .ok_or("dicomreadVolume: source string cannot be missing")?;
                let (paths, from_folder) = resolve_single_path(engine, text)?;
                Ok((paths, from_folder, &args[1..]))
            } else {
                let mut paths = Vec::with_capacity(s.len());
                for item in s.data() {
                    let text = item
                        .as_ref()
                        .ok_or("dicomreadVolume: file list cannot contain missing strings")?;
                    paths.push(resolve_path(engine, text)?);
                }
                Ok((paths, false, &args[1..]))
            }
        }
        other => {
            let text = value_to_text(engine, other).ok_or(
                "dicomreadVolume: source must be a folder name, file list, or dicomCollection table",
            )?;
            let (paths, from_folder) = resolve_single_path(engine, &text)?;
            Ok((paths, from_folder, &args[1..]))
        }
    }
}

fn resolve_single_path(engine: &Engine, text: &str) -> Result<(Vec<PathBuf>, bool)> {
    let path = resolve_path(engine, text)?;
    let meta = std::fs::metadata(&path)
        .map_err(|e| format!("dicomreadVolume: cannot access '{}': {e}", path.display()))?;
    if meta.is_dir() {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&path).map_err(|e| {
            format!(
                "dicomreadVolume: cannot read folder '{}': {e}",
                path.display()
            )
        })? {
            crate::dsp::check_cancel(&engine.cancel)?;
            let entry = entry.map_err(|e| format!("dicomreadVolume: {e}"))?;
            let p = entry.path();
            if p.is_file() {
                entries.push(p);
                if entries.len() > MAX_VOLUME_FILES {
                    return Err(format!(
                        "dicomreadVolume: folder exceeds the {MAX_VOLUME_FILES}-file limit"
                    ));
                }
            }
        }
        entries.sort();
        Ok((entries, true))
    } else if meta.is_file() {
        Ok((vec![path], false))
    } else {
        Err(format!(
            "dicomreadVolume: '{}' is not a regular file or folder",
            path.display()
        ))
    }
}

fn resolve_path(engine: &Engine, text: &str) -> Result<PathBuf> {
    if text.is_empty() || text.len() > 32768 || text.contains('\0') {
        return Err("dicomreadVolume: invalid file or folder path".into());
    }
    engine.file_path(text, "")
}

fn paths_from_table(
    engine: &Engine,
    table: &TableArray,
    selector: Option<&Value>,
) -> Result<Vec<PathBuf>> {
    if table.height() == 0 {
        return Err("dicomreadVolume: dicomCollection table is empty".into());
    }
    let row_idx = match selector {
        None => {
            if table.height() != 1 {
                return Err(
                    "dicomreadVolume: table must contain a single row when seriesName is omitted"
                        .into(),
                );
            }
            0
        }
        Some(sel) => {
            if let Some(name) = value_to_text(engine, sel) {
                let row_names = table
                    .row_names()
                    .ok_or("dicomreadVolume: table has no RowNames to match seriesName")?;
                row_names.iter().position(|r| r == &name).ok_or_else(|| {
                    format!("dicomreadVolume: seriesName '{name}' not found in table RowNames")
                })?
            } else if let Some(idx) = value_to_scalar(sel) {
                if !idx.is_finite()
                    || idx.fract() != 0.0
                    || idx < 1.0
                    || idx > table.height() as f64
                {
                    return Err(format!(
                        "dicomreadVolume: series index must be an integer between 1 and {}",
                        table.height()
                    ));
                }
                (idx as usize) - 1
            } else {
                return Err(
                    "dicomreadVolume: seriesName must be a row name or positive integer index"
                        .into(),
                );
            }
        }
    };

    let col_idx = table
        .index_of("Filenames")
        .ok_or("dicomreadVolume: table is missing the 'Filenames' variable")?;
    let col = table.column(col_idx);
    let mut raw_paths = Vec::new();
    match col {
        Array::Cell(cell) => {
            let entry = cell.get_linear(row_idx)?;
            extract_paths_from_array(entry.as_ref(), &engine.cancel, &mut raw_paths)?;
        }
        Array::Str(s) => {
            let text = s
                .data()
                .get(row_idx)
                .and_then(|o| o.as_ref())
                .ok_or("dicomreadVolume: missing filename in table")?;
            raw_paths.push(text.to_string());
        }
        _ => {
            return Err(
                "dicomreadVolume: Filenames column must contain string or cell paths".into(),
            );
        }
    }
    if raw_paths.is_empty() {
        return Err("dicomreadVolume: selected series has no filenames".into());
    }
    raw_paths.iter().map(|p| resolve_path(engine, p)).collect()
}

fn extract_paths_from_array(arr: &Array, cancel: &AtomicBool, out: &mut Vec<String>) -> Result<()> {
    match arr {
        Array::Str(s) => {
            for item in s.data() {
                let text = item
                    .as_ref()
                    .ok_or("dicomreadVolume: Filenames entry contains a missing string")?;
                out.push(text.to_string());
            }
            Ok(())
        }
        Array::Character(c) if c.is_text_row() => {
            out.push(c.to_utf8(cancel)?);
            Ok(())
        }
        Array::Cell(cell) => {
            for i in 0..cell.len() {
                let item = cell.get_linear(i)?;
                let text = array_to_text(item.as_ref(), cancel).ok_or(
                    "dicomreadVolume: Filenames cell must hold character vectors or strings",
                )?;
                out.push(text);
            }
            Ok(())
        }
        _ => Err(
            "dicomreadVolume: Filenames entry must be a string array or cell array of paths".into(),
        ),
    }
}

fn parse_options(engine: &Engine, args: &[Value]) -> Result<bool> {
    if args.is_empty() {
        return Ok(false);
    }
    if !args.len().is_multiple_of(2) {
        return Err("dicomreadVolume: optional arguments must be name/value pairs".into());
    }
    let mut make_isotropic: Option<bool> = None;
    for pair in args.as_chunks::<2>().0 {
        let key = value_to_text(engine, &pair[0])
            .ok_or("dicomreadVolume: option name must be a character vector or string scalar")?;
        if key.eq_ignore_ascii_case("MakeIsotropic") {
            if make_isotropic.is_some() {
                return Err("dicomreadVolume: duplicate option 'MakeIsotropic'".into());
            }
            let flag = match &pair[1] {
                Value::Logical(m) if m.len() == 1 => m.data()[0] != 0,
                Value::Matrix(m) if m.len() == 1 && matches!(m.data()[0], 0.0 | 1.0) => {
                    m.data()[0] == 1.0
                }
                _ => {
                    return Err("dicomreadVolume: MakeIsotropic must be a logical scalar".into());
                }
            };
            make_isotropic = Some(flag);
        } else {
            return Err(format!(
                "dicomreadVolume: unknown option '{key}'; supported option is 'MakeIsotropic'"
            ));
        }
    }
    Ok(make_isotropic.unwrap_or(false))
}

fn validate_consistency(slices: &[SliceMeta]) -> Result<()> {
    let first = &slices[0];
    if slices.len() > 1 && slices.iter().any(|s| s.frames > 1) {
        return Err(
            "dicomreadVolume: cannot combine multi-frame files with multiple slice files".into(),
        );
    }
    for s in &slices[1..] {
        if let (Some(u0), Some(u1)) = (&first.series_uid, &s.series_uid)
            && !u0.is_empty()
            && !u1.is_empty()
            && u0 != u1
        {
            return Err(
                "dicomreadVolume: files belong to multiple DICOM series (SeriesInstanceUID mismatch)"
                    .into(),
            );
        }
        if s.rows != first.rows || s.cols != first.cols || s.samples != first.samples {
            return Err(format!(
                "dicomreadVolume: slices have inconsistent image sizes ({}x{}x{} vs {}x{}x{})",
                first.rows, first.cols, first.samples, s.rows, s.cols, s.samples
            ));
        }
    }
    Ok(())
}

/// Volume, per-slice positions, pixel spacings, orientations and slice count.
type VolumeParts = (
    TypedArray,
    Vec<[f64; 3]>,
    Vec<[f64; 2]>,
    Vec<[f64; 6]>,
    usize,
);

fn assemble_volume(
    engine: &mut Engine,
    slices: &[SliceMeta],
    file_limit: u64,
    dictionary: &Dictionary,
) -> Result<VolumeParts> {
    // Special case: single multi-frame DICOM file.
    if slices.len() == 1 && slices[0].frames > 1 {
        let s = &slices[0];
        let val = super::read(engine, &s.path, file_limit, dictionary).map_err(|e| {
            e.replace("dicominfo:", "dicomreadVolume:")
                .replace("dicomread:", "dicomreadVolume:")
        })?;
        let Value::Container(Array::Typed(arr)) = val else {
            return Err("dicomreadVolume: decoded pixel data is not a typed numeric array".into());
        };
        let n = s.frames;
        let vol = arr.with_dims(&[s.rows, s.cols, s.samples, n])?;
        let pos = vec![s.ipp.unwrap_or([0.0, 0.0, 0.0]); n];
        let sp = vec![s.pixel_spacing; n];
        let ori = vec![s.iop.unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]); n];
        return Ok((vol, pos, sp, ori, n));
    }

    let first = &slices[0];
    let rows = first.rows;
    let cols = first.cols;
    let samples = first.samples;
    let num_slices = slices.len();
    let slice_elems = rows
        .checked_mul(cols)
        .and_then(|n| n.checked_mul(samples))
        .ok_or("dicomreadVolume: volume dimensions overflow")?;
    let total_elems = slice_elems
        .checked_mul(num_slices)
        .ok_or("dicomreadVolume: volume dimensions overflow")?;
    let max_elements = crate::engine::limits::memory_units(&engine.limits);
    if total_elems > max_elements {
        return Err("dicomreadVolume: volume exceeds memory/output limit".into());
    }
    engine.charge(total_elems)?;

    let mut decoded_slices: Vec<TypedArray> = Vec::with_capacity(num_slices);
    let mut expected_class: Option<NumericClass> = None;
    for s in slices {
        crate::dsp::check_cancel(&engine.cancel)?;
        let val = super::read(engine, &s.path, file_limit, dictionary).map_err(|e| {
            e.replace("dicominfo:", "dicomreadVolume:")
                .replace("dicomread:", "dicomreadVolume:")
        })?;
        let Value::Container(Array::Typed(arr)) = val else {
            return Err("dicomreadVolume: decoded pixel data is not a typed numeric array".into());
        };
        if arr.len() != slice_elems {
            return Err(
                "dicomreadVolume: decoded slice element count does not match header".into(),
            );
        }
        match expected_class {
            None => expected_class = Some(arr.class()),
            Some(c) if c != arr.class() => {
                return Err(format!(
                    "dicomreadVolume: slices have inconsistent pixel data classes ({} vs {})",
                    c.name(),
                    arr.class().name()
                ));
            }
            _ => {}
        }
        decoded_slices.push(arr);
    }

    let class = expected_class.ok_or("dicomreadVolume: no slices decoded")?;
    let data = concat_typed_slices(class, &decoded_slices, total_elems)?;
    let vol = TypedArray::checked(rows, cols * samples * num_slices, data)?
        .with_dims(&[rows, cols, samples, num_slices])?;

    let positions: Vec<[f64; 3]> = slices
        .iter()
        .map(|s| s.ipp.unwrap_or([f64::NAN, f64::NAN, f64::NAN]))
        .collect();
    let spacings: Vec<[f64; 2]> = slices.iter().map(|s| s.pixel_spacing).collect();
    let orientations: Vec<[f64; 6]> = slices
        .iter()
        .map(|s| s.iop.unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]))
        .collect();

    Ok((vol, positions, spacings, orientations, num_slices))
}

fn concat_typed_slices(
    class: NumericClass,
    slices: &[TypedArray],
    total_elems: usize,
) -> Result<TypedData> {
    macro_rules! concat_variant {
        ($variant:ident, $ty:ty) => {{
            let mut out: Vec<$ty> = Vec::new();
            out.try_reserve_exact(total_elems)
                .map_err(|_| "dicomreadVolume: unable to allocate volume")?;
            for s in slices {
                let TypedData::$variant(d) = s.data() else {
                    return Err("dicomreadVolume: inconsistent slice storage".into());
                };
                out.extend_from_slice(d);
            }
            Ok(TypedData::$variant(Arc::new(out)))
        }};
    }
    match class {
        NumericClass::Int8 => concat_variant!(Int8, i8),
        NumericClass::Uint8 => concat_variant!(Uint8, u8),
        NumericClass::Int16 => concat_variant!(Int16, i16),
        NumericClass::Uint16 => concat_variant!(Uint16, u16),
        NumericClass::Int32 => concat_variant!(Int32, i32),
        NumericClass::Uint32 => concat_variant!(Uint32, u32),
        NumericClass::Int64 => concat_variant!(Int64, i64),
        NumericClass::Uint64 => concat_variant!(Uint64, u64),
        NumericClass::Single => concat_variant!(Single, f32),
    }
}

fn checked_scaled_dim(extent: f64, min_steps: usize, max_elements: usize) -> Result<usize> {
    if !extent.is_finite() || extent < 0.0 {
        return Err("dicomreadVolume: isotropic volume dimensions overflow".into());
    }
    let rounded = extent.round();
    if !rounded.is_finite() || rounded >= (max_elements as f64) {
        return Err("dicomreadVolume: isotropic volume exceeds memory/output limit".into());
    }
    let steps = (rounded as usize).max(min_steps);
    let dim = steps
        .checked_add(1)
        .ok_or("dicomreadVolume: isotropic volume dimensions overflow")?;
    if dim > max_elements {
        return Err("dicomreadVolume: isotropic volume exceeds memory/output limit".into());
    }
    Ok(dim)
}

fn resample_isotropic(
    engine: &mut Engine,
    volume: &TypedArray,
    positions: &[[f64; 3]],
    spacings: &[[f64; 2]],
    orientations: &[[f64; 6]],
    projs: &[f64],
    num_slices: usize,
) -> Result<VolumeParts> {
    let dims = volume.dims();
    let rows = dims[0];
    let cols = dims[1];
    let samples = dims.get(2).copied().unwrap_or(1);

    // These projections are sorted along the slice normal, which may point
    // toward decreasing patient coordinates. Each plane needs a unique position.
    let mut dzs: Vec<f64> = projs.windows(2).map(|w| w[1] - w[0]).collect();
    if dzs.iter().any(|&d| !d.is_finite() || d <= 0.0) {
        return Err(
            "dicomreadVolume: MakeIsotropic requires finite, distinct slice positions".into(),
        );
    }
    dzs.sort_by(f64::total_cmp);
    let dz = dzs[dzs.len() / 2];
    let dy = spacings[0][0];
    let dx = spacings[0][1];
    if !(dx.is_finite() && dy.is_finite() && dx > 0.0 && dy > 0.0) {
        return Err(
            "dicomreadVolume: MakeIsotropic requires finite positive pixel and slice spacing"
                .into(),
        );
    }
    let max_elements = crate::engine::limits::memory_units(&engine.limits);
    let target = dx.min(dy).min(dz);
    let new_rows = if (dy - target).abs() <= 1e-9 * target {
        rows
    } else {
        checked_scaled_dim(
            (rows.saturating_sub(1)) as f64 * dy / target,
            0,
            max_elements,
        )?
    };
    let new_cols = if (dx - target).abs() <= 1e-9 * target {
        cols
    } else {
        checked_scaled_dim(
            (cols.saturating_sub(1)) as f64 * dx / target,
            0,
            max_elements,
        )?
    };
    // The median gap helps select a resolution, but only the full physical
    // extent determines how many intervals fit between the two end planes.
    let total_z = projs[num_slices - 1] - projs[0];
    let new_slices = checked_scaled_dim(total_z / target, 1, max_elements)?;

    if new_rows == rows
        && new_cols == cols
        && new_slices == num_slices
        && dzs.iter().all(|&d| (d - dz).abs() <= 1e-9 * dz)
    {
        return Ok((
            volume.clone(),
            positions.to_vec(),
            spacings.to_vec(),
            orientations.to_vec(),
            num_slices,
        ));
    }

    let total_elems = new_rows
        .checked_mul(new_cols)
        .and_then(|n| n.checked_mul(samples))
        .and_then(|n| n.checked_mul(new_slices))
        .ok_or("dicomreadVolume: isotropic volume dimensions overflow")?;
    // Even one-pixel slices need 3 position, 2 spacing and 6 orientation values.
    if total_elems > max_elements || new_slices > max_elements / 11 {
        return Err("dicomreadVolume: isotropic volume exceeds memory/output limit".into());
    }
    engine.charge(total_elems)?;

    let src = volume.to_f64_vec()?;
    let idx = |r: usize, c: usize, s: usize, z: usize| -> f64 {
        src[r + rows * (c + cols * (s + samples * z))]
    };

    let mut out_vals = Vec::new();
    out_vals
        .try_reserve_exact(total_elems)
        .map_err(|_| "dicomreadVolume: unable to allocate isotropic volume")?;

    let z_step = total_z / (new_slices - 1) as f64;
    let c_scale = if new_cols > 1 {
        (cols - 1) as f64 / (new_cols - 1) as f64
    } else {
        0.0
    };
    let r_scale = if new_rows > 1 {
        (rows - 1) as f64 / (new_rows - 1) as f64
    } else {
        0.0
    };

    // Both grids advance in projection order. Walk the source intervals once
    // and use the same local weights for the pixels and their patient origins.
    let mut new_pos = Vec::with_capacity(new_slices);
    let mut z0 = 0;
    for nz in 0..new_slices {
        crate::dsp::check_cancel(&engine.cancel)?;
        let projection = if nz == new_slices - 1 {
            projs[num_slices - 1]
        } else {
            projs[0] + nz as f64 * z_step
        };
        while z0 + 2 < num_slices && projs[z0 + 1] < projection {
            z0 += 1;
        }
        let z1 = z0 + 1;
        let wz = ((projection - projs[z0]) / (projs[z1] - projs[z0])).clamp(0.0, 1.0);
        new_pos.push(std::array::from_fn(|axis| {
            positions[z0][axis] * (1.0 - wz) + positions[z1][axis] * wz
        }));
        if new_rows == rows && new_cols == cols {
            let plane_len = rows * cols * samples;
            let lower = &src[z0 * plane_len..z1 * plane_len];
            let upper = &src[z1 * plane_len..(z1 + 1) * plane_len];
            for (a, b) in lower.chunks(8192).zip(upper.chunks(8192)) {
                crate::dsp::check_cancel(&engine.cancel)?;
                out_vals.extend(a.iter().zip(b).map(|(x, y)| x * (1.0 - wz) + y * wz));
            }
            continue;
        }
        for s in 0..samples {
            for nc in 0..new_cols {
                let fc = (nc as f64) * c_scale;
                let c0 = (fc.floor() as usize).min(cols - 1);
                let c1 = (c0 + 1).min(cols - 1);
                let wc = fc - (c0 as f64);
                for nr in 0..new_rows {
                    if nr.is_multiple_of(8192) {
                        crate::dsp::check_cancel(&engine.cancel)?;
                    }
                    let fr = (nr as f64) * r_scale;
                    let r0 = (fr.floor() as usize).min(rows - 1);
                    let r1 = (r0 + 1).min(rows - 1);
                    let wr = fr - (r0 as f64);

                    let v000 = idx(r0, c0, s, z0);
                    let v100 = idx(r1, c0, s, z0);
                    let v010 = idx(r0, c1, s, z0);
                    let v110 = idx(r1, c1, s, z0);
                    let v001 = idx(r0, c0, s, z1);
                    let v101 = idx(r1, c0, s, z1);
                    let v011 = idx(r0, c1, s, z1);
                    let v111 = idx(r1, c1, s, z1);

                    let v00 = v000 * (1.0 - wr) + v100 * wr;
                    let v10 = v010 * (1.0 - wr) + v110 * wr;
                    let v01 = v001 * (1.0 - wr) + v101 * wr;
                    let v11 = v011 * (1.0 - wr) + v111 * wr;

                    let v0 = v00 * (1.0 - wc) + v10 * wc;
                    let v1 = v01 * (1.0 - wc) + v11 * wc;
                    out_vals.push(v0 * (1.0 - wz) + v1 * wz);
                }
            }
        }
    }

    let resampled = TypedArray::from_reals(
        volume.class(),
        new_rows,
        new_cols * samples * new_slices,
        out_vals.into_iter(),
    )?
    .with_dims(&[new_rows, new_cols, samples, new_slices])?;

    let new_sp = vec![[target, target]; new_slices];
    let new_ori = vec![orientations[0]; new_slices];

    Ok((resampled, new_pos, new_sp, new_ori, new_slices))
}

fn build_spatial_struct(
    positions: &[[f64; 3]],
    spacings: &[[f64; 2]],
    orientations: &[[f64; 6]],
    num_slices: usize,
    cancel: &AtomicBool,
) -> Result<Value> {
    // PatientPositions: num_slices x 3 (column-major)
    let mut pos_data = Vec::with_capacity(num_slices * 3);
    for col in 0..3 {
        for p in positions {
            pos_data.push(p[col]);
        }
    }
    let pos_mat = Matrix::from_column_vec(num_slices, 3, pos_data)?;

    // PixelSpacings: num_slices x 2 (column-major)
    let mut sp_data = Vec::with_capacity(num_slices * 2);
    for col in 0..2 {
        for s in spacings {
            sp_data.push(s[col]);
        }
    }
    let sp_mat = Matrix::from_column_vec(num_slices, 2, sp_data)?;

    // PatientOrientations: 2 x 3 x num_slices (column-major: per slice [rx, cx, ry, cy, rz, cz])
    let mut ori_data = Vec::with_capacity(6 * num_slices);
    for o in orientations {
        ori_data.push(o[0]); // (0,0) = rx
        ori_data.push(o[3]); // (1,0) = cx
        ori_data.push(o[1]); // (0,1) = ry
        ori_data.push(o[4]); // (1,1) = cy
        ori_data.push(o[2]); // (0,2) = rz
        ori_data.push(o[5]); // (1,2) = cz
    }
    let ori_mat =
        Matrix::from_column_vec(2, 3 * num_slices, ori_data)?.with_dims(&[2, 3, num_slices])?;

    let names = vec![
        "PatientPositions".to_owned(),
        "PixelSpacings".to_owned(),
        "PatientOrientations".to_owned(),
    ];
    let values = vec![
        Arc::new(Array::Numeric(pos_mat)),
        Arc::new(Array::Numeric(sp_mat)),
        Arc::new(Array::Numeric(ori_mat)),
    ];
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, values, cancel,
    )?)))
}

fn primary_stack_dim(slices: &[SliceMeta], positions: &[[f64; 3]]) -> usize {
    if let Some(n) = slices[0].normal {
        let ax = n[0].abs();
        let ay = n[1].abs();
        let az = n[2].abs();
        if ax >= ay && ax >= az {
            return 1;
        } else if ay >= az {
            return 2;
        } else {
            return 3;
        }
    }
    if positions.len() >= 2 {
        let mut ranges = [0.0f64; 3];
        for axis in 0..3 {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for p in positions {
                if p[axis].is_finite() {
                    lo = lo.min(p[axis]);
                    hi = hi.max(p[axis]);
                }
            }
            if lo.is_finite() && hi.is_finite() {
                ranges[axis] = hi - lo;
            }
        }
        if ranges[0] >= ranges[1] && ranges[0] >= ranges[2] {
            return 1;
        } else if ranges[1] >= ranges[2] {
            return 2;
        }
    }
    3
}

fn slice_normal(iop: [f64; 6]) -> Option<[f64; 3]> {
    let r = [iop[0], iop[1], iop[2]];
    let c = [iop[3], iop[4], iop[5]];
    let n = [
        r[1] * c[2] - r[2] * c[1],
        r[2] * c[0] - r[0] * c[2],
        r[0] * c[1] - r[1] * c[0],
    ];
    let norm = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if norm.is_finite() && norm > 1e-12 {
        Some([n[0] / norm, n[1] / norm, n[2] / norm])
    } else {
        None
    }
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn struct_f64(s: &StructArray, name: &str) -> Option<f64> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    match arr.as_ref() {
        Array::Numeric(m) if m.len() == 1 => Some(m.data()[0]),
        Array::Typed(t) if t.len() == 1 => Some(t.real(0)),
        _ => None,
    }
}

fn struct_usize(s: &StructArray, name: &str) -> Option<usize> {
    let v = struct_f64(s, name)?;
    if v.is_finite() && v >= 0.0 && v.fract() == 0.0 {
        Some(v as usize)
    } else {
        None
    }
}

fn struct_f64_vec(s: &StructArray, name: &str) -> Option<Vec<f64>> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    match arr.as_ref() {
        Array::Numeric(m) if !m.is_empty() => Some(m.data().to_vec()),
        Array::Typed(t) if !t.is_empty() => t.to_f64_vec().ok(),
        _ => None,
    }
}

fn struct_text(s: &StructArray, name: &str, cancel: &AtomicBool) -> Option<String> {
    let idx = s.field_index(name)?;
    let arr = s.get(idx, 0).ok()?;
    array_to_text(arr.as_ref(), cancel)
}

fn array_to_text(arr: &Array, cancel: &AtomicBool) -> Option<String> {
    match arr {
        Array::Character(c) if c.is_text_row() => c.to_utf8(cancel).ok(),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_ref().map(|x| x.to_string()),
        _ => None,
    }
}

fn value_to_text(engine: &Engine, v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(arr) => array_to_text(arr, &engine.cancel),
        _ => None,
    }
}

fn value_to_scalar(v: &Value) -> Option<f64> {
    match v {
        Value::Matrix(m) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Numeric(m)) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Typed(t)) if t.len() == 1 => Some(t.real(0)),
        _ => None,
    }
}

// Keep `Path` imported cleanly if needed by callers.
#[allow(dead_code)]
fn _path_check(_: &Path) {}
