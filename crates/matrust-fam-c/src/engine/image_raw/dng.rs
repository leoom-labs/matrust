//! DNG model: raw directory selection, the rawinfo structure and rawread
//! pixel decoding. Tag meanings follow the Adobe DNG Specification 1.4.0.0
//! (chapters 4-6), TIFF 6.0, TIFF/EP (CFA tags) and Exif 2.3.
use std::{fs::File, io::Read, path::PathBuf, sync::Arc};

use nalgebra::{Matrix3, Vector3};

use super::super::{Engine, Execution, Value, image_basic as basic, image_color};
use super::ljpeg;
use super::tiff::{self, Ifd, Tiff, Val, budget};
use crate::{Array, Matrix, Result, StringArray, StructArray, TypedArray, typed_array::TypedData};

const CFA: u32 = 32803;
const LINEAR_RAW: u32 = 34892;
/// Values larger than this are left out of the tag listings.
const MAX_LISTED: usize = 1 << 20;

/// Exif 2.3 tags listed in ExifTags.
const EXIF_TAGS: &[(u16, &str)] = &[
    (33434, "ExposureTime"),
    (33437, "FNumber"),
    (34850, "ExposureProgram"),
    (34852, "SpectralSensitivity"),
    (34855, "ISOSpeedRatings"),
    (34864, "SensitivityType"),
    (34866, "RecommendedExposureIndex"),
    (36864, "ExifVersion"),
    (36867, "DateTimeOriginal"),
    (36868, "DateTimeDigitized"),
    (37121, "ComponentsConfiguration"),
    (37122, "CompressedBitsPerPixel"),
    (37377, "ShutterSpeedValue"),
    (37378, "ApertureValue"),
    (37379, "BrightnessValue"),
    (37380, "ExposureBiasValue"),
    (37381, "MaxApertureValue"),
    (37382, "SubjectDistance"),
    (37383, "MeteringMode"),
    (37384, "LightSource"),
    (37385, "Flash"),
    (37386, "FocalLength"),
    (37500, "MakerNote"),
    (37510, "UserComment"),
    (37520, "SubsecTime"),
    (37521, "SubsecTimeOriginal"),
    (37522, "SubsecTimeDigitized"),
    (40960, "FlashpixVersion"),
    (40961, "ColorSpace"),
    (40962, "PixelXDimension"),
    (40963, "PixelYDimension"),
    (41486, "FocalPlaneXResolution"),
    (41487, "FocalPlaneYResolution"),
    (41488, "FocalPlaneResolutionUnit"),
    (41495, "SensingMethod"),
    (41728, "FileSource"),
    (41729, "SceneType"),
    (41985, "CustomRendered"),
    (41986, "ExposureMode"),
    (41987, "WhiteBalance"),
    (41988, "DigitalZoomRatio"),
    (41989, "FocalLengthIn35mmFilm"),
    (41990, "SceneCaptureType"),
    (41991, "GainControl"),
    (41992, "Contrast"),
    (41993, "Saturation"),
    (41994, "Sharpness"),
    (41996, "SubjectDistanceRange"),
    (42016, "ImageUniqueID"),
    (42032, "CameraOwnerName"),
    (42033, "BodySerialNumber"),
    (42034, "LensSpecification"),
    (42035, "LensMake"),
    (42036, "LensModel"),
    (42037, "LensSerialNumber"),
];

/// DNG 1.4.0.0 tag list (chapter 4) listed in FormatSpecificInfo.DNGTags.
const DNG_TAGS: &[(u16, &str)] = &[
    (50706, "DNGVersion"),
    (50707, "DNGBackwardVersion"),
    (50708, "UniqueCameraModel"),
    (50709, "LocalizedCameraModel"),
    (50710, "CFAPlaneColor"),
    (50711, "CFALayout"),
    (50712, "LinearizationTable"),
    (50713, "BlackLevelRepeatDim"),
    (50714, "BlackLevel"),
    (50715, "BlackLevelDeltaH"),
    (50716, "BlackLevelDeltaV"),
    (50717, "WhiteLevel"),
    (50718, "DefaultScale"),
    (50719, "DefaultCropOrigin"),
    (50720, "DefaultCropSize"),
    (50721, "ColorMatrix1"),
    (50722, "ColorMatrix2"),
    (50723, "CameraCalibration1"),
    (50724, "CameraCalibration2"),
    (50725, "ReductionMatrix1"),
    (50726, "ReductionMatrix2"),
    (50727, "AnalogBalance"),
    (50728, "AsShotNeutral"),
    (50729, "AsShotWhiteXY"),
    (50730, "BaselineExposure"),
    (50731, "BaselineNoise"),
    (50732, "BaselineSharpness"),
    (50733, "BayerGreenSplit"),
    (50734, "LinearResponseLimit"),
    (50735, "CameraSerialNumber"),
    (50736, "LensInfo"),
    (50737, "ChromaBlurRadius"),
    (50738, "AntiAliasStrength"),
    (50739, "ShadowScale"),
    (50740, "DNGPrivateData"),
    (50741, "MakerNoteSafety"),
    (50778, "CalibrationIlluminant1"),
    (50779, "CalibrationIlluminant2"),
    (50780, "BestQualityScale"),
    (50781, "RawDataUniqueID"),
    (50827, "OriginalRawFileName"),
    (50828, "OriginalRawFileData"),
    (50829, "ActiveArea"),
    (50830, "MaskedAreas"),
    (50831, "AsShotICCProfile"),
    (50832, "AsShotPreProfileMatrix"),
    (50833, "CurrentICCProfile"),
    (50834, "CurrentPreProfileMatrix"),
    (50879, "ColorimetricReference"),
    (50931, "CameraCalibrationSignature"),
    (50932, "ProfileCalibrationSignature"),
    (50933, "ExtraCameraProfiles"),
    (50934, "AsShotProfileName"),
    (50935, "NoiseReductionApplied"),
    (50936, "ProfileName"),
    (50937, "ProfileHueSatMapDims"),
    (50938, "ProfileHueSatMapData1"),
    (50939, "ProfileHueSatMapData2"),
    (50940, "ProfileToneCurve"),
    (50941, "ProfileEmbedPolicy"),
    (50942, "ProfileCopyright"),
    (50964, "ForwardMatrix1"),
    (50965, "ForwardMatrix2"),
    (50966, "PreviewApplicationName"),
    (50967, "PreviewApplicationVersion"),
    (50968, "PreviewSettingsName"),
    (50969, "PreviewSettingsDigest"),
    (50970, "PreviewColorSpace"),
    (50971, "PreviewDateTime"),
    (50972, "RawImageDigest"),
    (50973, "OriginalRawFileDigest"),
    (50974, "SubTileBlockSize"),
    (50975, "RowInterleaveFactor"),
    (50981, "ProfileLookTableDims"),
    (50982, "ProfileLookTableData"),
    (51008, "OpcodeList1"),
    (51009, "OpcodeList2"),
    (51022, "OpcodeList3"),
    (51041, "NoiseProfile"),
    (51089, "OriginalDefaultFinalSize"),
    (51090, "OriginalBestQualityFinalSize"),
    (51091, "OriginalDefaultCropSize"),
    (51107, "ProfileHueSatMapEncoding"),
    (51108, "ProfileLookTableEncoding"),
    (51109, "BaselineExposureOffset"),
    (51110, "DefaultBlackRender"),
    (51111, "NewRawImageDigest"),
    (51112, "RawToPreviewGain"),
    (51125, "DefaultUserCrop"),
];

struct Shape {
    width: usize,
    height: usize,
    bits: u32,
    samples: usize,
    compression: u32,
    photometric: u32,
    /// SampleFormat: 1 unsigned integer, 3 IEEE floating point.
    format: u32,
    repeat: (usize, usize),
    /// CFA colour codes (0 red, 1 green, 2 blue, ...), row by row.
    pattern: Vec<u8>,
    /// ActiveArea: top, left, bottom, right (bottom and right exclusive).
    active: [usize; 4],
}

pub(super) struct Dng {
    t: Tiff,
    path: PathBuf,
    ifd0: Ifd,
    raw: Ifd,
    exif: Option<Ifd>,
    shape: Shape,
}

fn first(t: &mut Tiff, e: &Engine, ifd: &Ifd, tag: u16) -> Result<Option<f64>> {
    Ok(t.nums(e, ifd, tag)?.and_then(|v| v.first().copied()))
}

fn index(x: f64) -> Option<usize> {
    (x >= 0. && x.fract() == 0. && x <= u32::MAX as f64).then_some(x as usize)
}

pub(super) fn open(e: &Engine, name: &str, v: &Value) -> Result<Dng> {
    let filename = basic::text(e, v)
        .filter(|x| !x.is_empty())
        .ok_or("filename must be a nonempty character vector or string scalar")?;
    let path = e.files_read_path(&filename, "")?;
    let stat = std::fs::metadata(&path)
        .map_err(|err| format!("unable to open file '{filename}': {err}"))?;
    if !stat.is_file() {
        return Err(format!("'{filename}' is not a regular file"));
    }
    let mut file =
        File::open(&path).map_err(|err| format!("unable to open file '{filename}': {err}"))?;
    let mut head = [0u8; 16];
    let mut n = 0;
    while n < head.len() {
        match file.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(err) => return Err(format!("unable to read file '{filename}': {err}")),
        }
    }
    let head = &head[..n];
    let extension = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let unsupported = |format: &str| {
        format!(
            "{format} files are not supported; only DNG (Digital Negative) RAW files can be read"
        )
    };
    let not_dng = |what: &str| match tiff::foreign_format(head, &extension) {
        Some(format) => unsupported(format),
        None => format!("{what}, not a DNG (Digital Negative) RAW file"),
    };
    if head.starts_with(b"II+\0") || head.starts_with(b"MM\0+") {
        return Err("BigTIFF-based RAW files are not supported".into());
    }
    // Signatures first: a Canon CR2 is a valid TIFF too.
    if let Some(format) = tiff::foreign_format(head, "") {
        return Err(unsupported(format));
    }
    if stat.len() > tiff::MAX_FILE {
        return Err("the file exceeds the 4 GiB TIFF limit".into());
    }
    let Some((mut t, start)) = Tiff::new(file, stat.len(), head) else {
        return Err(not_dng("the file has no TIFF signature"));
    };
    let dirs = t.directories(e, start)?;
    let Some(ifd0) = dirs.first().cloned() else {
        return Err("the TIFF file has no image directory".into());
    };
    if ifd0.get(50706).is_none() {
        return Err(not_dng("the file is a TIFF without a DNGVersion tag"));
    }
    // The raw image: CFA or LinearRaw photometric type, full resolution
    // (NewSubFileType bit 0 clear); failing that the largest such image.
    let mut raw: Option<(bool, f64, &Ifd)> = None;
    for ifd in &dirs {
        let photometric = first(&mut t, e, ifd, 262)?.unwrap_or(-1.);
        if photometric != f64::from(CFA) && photometric != f64::from(LINEAR_RAW) {
            continue;
        }
        let primary = first(&mut t, e, ifd, 254)?.unwrap_or(0.) as u32 & 1 == 0;
        let area =
            first(&mut t, e, ifd, 256)?.unwrap_or(0.) * first(&mut t, e, ifd, 257)?.unwrap_or(0.);
        if raw.is_none_or(|(p, a, _)| (primary, area) > (p, a) && !(p && primary)) {
            raw = Some((primary, area, ifd));
        }
    }
    let Some((_, _, raw)) = raw else {
        return Err("the DNG file has no raw (CFA or LinearRaw) image directory".into());
    };
    let raw = raw.clone();
    let shape = shape(&mut t, e, name, &raw)?;
    let exif = match first(&mut t, e, &ifd0, 34665)?.and_then(index) {
        Some(at) if at > 0 => Some(t.ifd(e, at as u32)?),
        _ => None,
    };
    Ok(Dng {
        t,
        path,
        ifd0,
        raw,
        exif,
        shape,
    })
}

fn shape(t: &mut Tiff, e: &Engine, name: &str, ifd: &Ifd) -> Result<Shape> {
    let mut one = |tag: u16, default: f64| -> Result<usize> {
        index(first(t, e, ifd, tag)?.unwrap_or(default))
            .ok_or_else(|| format!("invalid value of TIFF tag {tag}"))
    };
    let (width, height) = (one(256, 0.)?, one(257, 0.)?);
    let samples = one(277, 1.)?;
    let compression = one(259, 1.)? as u32;
    let photometric = one(262, 0.)? as u32;
    let format = one(339, 1.)? as u32;
    if width == 0 || height == 0 {
        return Err("the raw image directory has no ImageWidth or ImageLength".into());
    }
    if samples == 0 || samples > 8 {
        return Err(format!("unsupported SamplesPerPixel {samples}"));
    }
    basic::admit(name, height, width, samples)?;
    let bits = t.nums(e, ifd, 258)?.unwrap_or_else(|| vec![1.]);
    if bits.is_empty() || bits.iter().any(|&b| b != bits[0]) || !(1. ..=64.).contains(&bits[0]) {
        return Err("the raw image needs one BitsPerSample value for all samples".into());
    }
    let (mut repeat, mut pattern) = ((0, 0), Vec::new());
    if photometric == CFA {
        let dim = t.nums(e, ifd, 33421)?.unwrap_or_else(|| vec![2., 2.]);
        let colors = t.nums(e, ifd, 33422)?.unwrap_or_default();
        if let [r, c] = dim[..]
            && let (Some(r), Some(c)) = (index(r), index(c))
            && r > 0
            && c > 0
            && r.checked_mul(c) == Some(colors.len())
            && colors.iter().all(|&x| (0. ..=255.).contains(&x))
        {
            repeat = (r, c);
            pattern = colors.iter().map(|&x| x as u8).collect();
        } else {
            return Err("the CFA image has no valid CFARepeatPatternDim and CFAPattern".into());
        }
    }
    let active = match t.nums(e, ifd, 50829)? {
        None => [0, 0, height, width],
        Some(v) => match v[..] {
            [top, left, bottom, right]
                if top >= 0.
                    && left >= 0.
                    && top < bottom
                    && left < right
                    && bottom <= height as f64
                    && right <= width as f64
                    && v.iter().all(|x| x.fract() == 0.) =>
            {
                [top as usize, left as usize, bottom as usize, right as usize]
            }
            _ => return Err("invalid ActiveArea tag".into()),
        },
    };
    Ok(Shape {
        width,
        height,
        bits: bits[0] as u32,
        samples,
        compression,
        photometric,
        format,
        repeat,
        pattern,
        active,
    })
}

// ----------------------------------------------------------------- rawinfo ---

fn string(s: &str) -> Result<Array> {
    Ok(Array::Str(StringArray::scalar(s)?))
}

fn row(v: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(
        usize::from(!v.is_empty()),
        v.len(),
        v.to_vec(),
    )?))
}

fn scalar(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}

fn uint8(b: Vec<u8>) -> Result<Array> {
    Ok(Array::Typed(TypedArray::checked(
        usize::from(!b.is_empty()),
        b.len(),
        TypedData::Uint8(Arc::new(b)),
    )?))
}

fn matrix3(m: Option<Matrix3<f64>>) -> Result<Array> {
    Ok(Array::Numeric(match m {
        // nalgebra storage is column-major, like Matrix.
        Some(m) => Matrix::from_column_vec(3, 3, m.as_slice().to_vec())?,
        None => Matrix::from_column_vec(0, 0, vec![])?,
    }))
}

fn structure(e: &Engine, fields: Vec<(&str, Array)>) -> Result<Array> {
    let (names, slots): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .map(|(n, v)| (n.to_owned(), Arc::new(v)))
        .unzip();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?))
}

/// CFASensorType and CFALayout.
fn sensor(s: &Shape) -> (&'static str, String) {
    if s.photometric == CFA && s.repeat == (2, 2) {
        let mut sorted = s.pattern.clone();
        sorted.sort_unstable();
        if sorted == [0, 1, 1, 2] {
            let layout = s
                .pattern
                .iter()
                .map(|&c| "RGB".as_bytes()[usize::from(c)] as char);
            return ("Bayer", layout.collect());
        }
    }
    if s.photometric == CFA && s.repeat == (6, 6) && s.pattern.iter().all(|&c| c < 3) {
        return ("Fuji X-Trans", String::new());
    }
    ("Non-Bayer", String::new())
}

/// A value per CFA cell of a Bayer layout (R, G, B looked up by letter), or
/// the plain [R G B] triple for other sensors.
fn per_cell(layout: &str, rgb: Option<Vector3<f64>>) -> Vec<f64> {
    match rgb {
        None => vec![],
        Some(v) if layout.len() == 4 => layout
            .bytes()
            .map(|c| v["RGB".bytes().position(|x| x == c).unwrap_or(1)])
            .collect(),
        Some(v) => v.as_slice().to_vec(),
    }
}

struct Color {
    to_xyz: Option<Matrix3<f64>>,
    to_srgb: Option<Matrix3<f64>>,
    d65: Option<Vector3<f64>>,
    as_taken: Option<Vector3<f64>>,
}

/// DNG 1.4 chapter 6: XYZ to camera = AnalogBalance * CameraCalibration *
/// ColorMatrix, using the D65 calibration when there is one. The matrices
/// returned act on white-balanced camera values: the D65 multipliers scale
/// the camera response to D65 white (sRGB white, IEC 61966-2-1) to [1 1 1].
fn color(t: &mut Tiff, e: &Engine, ifd0: &Ifd, raw: &Ifd) -> Result<Color> {
    let mut get = |tag: u16, n: usize| -> Result<Option<Vec<f64>>> {
        let v = match t.nums(e, ifd0, tag)? {
            Some(v) => Some(v),
            None => t.nums(e, raw, tag)?,
        };
        Ok(v.filter(|v| v.len() == n && v.iter().all(|x| x.is_finite())))
    };
    let d65 = |v: Option<Vec<f64>>| v.is_some_and(|v| v[0] == 21.);
    let (cm1, cm2) = (get(50721, 9)?, get(50722, 9)?);
    let second = cm2.is_some() && (cm1.is_none() || (!d65(get(50778, 1)?) && d65(get(50779, 1)?)));
    let calibration = get(if second { 50724 } else { 50723 }, 9)?;
    let balance = get(50727, 3)?;
    let neutral = get(50728, 3)?;
    let white_xy = get(50729, 2)?;
    let mut out = Color {
        to_xyz: None,
        to_srgb: None,
        d65: None,
        as_taken: neutral
            .filter(|v| v.iter().all(|&x| x > 0.))
            .map(|v| Vector3::new(1. / v[0], 1. / v[1], 1. / v[2])),
    };
    let Some(cm) = (if second { cm2 } else { cm1 }) else {
        return Ok(out);
    };
    let cm = Matrix3::from_row_slice(&cm);
    let cc = calibration.map_or_else(Matrix3::identity, |v| Matrix3::from_row_slice(&v));
    let ab = balance.map_or_else(|| Vector3::repeat(1.), |v| Vector3::from_column_slice(&v));
    let m = Matrix3::from_diagonal(&ab) * cc * cm;
    let srgb = Matrix3::from_row_slice(&image_color::SRGB);
    let response = m * srgb * Vector3::repeat(1.);
    if response.iter().all(|x| x.is_finite() && x.abs() > 1e-12) {
        let gains = response.map(|x| 1. / x);
        let balanced = Matrix3::from_diagonal(&gains) * m;
        out.d65 = Some(gains);
        out.to_xyz = balanced.try_inverse();
        out.to_srgb = (balanced * srgb).try_inverse();
    }
    if out.as_taken.is_none()
        && let Some(xy) = white_xy
        && xy[1] > 0.
    {
        let camera = m * Vector3::new(xy[0] / xy[1], 1., (1. - xy[0] - xy[1]) / xy[1]);
        if camera.iter().all(|x| x.is_finite() && x.abs() > 1e-12) {
            out.as_taken = Some(camera.map(|x| camera[1] / x));
        }
    }
    Ok(out)
}

fn listed(v: Val) -> Result<Array> {
    match v {
        Val::Text(s) => string(&s),
        Val::Bytes(b) => uint8(b),
        Val::Nums(v) => row(&v),
    }
}

fn text_or_empty(t: &mut Tiff, e: &Engine, ifds: &[&Ifd], tag: u16) -> Result<Array> {
    for ifd in ifds {
        if let Some(s) = t.text(e, ifd, tag)? {
            return string(&s);
        }
    }
    string("")
}

pub(super) fn info(e: &mut Engine, d: &mut Dng, out: &mut Execution) -> Result<Value> {
    let Dng {
        t,
        path,
        ifd0,
        raw,
        exif,
        shape: s,
    } = d;
    let full = std::fs::canonicalize(&*path).unwrap_or_else(|_| path.clone());
    let full = super::super::env_files::envx_path_text(&full);
    let (sensor_type, layout) = sensor(s);
    let cfa_size = [s.height as f64, s.width as f64];
    let [top, left, bottom, right] = s.active;
    let visible = [(bottom - top) as f64, (right - left) as f64];

    // Size: the visible image is the ActiveArea; the rest is the masked frame.
    let rotation = match first(t, e, ifd0, 274)?.or(first(t, e, raw, 274)?) {
        Some(3.) => 180.,
        Some(6.) => 90.,
        Some(8.) => 270.,
        _ => 0.,
    };
    let aspect = match t.nums(e, raw, 50718)?.as_deref() {
        Some(&[h, v]) if h > 0. && v > 0. && (h / v).is_finite() => h / v,
        _ => 1.,
    };
    let mut rendered = visible;
    if aspect < 1. {
        rendered[0] = (rendered[0] / aspect).round();
    } else if aspect > 1. {
        rendered[1] = (rendered[1] * aspect).round();
    }
    if rotation == 90. || rotation == 270. {
        rendered.swap(0, 1);
    }
    let size_info = structure(
        e,
        vec![
            ("CFAImageSize", row(&cfa_size)?),
            ("VisibleImageSize", row(&visible)?),
            (
                "VisibleImageStartLocation",
                row(&[top as f64 + 1., left as f64 + 1.])?,
            ),
            ("PixelAspectRatio", scalar(aspect)),
            ("ImageRotation", scalar(rotation)),
            ("RenderedImageSize", row(&rendered)?),
        ],
    )?;

    // Colour. Levels are listed per cell of the 2-by-2 CFA block, in the
    // plane order of raw2planar, from the top-left of the visible image.
    let mut table: Vec<u16> = (0..=u16::MAX).collect();
    if let Some(v) = t.nums(e, raw, 50712)?.filter(|v| !v.is_empty()) {
        for (i, x) in table.iter_mut().enumerate() {
            *x = v[i.min(v.len() - 1)].clamp(0., 65535.) as u16;
        }
    }
    let cells = s.photometric == CFA && s.samples == 1 && s.repeat.0 <= 2 && s.repeat.1 <= 2;
    let black = {
        let dim = t.nums(e, raw, 50713)?.unwrap_or_else(|| vec![1., 1.]);
        let v = t.nums(e, raw, 50714)?.unwrap_or_default();
        match (dim.as_slice(), v.is_empty()) {
            (_, true) => vec![0.; if cells { 4 } else { s.samples }],
            (&[r, c], false)
                if cells
                    && (r == 1. || r == 2.)
                    && (c == 1. || c == 2.)
                    && v.len() == (r * c) as usize =>
            {
                let (r, c) = (r as usize, c as usize);
                (0..4).map(|k| v[(k / 2 % r) * c + k % 2 % c]).collect()
            }
            _ => v,
        }
    };
    let white = {
        let default = if s.format == 3 {
            1.
        } else {
            (2f64.powi(s.bits.min(32) as i32)) - 1.
        };
        let v = t.nums(e, raw, 50717)?.unwrap_or_default();
        match v.first() {
            Some(&x) if cells => vec![x; 4],
            Some(_) => v,
            None => vec![default; if cells { 4 } else { s.samples }],
        }
    };
    let c = color(t, e, ifd0, raw)?;
    let profile = match t.blob(e, ifd0, 50831)? {
        Some(b) => uint8(b)?,
        None => row(&[])?,
    };
    let color_info = structure(
        e,
        vec![
            (
                "LinearizationTable",
                Array::Typed(TypedArray::checked(
                    1,
                    table.len(),
                    TypedData::Uint16(Arc::new(table)),
                )?),
            ),
            ("BlackLevel", row(&black)?),
            ("WhiteLevel", row(&white)?),
            ("CameraToXYZ", matrix3(c.to_xyz)?),
            ("CameraTosRGB", matrix3(c.to_srgb)?),
            (
                "CameraAsTakenWhiteBalance",
                row(&per_cell(&layout, c.as_taken))?,
            ),
            ("D65WhiteBalance", row(&per_cell(&layout, c.d65))?),
            ("ICCProfile", profile),
        ],
    )?;

    // Exif directory.
    let mut exif_fields = Vec::new();
    if let Some(ifd) = exif.as_ref() {
        for &(tag, name) in EXIF_TAGS {
            let Some(entry) = ifd.get(tag) else {
                continue;
            };
            let value = match t.value(e, entry, MAX_LISTED)? {
                // Version fields are four ASCII digits stored as UNDEFINED.
                Some(Val::Bytes(b))
                    if matches!(tag, 36864 | 40960) && b.iter().all(u8::is_ascii_graphic) =>
                {
                    Val::Text(String::from_utf8_lossy(&b).into_owned())
                }
                Some(v) => v,
                None => continue,
            };
            exif_fields.push((name, listed(value)?));
        }
    }
    let exif_tags = structure(e, exif_fields)?;

    // Lens: Exif LensSpecification, else the DNG LensInfo tag.
    let lens = match exif.as_ref() {
        Some(ifd) => t.nums(e, ifd, 42034)?,
        None => None,
    };
    let lens = match lens {
        Some(v) => Some(v),
        None => t.nums(e, ifd0, 50736)?,
    }
    .filter(|v| v.len() == 4);
    let lens_part = |i: usize| row(&lens.as_ref().map_or(vec![], |v| vec![v[i]]));
    let exif_list: Vec<&Ifd> = exif.iter().collect();
    let focal = match exif.as_ref() {
        Some(ifd) => first(t, e, ifd, 37386)?,
        None => None,
    };
    let lens_info = structure(
        e,
        vec![
            ("LensMake", text_or_empty(t, e, &exif_list, 42035)?),
            ("LensModel", text_or_empty(t, e, &exif_list, 42036)?),
            ("LensSerialNumber", text_or_empty(t, e, &exif_list, 42037)?),
            ("FocalLength", row(&focal.map_or(vec![], |x| vec![x]))?),
            ("MinFocalLength", lens_part(0)?),
            ("MaxFocalLength", lens_part(1)?),
            ("MaxApertureAtMinFocal", lens_part(2)?),
            ("MaxApertureAtMaxFocal", lens_part(3)?),
        ],
    )?;

    // Camera, creator and file facts.
    let date = match e.envx_call("dir", &[Value::Text(full.clone())], out)? {
        Some(Value::Container(Array::Struct(listing)))
            if listing.len() == 1 && listing.field_index("date").is_some() =>
        {
            listing
                .get(listing.field_index("date").unwrap_or(0), 0)?
                .as_ref()
                .clone()
        }
        _ => string("")?,
    };
    let both = [&*ifd0, &*raw];
    let misc_info = structure(
        e,
        vec![
            ("CameraMake", text_or_empty(t, e, &both, 271)?),
            ("CameraModel", text_or_empty(t, e, &both, 272)?),
            ("UniqueCameraModel", text_or_empty(t, e, &both, 50708)?),
            ("CameraSerialNumber", text_or_empty(t, e, &both, 50735)?),
            ("Software", text_or_empty(t, e, &both, 305)?),
            ("Artist", text_or_empty(t, e, &both, 315)?),
            ("Copyright", text_or_empty(t, e, &both, 33432)?),
            ("ImageDescription", text_or_empty(t, e, &both, 270)?),
            ("DateTime", text_or_empty(t, e, &both, 306)?),
            ("FileModDate", date),
            ("FileSize", scalar(t.size as f64)),
        ],
    )?;

    let xmp = match t.blob(e, ifd0, 700)? {
        Some(b) => String::from_utf8_lossy(&b)
            .trim_end_matches('\0')
            .to_owned(),
        None => String::new(),
    };

    // Format: DNG facts and the DNG tags present in IFD 0 or the raw directory.
    let version = |v: Option<Vec<f64>>| {
        v.map(|v| {
            v.iter()
                .map(|x| format!("{x}"))
                .collect::<Vec<_>>()
                .join(".")
        })
        .unwrap_or_default()
    };
    let mut tags = Vec::new();
    for &(tag, name) in DNG_TAGS {
        let Some(entry) = ifd0.get(tag).or_else(|| raw.get(tag)) else {
            continue;
        };
        if let Some(value) = t.value(e, entry, MAX_LISTED)? {
            tags.push((name, listed(value)?));
        }
    }
    let format_info = structure(
        e,
        vec![
            ("Format", string("DNG")?),
            ("FormatVersion", string(&version(t.nums(e, ifd0, 50706)?))?),
            (
                "BackwardVersion",
                string(&version(t.nums(e, ifd0, 50707)?))?,
            ),
            (
                "ByteOrder",
                string(if t.big_endian() {
                    "big-endian"
                } else {
                    "little-endian"
                })?,
            ),
            ("Width", scalar(s.width as f64)),
            ("Height", scalar(s.height as f64)),
            ("BitsPerSample", scalar(f64::from(s.bits))),
            ("Compression", scalar(f64::from(s.compression))),
            (
                "PhotometricInterpretation",
                string(if s.photometric == CFA {
                    "CFA"
                } else {
                    "LinearRaw"
                })?,
            ),
            (
                "SampleFormat",
                string(if s.format == 3 { "IEEEFP" } else { "UInt" })?,
            ),
            ("DNGTags", structure(e, tags)?),
        ],
    )?;

    Ok(Value::Container(structure(
        e,
        vec![
            ("Filename", string(&full)?),
            ("CFASensorType", string(sensor_type)?),
            ("CFALayout", string(&layout)?),
            ("CFAImageSize", row(&cfa_size)?),
            ("SamplesPerPixel", scalar(s.samples as f64)),
            ("ImageSizeInfo", size_info),
            ("ColorInfo", color_info),
            ("ExifTags", exif_tags),
            ("LensInfo", lens_info),
            ("MiscInfo", misc_info),
            ("XMPData", string(&xmp)?),
            ("FormatSpecificInfo", format_info),
            ("LibrawVersion", string("")?),
        ],
    )?))
}

// ----------------------------------------------------------------- rawread ---

/// One strip or tile: file span, position, width, valid rows and the rows a
/// compressed stream may carry (`full`, the nominal strip or tile height).
struct Chunk {
    at: u64,
    len: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    full: usize,
}

fn chunks(t: &mut Tiff, e: &Engine, raw: &Ifd, s: &Shape) -> Result<Vec<Chunk>> {
    let tiled = raw.get(324).is_some();
    let (offsets, counts) = if tiled { (324, 325) } else { (273, 279) };
    let positive = |x: Option<f64>, what: &str| -> Result<usize> {
        x.and_then(index)
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("invalid {what} tag"))
    };
    let (w, h) = if tiled {
        (
            positive(first(t, e, raw, 322)?, "TileWidth")?,
            positive(first(t, e, raw, 323)?, "TileLength")?,
        )
    } else {
        let rows = first(t, e, raw, 278)?.unwrap_or(s.height as f64);
        (
            s.width,
            positive(Some(rows.min(s.height as f64)), "RowsPerStrip")?,
        )
    };
    if w.checked_mul(h)
        .is_none_or(|n| n > crate::matrix::MAX_ELEMENTS)
    {
        return Err(format!("a {h}-by-{w} tile is over the element limit"));
    }
    let (across, down) = (s.width.div_ceil(w), s.height.div_ceil(h));
    let n = across * down;
    // Admit before reading either numeric table: value() holds its encoded
    // bytes alongside the f64 values, and both tables live while Chunk records
    // are built. Count all declared entries, including any beyond n.
    let offset_count = raw.get(offsets).map_or(0, |x| x.count as usize);
    let count_count = raw.get(counts).map_or(1, |x| x.count as usize);
    let table_bytes = offset_count.saturating_add(count_count).saturating_mul(8);
    let encoded_bytes = offset_count.max(count_count).saturating_mul(8);
    let chunk_bytes = n.saturating_mul(std::mem::size_of::<Chunk>());
    let need = table_bytes.saturating_add(encoded_bytes.max(chunk_bytes));
    if need > budget(e) {
        return Err(super::super::limits::memory_error(
            "the strip or tile directory",
            &e.limits,
        ));
    }
    let offsets = t
        .nums(e, raw, offsets)?
        .ok_or("the raw image directory has no strip or tile offsets")?;
    let counts = match t.nums(e, raw, counts)? {
        Some(v) => v,
        // TIFF readers accept a single strip without StripByteCounts.
        None if offsets.len() == 1 => vec![t.size as f64 - offsets[0]],
        None => return Err("the raw image directory has no strip or tile byte counts".into()),
    };
    if offsets.len() < n || counts.len() < n {
        return Err(format!(
            "the raw image needs {n} strips or tiles but lists {}",
            offsets.len().min(counts.len())
        ));
    }
    let mut list = Vec::new();
    list.try_reserve_exact(n)
        .map_err(|_| "unable to allocate the strip or tile directory")?;
    for k in 0..n {
        let (y, x) = ((k / across) * h, (k % across) * w);
        let (Some(at), Some(len)) = (index(offsets[k]), index(counts[k])) else {
            return Err("invalid strip or tile offset".to_owned());
        };
        list.push(Chunk {
            at: at as u64,
            len,
            x,
            y,
            w,
            h: if tiled { h } else { h.min(s.height - y) },
            full: h,
        });
    }
    Ok(list)
}

/// Unsigned samples of an uncompressed chunk. 8 and 16 bits are stored
/// directly (16 in the file byte order); other depths are packed MSB first
/// with every row starting on a byte boundary (DNG 1.4 chapter 5).
fn unpack(big_endian: bool, bits: u32, b: &[u8], w: usize, h: usize) -> Vec<u16> {
    match bits {
        8 => b.iter().map(|&x| u16::from(x)).collect(),
        16 => b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if big_endian {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_le_bytes([c[0], c[1]])
                }
            })
            .collect(),
        _ => {
            let stride = (w * bits as usize).div_ceil(8);
            let mask = (1u32 << bits) - 1;
            let mut out = Vec::with_capacity(w * h);
            for line in b.chunks_exact(stride).take(h) {
                let (mut acc, mut have, mut at) = (0u32, 0u32, 0usize);
                for _ in 0..w {
                    while have < bits {
                        acc = (acc << 8) | u32::from(line[at]);
                        at += 1;
                        have += 8;
                    }
                    have -= bits;
                    out.push(((acc >> have) & mask) as u16);
                }
            }
            out
        }
    }
}

/// Copies the part of a decoded chunk (`row` samples per line) that lies in
/// `rect` (top, left, bottom, right) into the column-major output.
fn place<T: Copy>(out: &mut [T], rect: [usize; 4], c: &Chunk, row: usize, samples: &[T]) {
    let [top, left, bottom, right] = rect;
    let height = bottom - top;
    for x in c.x.max(left)..(c.x + c.w).min(right) {
        let column = &mut out[(x - left) * height..(x - left + 1) * height];
        for y in c.y.max(top)..(c.y + c.h).min(bottom) {
            column[y - top] = samples[(y - c.y) * row + (x - c.x)];
        }
    }
}

fn zeros<T: Clone + Default>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| "unable to allocate the CFA image")?;
    v.resize(n, T::default());
    Ok(v)
}

pub(super) fn read(e: &Engine, d: &mut Dng, visible_only: bool) -> Result<Value> {
    let Dng {
        t, raw, shape: s, ..
    } = d;
    let supported = "rawread reads uncompressed and lossless JPEG DNG files";
    match s.compression {
        1 | 7 => {}
        8 | 32946 => {
            return Err(format!(
                "Deflate-compressed DNG data are not supported; {supported}"
            ));
        }
        34892 => {
            return Err(format!(
                "lossy JPEG-compressed DNG data are not supported; {supported}"
            ));
        }
        52546 => {
            return Err(format!(
                "JPEG XL-compressed DNG data are not supported; {supported}"
            ));
        }
        other => {
            return Err(format!(
                "DNG Compression {other} is not supported; {supported}"
            ));
        }
    }
    if s.photometric != CFA || s.samples != 1 {
        return Err(
            "LinearRaw (demosaiced) DNG data are not supported; rawread reads CFA images".into(),
        );
    }
    for (tag, default) in [(50975, &[1.][..]), (50974, &[1., 1.][..])] {
        if let Some(entry) = raw.get(tag)
            && (entry.count as usize != default.len()
                || t.nums(e, raw, tag)?.as_deref() != Some(default))
        {
            return Err(
                "unsupported DNG RowInterleaveFactor/SubTileBlockSize; only 1 and [1 1] are supported"
                    .into(),
            );
        }
    }
    let float = match (s.format, s.bits, s.compression) {
        (1, 8..=16, _) => false,
        (3, 32, 1) => true,
        (1, bits, _) => {
            return Err(format!(
                "{bits}-bit integer CFA samples are not supported (8 to 16 bits are)"
            ));
        }
        (3, bits, _) => {
            return Err(format!(
                "{bits}-bit or compressed floating-point CFA samples are not supported (uncompressed 32-bit are)"
            ));
        }
        (format, ..) => return Err(format!("SampleFormat {format} is not supported")),
    };
    let rect = if visible_only {
        s.active
    } else {
        [0, 0, s.height, s.width]
    };
    let (height, width) = (rect[2] - rect[0], rect[3] - rect[1]);
    let list = chunks(t, e, raw, s)?;
    let bytes = if float { 4 } else { 2 };
    // The directory remains live with the output, the decoded samples and
    // their input bytes. A JPEG stream can be larger than its decoded frame.
    let scratch = list
        .iter()
        .map(|c| {
            let decoded = (c.w * c.full).saturating_mul(bytes);
            let encoded = if s.compression == 7 {
                c.len
            } else {
                (c.w * s.bits as usize).div_ceil(8).saturating_mul(c.h)
            };
            decoded.saturating_add(encoded)
        })
        .max()
        .unwrap_or(0);
    let need = (height * width)
        .saturating_mul(bytes)
        .saturating_add(list.capacity().saturating_mul(std::mem::size_of::<Chunk>()))
        .saturating_add(scratch);
    if need > budget(e) {
        return Err(super::super::limits::memory_error(
            &format!("the {height}-by-{width} CFA image"),
            &e.limits,
        ));
    }
    let mut ints: Vec<u16> = zeros(if float { 0 } else { height * width })?;
    let mut reals: Vec<f32> = zeros(if float { height * width } else { 0 })?;
    let big_endian = t.big_endian();
    for c in &list {
        e.check_cancel()?;
        if c.x >= rect[3] || c.x + c.w <= rect[1] || c.y >= rect[2] || c.y + c.h <= rect[0] {
            continue;
        }
        if s.compression == 7 {
            let b = t.bytes(e, c.at, c.len)?;
            let frame = ljpeg::decode(&b, c.w * c.full, &e.cancel)?;
            // The stream is a raster of the chunk: usually width/N columns of
            // N interleaved components per line.
            if frame.row != c.w || frame.lines < c.h {
                return Err(format!(
                    "a {}-by-{} JPEG frame does not match its {}-by-{} strip or tile",
                    frame.lines, frame.row, c.h, c.w
                ));
            }
            place(&mut ints, rect, c, c.w, &frame.samples);
            continue;
        }
        let stride = (c.w * s.bits as usize).div_ceil(8);
        let expected = stride * c.h;
        if c.len < expected {
            return Err(format!(
                "a strip or tile holds {} bytes where {expected} are needed",
                c.len
            ));
        }
        let b = t.bytes(e, c.at, expected)?;
        if float {
            let samples: Vec<f32> = b
                .as_chunks::<4>()
                .0
                .iter()
                .map(|x| {
                    let x = [x[0], x[1], x[2], x[3]];
                    f32::from_bits(if big_endian {
                        u32::from_be_bytes(x)
                    } else {
                        u32::from_le_bytes(x)
                    })
                })
                .collect();
            place(&mut reals, rect, c, c.w, &samples);
        } else {
            place(
                &mut ints,
                rect,
                c,
                c.w,
                &unpack(big_endian, s.bits, &b, c.w, c.h),
            );
        }
    }
    let data = if float {
        TypedData::Single(Arc::new(reals))
    } else {
        TypedData::Uint16(Arc::new(ints))
    };
    Ok(Value::Container(Array::Typed(TypedArray::checked(
        height, width, data,
    )?)))
}
