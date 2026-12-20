//! rawinfo / rawread / raw2planar / planar2raw.
//! References: Adobe DNG Specification 1.4.0.0 (June 2012) tag list, packed
//! into synthetic fixtures by tool/refs/image/image_raw.py (TIFF 6.0 layout,
//! ITU-T T.81 Annex H lossless JPEG tiles); tifffile re-reads the tags and the
//! uncompressed pixels, OpenCV/Pillow decode the lossless JPEG encoder, and
//! NumPy 2.5.4 supplies every expected array and the colour matrices.
//! Reproduce: tool/ref-python.sh tool/refs/image/image_raw.py. Never MATLAB.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::{fs, path::Path, path::PathBuf};

const RAW: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/image/raw");
const READABLE: [&str; 7] = [
    "rggb16_le_strips.dng",
    "bggr16_be_tiles_subifd.dng",
    "grbg10_packed.dng",
    "gbrg8.dng",
    "rggb16_ljpeg_tiles.dng",
    "grbg12_ljpeg_strip.dng",
    "rggb_float32.dng",
];

fn quote(p: impl AsRef<Path>) -> String {
    p.as_ref().to_string_lossy().replace('\'', "''")
}
fn file(name: &str) -> String {
    quote(Path::new(RAW).join(name))
}
fn exec(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}: {err}"));
}
fn nums(e: &mut Engine, s: &str) -> Vec<f64> {
    exec(e, &format!("check_n=double({s});"));
    e.variables["check_n"].data().to_vec()
}
/// Text of a character vector or string scalar expression.
fn text(e: &mut Engine, s: &str) -> String {
    exec(e, &format!("check_t=char({s});"));
    match e.array("check_t").unwrap() {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        x => panic!("expected text: {x:?}"),
    }
}
fn error(e: &mut Engine, s: &str, contains: &str) {
    let err = e.execute(s).expect_err(s);
    assert!(err.contains(contains), "{s}: {err}; expected {contains}");
}
fn expected() -> Json {
    serde_json::from_str(include_str!("fixtures/image/raw/expected.json")).unwrap()
}
fn values(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn sizes(j: &Json) -> Vec<usize> {
    values(j).iter().map(|&x| x as usize).collect()
}
/// The NumPy row-major CFA values of a fixture, cropped and column-major.
fn column_major(j: &Json, visible: bool) -> Vec<f64> {
    let (size, all) = (sizes(&j["size"]), values(&j["cfa"]));
    let rect = if visible {
        sizes(&j["visible"])
    } else {
        vec![0, 0, size[0], size[1]]
    };
    let mut out = vec![];
    for c in rect[1]..rect[3] {
        for r in rect[0]..rect[2] {
            out.push(all[r * size[1] + c]);
        }
    }
    out
}
fn close(got: &[f64], want: &[f64], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g - w).abs() <= 1e-9 * w.abs().max(1.),
            "{what}: {g} vs {w}"
        );
    }
}
fn temp(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("matrust-image-raw-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn dng_1_4_fixtures_rawread_full_and_visible_numpy() {
    let refs = expected();
    let mut e = Engine::default();
    for name in READABLE {
        let j = &refs[name];
        let class = if name.contains("float") {
            "single"
        } else {
            "uint16"
        };
        exec(
            &mut e,
            &format!("F=rawread('{}','VisibleImageOnly',false);", file(name)),
        );
        assert_eq!(text(&mut e, "class(F)"), class, "{name}");
        assert_eq!(nums(&mut e, "size(F)"), values(&j["size"]), "{name}");
        assert_eq!(nums(&mut e, "F(:)"), column_major(j, false), "{name}");
        // Default: the visible image (DNG ActiveArea) only.
        exec(&mut e, &format!("V=rawread('{}');", file(name)));
        let rect = sizes(&j["visible"]);
        assert_eq!(
            nums(&mut e, "size(V)"),
            [(rect[2] - rect[0]) as f64, (rect[3] - rect[1]) as f64],
            "{name}"
        );
        assert_eq!(text(&mut e, "class(V)"), class, "{name}");
        assert_eq!(nums(&mut e, "V(:)"), column_major(j, true), "{name}");
        // Name=value syntax, string file name, numeric flag, any letter case.
        exec(
            &mut e,
            &format!("W=rawread(\"{}\",visibleimageonly=1);", file(name)),
        );
        assert_eq!(nums(&mut e, "isequal(V,W)"), [1.], "{name}");
        exec(
            &mut e,
            &format!("W=rawread('{}',VisibleImageOnly=false);", file(name)),
        );
        assert_eq!(nums(&mut e, "isequal(F,W)"), [1.], "{name}");
    }
    // A non-Bayer (6-by-6) CFA is still one mosaic plane.
    exec(&mut e, &format!("X=rawread('{}');", file("xtrans.dng")));
    assert_eq!(nums(&mut e, "size(X)"), [6., 6.]);
    let want: Vec<f64> = (0..36).map(|k| ((k % 6) * 6 + k / 6) as f64).collect();
    assert_eq!(nums(&mut e, "X(:)"), want);
}

#[test]
fn rawinfo_documented_fields_sizes_and_levels() {
    let refs = expected();
    let mut e = Engine::default();
    for name in READABLE {
        let j = &refs[name];
        exec(&mut e, &format!("i=rawinfo('{}');", file(name)));
        assert_eq!(
            text(&mut e, "strjoin(fieldnames(i)',' ')"),
            "Filename CFASensorType CFALayout CFAImageSize SamplesPerPixel ImageSizeInfo \
             ColorInfo ExifTags LensInfo MiscInfo XMPData FormatSpecificInfo LibrawVersion",
            "{name}"
        );
        for field in [
            "Filename",
            "CFASensorType",
            "CFALayout",
            "XMPData",
            "LibrawVersion",
        ] {
            assert_eq!(
                text(&mut e, &format!("class(i.{field})")),
                "string",
                "{name}"
            );
        }
        assert!(text(&mut e, "i.Filename").ends_with(name), "{name}");
        assert_eq!(text(&mut e, "i.CFASensorType"), "Bayer", "{name}");
        assert_eq!(
            text(&mut e, "i.CFALayout"),
            j["layout"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(nums(&mut e, "i.CFAImageSize"), values(&j["size"]), "{name}");
        assert_eq!(nums(&mut e, "i.SamplesPerPixel"), [1.], "{name}");
        assert_eq!(text(&mut e, "i.LibrawVersion"), "", "{name}");
        assert_eq!(
            text(&mut e, "strjoin(fieldnames(i.ImageSizeInfo)',' ')"),
            "CFAImageSize VisibleImageSize VisibleImageStartLocation PixelAspectRatio \
             ImageRotation RenderedImageSize",
            "{name}"
        );
        let rect = values(&j["visible"]);
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.CFAImageSize"),
            values(&j["size"])
        );
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.VisibleImageSize"),
            [rect[2] - rect[0], rect[3] - rect[1]],
            "{name}"
        );
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.VisibleImageStartLocation"),
            [rect[0] + 1., rect[1] + 1.],
            "{name}"
        );
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.PixelAspectRatio"),
            [j["pixel_aspect"].as_f64().unwrap()],
            "{name}"
        );
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.ImageRotation"),
            [j["rotation"].as_f64().unwrap()],
            "{name}"
        );
        assert_eq!(
            nums(&mut e, "i.ImageSizeInfo.RenderedImageSize"),
            values(&j["rendered"]),
            "{name}"
        );
        // The documented size contract between rawinfo and rawread.
        exec(
            &mut e,
            &format!(
                "ok=isequal(size(rawread('{0}')),i.ImageSizeInfo.VisibleImageSize) && \
                 isequal(size(rawread('{0}','VisibleImageOnly',false)),i.CFAImageSize);",
                file(name)
            ),
        );
        assert_eq!(nums(&mut e, "ok"), [1.], "{name}");
        assert_eq!(
            text(&mut e, "strjoin(fieldnames(i.ColorInfo)',' ')"),
            "LinearizationTable BlackLevel WhiteLevel CameraToXYZ CameraTosRGB \
             CameraAsTakenWhiteBalance D65WhiteBalance ICCProfile",
            "{name}"
        );
        // Levels per 2-by-2 CFA cell (DNG BlackLevelRepeatDim tiling).
        assert_eq!(
            nums(&mut e, "i.ColorInfo.BlackLevel"),
            values(&j["black"]),
            "{name}"
        );
        assert_eq!(
            nums(&mut e, "i.ColorInfo.WhiteLevel"),
            values(&j["white"]),
            "{name}"
        );
        assert_eq!(
            text(&mut e, "class(i.ColorInfo.LinearizationTable)"),
            "uint16"
        );
        assert_eq!(
            nums(&mut e, "size(i.ColorInfo.LinearizationTable)"),
            [1., 65536.]
        );
        assert_eq!(
            nums(&mut e, "isempty(i.ColorInfo.ICCProfile)"),
            [1.],
            "{name}"
        );
        if j.get("linearization_head").is_none() {
            // No LinearizationTable tag: the identity table.
            exec(
                &mut e,
                "ok=isequal(i.ColorInfo.LinearizationTable,uint16(0:65535));",
            );
            assert_eq!(nums(&mut e, "ok"), [1.], "{name}");
        }
    }
    // The documented pipeline step: black level per CFA cell via planar2raw.
    exec(
        &mut e,
        &format!(
            "i=rawinfo('{0}'); c=rawread('{0}'); b=i.ColorInfo.BlackLevel; \
             b=planar2raw(reshape(b,[1 1 numel(b)])); B=repmat(b,size(c)/2);",
            file("rggb16_le_strips.dng")
        ),
    );
    assert_eq!(nums(&mut e, "size(B)"), [10., 16.]);
    assert_eq!(nums(&mut e, "B(1:2,1:2)"), [64., 66., 65.5, 67.25]);
}

#[test]
fn rawinfo_color_matrices_dng_chapter_6_numpy() {
    let refs = expected();
    let mut e = Engine::default();
    for name in ["rggb16_le_strips.dng", "bggr16_be_tiles_subifd.dng"] {
        let j = &refs[name];
        exec(
            &mut e,
            &format!("i=rawinfo('{}'); c=i.ColorInfo;", file(name)),
        );
        // NumPy lists are row-major; transpose reads the engine row by row.
        close(
            &nums(&mut e, "reshape(c.CameraToXYZ',1,[])"),
            &values(&j["camera_to_xyz"]),
            name,
        );
        close(
            &nums(&mut e, "reshape(c.CameraTosRGB',1,[])"),
            &values(&j["camera_to_srgb"]),
            name,
        );
        close(&nums(&mut e, "c.D65WhiteBalance"), &values(&j["d65"]), name);
        close(
            &nums(&mut e, "c.CameraAsTakenWhiteBalance"),
            &values(&j["as_taken"]),
            name,
        );
        // White-balanced camera white maps to sRGB white and to the D65 white point.
        close(&nums(&mut e, "c.CameraTosRGB*[1;1;1]"), &[1., 1., 1.], name);
        close(
            &nums(&mut e, "c.CameraToXYZ*[1;1;1]"),
            &[0.950470, 1.0000001, 1.0888300],
            name,
        );
    }
    let j = &refs["rggb16_le_strips.dng"];
    exec(
        &mut e,
        &format!(
            "i=rawinfo('{}'); t=i.ColorInfo.LinearizationTable;",
            file("rggb16_le_strips.dng")
        ),
    );
    assert_eq!(nums(&mut e, "t(1:300)"), values(&j["linearization_head"]));
    assert_eq!(
        nums(&mut e, "sum(double(t))"),
        [j["linearization_sum"].as_f64().unwrap()]
    );
    // No ColorMatrix tags: nothing is invented.
    exec(
        &mut e,
        &format!("i=rawinfo('{}'); c=i.ColorInfo;", file("grbg10_packed.dng")),
    );
    for field in [
        "CameraToXYZ",
        "CameraTosRGB",
        "D65WhiteBalance",
        "CameraAsTakenWhiteBalance",
    ] {
        assert_eq!(
            nums(&mut e, &format!("isempty(c.{field})")),
            [1.],
            "{field}"
        );
    }
}

#[test]
fn rawinfo_exif_lens_misc_xmp_and_dng_tag_list() {
    let refs = expected();
    let mut e = Engine::default();
    let name = "rggb16_le_strips.dng";
    exec(&mut e, &format!("i=rawinfo('{}');", file(name)));
    for (expr, want) in [
        ("i.ExifTags.ExifVersion", "0230"),
        ("i.ExifTags.DateTimeOriginal", "2026:12:06 10:11:12"),
        ("i.ExifTags.BodySerialNumber", "SN-0042"),
        ("i.ExifTags.LensModel", "24-70mm F2.8-4"),
        ("i.LensInfo.LensMake", "MatRust Optics"),
        ("i.LensInfo.LensModel", "24-70mm F2.8-4"),
        ("i.LensInfo.LensSerialNumber", ""),
        ("i.MiscInfo.CameraMake", "MatRust Test"),
        ("i.MiscInfo.CameraModel", "Synthetic Bayer 1"),
        ("i.MiscInfo.UniqueCameraModel", "MatRust Synthetic Bayer 1"),
        ("i.MiscInfo.Software", "image_raw.py"),
        ("i.MiscInfo.Artist", "Fixture Author"),
        ("i.MiscInfo.Copyright", "Public domain"),
        ("i.MiscInfo.ImageDescription", "synthetic colour chart"),
        ("i.MiscInfo.DateTime", "2026:12:06 10:11:13"),
        ("i.FormatSpecificInfo.Format", "DNG"),
        ("i.FormatSpecificInfo.FormatVersion", "1.4.0.0"),
        ("i.FormatSpecificInfo.BackwardVersion", "1.1.0.0"),
        ("i.FormatSpecificInfo.ByteOrder", "little-endian"),
        ("i.FormatSpecificInfo.PhotometricInterpretation", "CFA"),
        ("i.FormatSpecificInfo.SampleFormat", "UInt"),
        (
            "i.FormatSpecificInfo.DNGTags.UniqueCameraModel",
            "MatRust Synthetic Bayer 1",
        ),
    ] {
        assert_eq!(text(&mut e, expr), want, "{expr}");
    }
    assert_eq!(
        text(&mut e, "i.XMPData"),
        refs[name]["xmp"].as_str().unwrap()
    );
    for (expr, want) in [
        ("i.ExifTags.ExposureTime", vec![1. / 250.]),
        ("i.ExifTags.FNumber", vec![2.8]),
        ("i.ExifTags.ISOSpeedRatings", vec![200.]),
        ("i.ExifTags.ShutterSpeedValue", vec![-1.5]),
        ("i.ExifTags.FocalLength", vec![35.]),
        ("i.ExifTags.MakerNote", (1..=8).map(f64::from).collect()),
        ("i.ExifTags.LensSpecification", vec![24., 70., 2.8, 4.]),
        ("i.LensInfo.FocalLength", vec![35.]),
        ("i.LensInfo.MinFocalLength", vec![24.]),
        ("i.LensInfo.MaxFocalLength", vec![70.]),
        ("i.LensInfo.MaxApertureAtMinFocal", vec![2.8]),
        ("i.LensInfo.MaxApertureAtMaxFocal", vec![4.]),
        ("i.FormatSpecificInfo.Width", vec![22.]),
        ("i.FormatSpecificInfo.Height", vec![14.]),
        ("i.FormatSpecificInfo.BitsPerSample", vec![16.]),
        ("i.FormatSpecificInfo.Compression", vec![1.]),
        (
            "i.FormatSpecificInfo.DNGTags.DNGVersion",
            vec![1., 4., 0., 0.],
        ),
        (
            "i.FormatSpecificInfo.DNGTags.ActiveArea",
            vec![2., 4., 12., 20.],
        ),
        (
            "i.FormatSpecificInfo.DNGTags.BlackLevelRepeatDim",
            vec![2., 2.],
        ),
        (
            "i.FormatSpecificInfo.DNGTags.BlackLevel",
            vec![64., 65.5, 66., 67.25],
        ),
        ("i.FormatSpecificInfo.DNGTags.WhiteLevel", vec![4095.]),
        (
            "i.FormatSpecificInfo.DNGTags.AsShotNeutral",
            vec![0.5, 1., 0.625],
        ),
        ("i.FormatSpecificInfo.DNGTags.BaselineExposure", vec![-0.25]),
        (
            "i.FormatSpecificInfo.DNGTags.CalibrationIlluminant2",
            vec![21.],
        ),
        (
            "i.FormatSpecificInfo.DNGTags.DefaultCropSize",
            vec![12., 8.],
        ),
        (
            "i.FormatSpecificInfo.DNGTags.ColorMatrix2",
            vec![0.8, -0.25, -0.1, -0.45, 1.25, 0.2, -0.08, 0.2, 0.65],
        ),
    ] {
        close(&nums(&mut e, expr), &want, expr);
    }
    assert_eq!(text(&mut e, "class(i.ExifTags.MakerNote)"), "uint8");
    let bytes = fs::metadata(Path::new(RAW).join(name)).unwrap().len();
    assert_eq!(nums(&mut e, "i.MiscInfo.FileSize"), [bytes as f64]);
    assert_eq!(nums(&mut e, "isempty(i.MiscInfo.FileModDate)"), [0.]);

    // Raw image in a SubIFD behind an RGB thumbnail, big endian, no Exif directory.
    exec(
        &mut e,
        &format!("i=rawinfo('{}');", file("bggr16_be_tiles_subifd.dng")),
    );
    assert_eq!(text(&mut e, "i.MiscInfo.CameraModel"), "Synthetic Bayer 2");
    assert_eq!(text(&mut e, "i.FormatSpecificInfo.ByteOrder"), "big-endian");
    assert_eq!(nums(&mut e, "isempty(fieldnames(i.ExifTags))"), [1.]);
    assert_eq!(nums(&mut e, "isempty(i.LensInfo.FocalLength)"), [1.]);
    assert_eq!(text(&mut e, "i.XMPData"), "");
    close(
        &nums(&mut e, "i.FormatSpecificInfo.DNGTags.AsShotWhiteXY"),
        &[0.3127, 0.329],
        "AsShotWhiteXY",
    );
    for (name, compression, version) in [
        ("rggb16_ljpeg_tiles.dng", 7., "1.4.0.0"),
        ("gbrg8.dng", 1., "1.3.0.0"),
    ] {
        exec(
            &mut e,
            &format!("i=rawinfo('{}'); s=i.FormatSpecificInfo;", file(name)),
        );
        assert_eq!(nums(&mut e, "s.Compression"), [compression], "{name}");
        assert_eq!(text(&mut e, "s.FormatVersion"), version, "{name}");
    }
    exec(
        &mut e,
        &format!(
            "i=rawinfo('{}'); s=i.FormatSpecificInfo;",
            file("rggb_float32.dng")
        ),
    );
    assert_eq!(text(&mut e, "s.SampleFormat"), "IEEEFP");
}

#[test]
fn rawinfo_stays_readable_for_storage_rawread_rejects() {
    let refs = expected();
    let mut e = Engine::default();
    for (name, sensor, samples, photometric) in [
        ("unsupported_lossy_jpeg.dng", "Non-Bayer", 3., "LinearRaw"),
        ("linear_raw.dng", "Non-Bayer", 3., "LinearRaw"),
        ("unsupported_deflate.dng", "Bayer", 1., "CFA"),
        ("unsupported_dct_jpeg.dng", "Bayer", 1., "CFA"),
        ("xtrans.dng", "Fuji X-Trans", 1., "CFA"),
    ] {
        exec(&mut e, &format!("i=rawinfo('{}');", file(name)));
        assert_eq!(text(&mut e, "i.CFASensorType"), sensor, "{name}");
        assert_eq!(nums(&mut e, "i.SamplesPerPixel"), [samples], "{name}");
        assert_eq!(
            nums(&mut e, "i.CFAImageSize"),
            values(&refs[name]["size"]),
            "{name}"
        );
        assert_eq!(
            text(&mut e, "i.FormatSpecificInfo.PhotometricInterpretation"),
            photometric,
            "{name}"
        );
        if sensor != "Bayer" {
            assert_eq!(nums(&mut e, "strlength(i.CFALayout)"), [0.], "{name}");
        }
    }
    for (name, message) in [
        (
            "unsupported_lossy_jpeg.dng",
            "rawread: lossy JPEG-compressed DNG data are not supported",
        ),
        (
            "unsupported_deflate.dng",
            "rawread: Deflate-compressed DNG data are not supported; rawread reads uncompressed and lossless JPEG DNG files",
        ),
        (
            "unsupported_dct_jpeg.dng",
            "rawread: the JPEG stream is DCT (lossy) coded, not lossless JPEG",
        ),
        (
            "linear_raw.dng",
            "rawread: LinearRaw (demosaiced) DNG data are not supported",
        ),
    ] {
        error(&mut e, &format!("x=rawread('{}');", file(name)), message);
    }
}

#[test]
fn raw_planar_split_and_merge_every_layout_numpy() {
    let refs = expected();
    let p = &refs["_planar"];
    let mut e = Engine::default();
    let list = |v: &[f64]| {
        v.iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    };
    exec(
        &mut e,
        &format!("C=reshape([{}],6,8);", list(&values(&p["cfa"]))),
    );
    // Documented order: planes follow cfa(1,1), cfa(1,2), cfa(2,1), cfa(2,2).
    exec(&mut e, "P=raw2planar(C);");
    assert_eq!(nums(&mut e, "size(P)"), [3., 4., 4.]);
    assert_eq!(nums(&mut e, "P(:)"), values(&p["default"]));
    assert_eq!(nums(&mut e, "isequal(planar2raw(P),C)"), [1.]);
    for layout in ["rggb", "bggr", "grbg", "gbrg"] {
        exec(&mut e, &format!("Q=raw2planar(C,'{layout}');"));
        assert_eq!(nums(&mut e, "size(Q)"), [3., 4., 4.], "{layout}");
        assert_eq!(nums(&mut e, "Q(:)"), values(&p[layout]), "{layout}");
        exec(
            &mut e,
            &format!("R=planar2raw(Q,\"{}\");", layout.to_uppercase()),
        );
        assert_eq!(nums(&mut e, "isequal(R,C)"), [1.], "{layout}");
        assert_eq!(nums(&mut e, "size(R)"), [6., 8.], "{layout}");
    }
    assert_eq!(nums(&mut e, "isequal(raw2planar(C,'rggb'),P)"), [1.]);
    // The class is kept exactly, including 64-bit integers beyond 2^53.
    for class in [
        "single", "double", "int8", "int16", "int32", "int64", "uint8", "uint16", "uint32",
        "uint64",
    ] {
        exec(
            &mut e,
            &format!(
                "T={class}(C); Q=raw2planar(T,'gbrg'); R=planar2raw(Q,'gbrg'); \
                 ok=[isa(Q,'{class}') isa(R,'{class}') isequal(R,T) isequal(double(Q),raw2planar(C,'gbrg'))];"
            ),
        );
        assert_eq!(nums(&mut e, "ok"), [1., 1., 1., 1.], "{class}");
    }
    exec(
        &mut e,
        "U=intmax('uint64')-uint64([0 1;2 3]); Q=raw2planar(U); \
         ok=[Q(1)==intmax('uint64') Q(4)==intmax('uint64')-3 isequal(planar2raw(Q),U)];",
    );
    assert_eq!(nums(&mut e, "ok"), [1., 1., 1.]);
    // A real mosaic: planes of the visible image against NumPy slicing.
    let name = "rggb16_ljpeg_tiles.dng";
    let j = &refs[name];
    let rect = sizes(&j["visible"]);
    let (h, w) = (rect[2] - rect[0], rect[3] - rect[1]);
    let visible = column_major(j, true);
    exec(&mut e, &format!("Q=raw2planar(rawread('{}'));", file(name)));
    assert_eq!(
        nums(&mut e, "size(Q)"),
        [(h / 2) as f64, (w / 2) as f64, 4.]
    );
    let mut want = vec![];
    for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        for x in (dx..w).step_by(2) {
            for y in (dy..h).step_by(2) {
                want.push(visible[x * h + y]);
            }
        }
    }
    assert_eq!(nums(&mut e, "Q(:)"), want);
    assert_eq!(text(&mut e, "class(Q)"), "uint16");
    // Empty mosaic.
    assert_eq!(nums(&mut e, "size(raw2planar(zeros(0,0)))"), [0., 0., 4.]);
}

#[test]
fn error_texts() {
    let mut e = Engine::default();
    let good = file("gbrg8.dng");
    for (code, message) in [
        (
            "raw2planar(ones(3,4))",
            "raw2planar: the CFA image must have an even number of rows and columns; it is 3-by-4",
        ),
        (
            "raw2planar(ones(4,5))",
            "raw2planar: the CFA image must have an even number of rows and columns; it is 4-by-5",
        ),
        (
            "raw2planar(ones(4,4,2))",
            "raw2planar: the CFA image must be a 2-D numeric matrix",
        ),
        (
            "raw2planar(ones(4,4),'rgbg')",
            "raw2planar: unknown sensor layout 'rgbg'; expected 'rggb', 'bggr', 'grbg' or 'gbrg'",
        ),
        (
            "raw2planar(ones(4,4),7)",
            "raw2planar: the sensor layout must be text; expected 'rggb', 'bggr', 'grbg' or 'gbrg'",
        ),
        (
            "raw2planar(true(4,4))",
            "raw2planar: the CFA image must be a real numeric array",
        ),
        (
            "raw2planar(ones(4,4)*1i)",
            "raw2planar: the CFA image must be a real numeric array",
        ),
        (
            "raw2planar(ones(4,4),'rggb',1)",
            "raw2planar: expected raw2planar(cfa) or raw2planar(cfa, layout)",
        ),
        (
            "planar2raw(ones(2,3,3))",
            "planar2raw: the planar image must be an M-by-N-by-4 numeric array; its size is 2-by-3-by-3",
        ),
        (
            "planar2raw(ones(2,3))",
            "planar2raw: the planar image must be an M-by-N-by-4 numeric array; its size is 2-by-3",
        ),
        (
            "planar2raw(ones(2,3,4),'xyz')",
            "planar2raw: unknown sensor layout 'xyz'; expected 'rggb', 'bggr', 'grbg' or 'gbrg'",
        ),
        (
            "planar2raw(true(2,3,4))",
            "planar2raw: the planar image must be a real numeric array",
        ),
        (
            "rawinfo(5)",
            "rawinfo: filename must be a nonempty character vector or string scalar",
        ),
        (
            "rawread('')",
            "rawread: filename must be a nonempty character vector or string scalar",
        ),
    ] {
        error(&mut e, &format!("x={code};"), message);
    }
    for (code, message) in [
        (
            format!("x=rawinfo('{good}',1);"),
            "rawinfo: expected one input argument, rawinfo(filename)",
        ),
        (
            format!("x=rawread('{good}','Visible',true);"),
            "rawread: unknown parameter 'Visible'; the only parameter is 'VisibleImageOnly'",
        ),
        (
            format!("x=rawread('{good}','VisibleImageOnly',2);"),
            "rawread: VisibleImageOnly must be true or false",
        ),
        (
            format!("x=rawread('{good}','VisibleImageOnly','yes');"),
            "rawread: VisibleImageOnly must be true or false",
        ),
        (
            format!("x=rawread('{good}','VisibleImageOnly');"),
            "rawread: expected rawread(filename) or rawread(filename, 'VisibleImageOnly', tf)",
        ),
    ] {
        error(&mut e, &code, message);
    }
    assert!(e.execute("x=rawinfo('matrust-no-such-file.dng');").is_err());
    assert!(e.execute(&format!("[a,b]=rawread('{good}');")).is_err());

    // Other RAW containers are named, by signature or by extension.
    let tiff = [
        b"II*\0\x08\0\0\0\x01\0".as_slice(),
        b"\0\x01\x03\0\x01\0\0\0\x04\0\0\0\0\0\0\0",
    ]
    .concat();
    let mut cr2 = b"II*\0\x10\0\0\0CR\x02\0".to_vec();
    cr2.extend([0; 32]);
    for (name, bytes, message) in [
        (
            "canon.cr2",
            cr2.clone(),
            "Canon CR2 files are not supported; only DNG (Digital Negative) RAW files can be read",
        ),
        // The signature wins over a misleading extension.
        ("renamed.dng", cr2, "Canon CR2 files are not supported"),
        (
            "fuji.raf",
            b"FUJIFILMCCD-RAW 0201FF159501".to_vec(),
            "Fujifilm RAF files are not supported",
        ),
        (
            "olympus.bin",
            b"IIRO\x08\0\0\0\0\0\0\0".to_vec(),
            "Olympus ORF files are not supported",
        ),
        (
            "nikon.nef",
            tiff.clone(),
            "Nikon NEF files are not supported; only DNG (Digital Negative) RAW files can be read",
        ),
        ("sony.ARW", tiff.clone(), "Sony ARW files are not supported"),
        (
            "scan.tif",
            tiff,
            "the file is a TIFF without a DNGVersion tag, not a DNG (Digital Negative) RAW file",
        ),
        (
            "notes.bin",
            b"hello, this is not a camera file".to_vec(),
            "the file has no TIFF signature, not a DNG (Digital Negative) RAW file",
        ),
        (
            "empty.dng",
            vec![],
            "the file has no TIFF signature, not a DNG",
        ),
        (
            "big.dng",
            b"II+\0\x08\0\0\0\x10\0\0\0\0\0\0\0".to_vec(),
            "BigTIFF-based RAW files are not supported",
        ),
    ] {
        let path = quote(temp(name, &bytes));
        for function in ["rawinfo", "rawread"] {
            error(
                &mut e,
                &format!("x={function}('{path}');"),
                &format!("{function}: {message}"),
            );
        }
    }
    // Truncation: the directory, then one strip, lies outside the file.
    let whole = fs::read(Path::new(RAW).join("gbrg8.dng")).unwrap();
    let path = quote(temp("cut.dng", &whole[..whole.len() - 6]));
    error(
        &mut e,
        &format!("x=rawinfo('{path}');"),
        "rawinfo: truncated file",
    );
    // Corrupt lossless JPEG data: cut the entropy-coded bytes of the strip.
    let mut jpeg = fs::read(Path::new(RAW).join("grbg12_ljpeg_strip.dng")).unwrap();
    let start = jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap() + 12;
    for b in &mut jpeg[start..start + 40] {
        *b = 0xFF;
    }
    let path = quote(temp("broken-ljpeg.dng", &jpeg));
    let err = e.execute(&format!("x=rawread('{path}');")).unwrap_err();
    assert!(err.contains("rawread: "), "{err}");
    let _ = fs::remove_dir_all(
        std::env::temp_dir().join(format!("matrust-image-raw-{}", std::process::id())),
    );
}

/// Replace/add LONG entries in IFD 0 of a Python-packed fixture, preserving
/// its pixel data and other tag payloads. Triples are (tag, count, value/offset).
fn dng_long_tags(mut b: Vec<u8>, tags: &[(u16, u32, u32)]) -> Vec<u8> {
    let be = &b[..2] == b"MM";
    let read16 = |x: &[u8]| {
        let x = x[..2].try_into().unwrap();
        if be {
            u16::from_be_bytes(x)
        } else {
            u16::from_le_bytes(x)
        }
    };
    let read32 = |x: &[u8]| {
        let x = x[..4].try_into().unwrap();
        if be {
            u32::from_be_bytes(x)
        } else {
            u32::from_le_bytes(x)
        }
    };
    let put16 = |x: u16| if be { x.to_be_bytes() } else { x.to_le_bytes() };
    let put32 = |x: u32| if be { x.to_be_bytes() } else { x.to_le_bytes() };
    let at = read32(&b[4..]) as usize;
    let n = usize::from(read16(&b[at..]));
    let mut entries: Vec<[u8; 12]> = b[at + 2..at + 2 + 12 * n]
        .as_chunks::<12>()
        .0
        .iter()
        .copied()
        .filter(|x| !tags.iter().any(|&(tag, _, _)| tag == read16(x)))
        .collect();
    let next: [u8; 4] = b[at + 2 + 12 * n..at + 6 + 12 * n].try_into().unwrap();
    for &(tag, count, field) in tags {
        let mut entry = [0; 12];
        entry[..2].copy_from_slice(&put16(tag));
        entry[2..4].copy_from_slice(&put16(4));
        entry[4..8].copy_from_slice(&put32(count));
        entry[8..].copy_from_slice(&put32(field));
        entries.push(entry);
    }
    entries.sort_by_key(|x| read16(x));
    if !b.len().is_multiple_of(2) {
        b.push(0);
    }
    let first = put32(b.len() as u32);
    b[4..8].copy_from_slice(&first);
    b.extend(put16(entries.len() as u16));
    for entry in entries {
        b.extend(entry);
    }
    b.extend(next);
    b
}

fn rawread_fix_file(name: &str, bytes: &[u8]) -> PathBuf {
    // Independent of error_texts' temporary directory, which it removes.
    let path = std::env::temp_dir().join(format!(
        "matrust-image-raw-fix1-{}-{name}.dng",
        std::process::id()
    ));
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn rawread_admits_strip_and_tile_directories_before_reading_tables() {
    // Declared million-entry tables point outside these small fixtures. A
    // memory error (rather than truncation) proves admission precedes reading
    // either table, even when the requested visible output is only 2-by-2.
    for tiled in [false, true] {
        let name = if tiled {
            "rggb16_ljpeg_tiles.dng"
        } else {
            "rggb16_le_strips.dng"
        };
        let mut b = fs::read(Path::new(RAW).join(name)).unwrap();
        let active = b.len() as u32;
        for x in [0u32, 0, 2, 2] {
            b.extend(x.to_le_bytes());
        }
        let (offsets, counts) = if tiled { (324, 325) } else { (273, 279) };
        let mut tags = vec![
            (256, 1, 2),
            (257, 1, 1_000_000),
            (50829, 4, active),
            (offsets, 1_000_000, u32::MAX),
            (counts, 1_000_000, u32::MAX),
        ];
        if tiled {
            tags.extend([(322, 1, 2), (323, 1, 1)]);
        } else {
            tags.push((278, 1, 1));
        }
        let b = dng_long_tags(b, &tags);
        let path = rawread_fix_file(
            if tiled {
                "million-tiles"
            } else {
                "million-strips"
            },
            &b,
        );
        let mut e = Engine::with_limits(matrust::engine::Limits {
            memory_bytes: 32 << 20,
            ..matrust::engine::Limits::local()
        });
        error(
            &mut e,
            &format!("x=rawread('{}');", quote(&path)),
            "rawread: the strip or tile directory exceeds the 32 MiB memory limit",
        );
        fs::remove_file(path).unwrap();
    }
    // Extra declared entries also require admission when the image itself
    // needs only a few chunks. Check the offset and count tables separately.
    for tag in [273, 279] {
        let b = dng_long_tags(
            fs::read(Path::new(RAW).join("rggb16_le_strips.dng")).unwrap(),
            &[(tag, 1_000_000, u32::MAX)],
        );
        let path = rawread_fix_file(&format!("oversized-tag-{tag}"), &b);
        let mut e = Engine::with_limits(matrust::engine::Limits {
            memory_bytes: 8 << 20,
            ..matrust::engine::Limits::local()
        });
        error(
            &mut e,
            &format!("x=rawread('{}');", quote(&path)),
            "rawread: the strip or tile directory exceeds the 8 MiB memory limit",
        );
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn rawread_admits_output_decoded_jpeg_and_compressed_bytes_together() {
    // The unchanged Python-packed JPEG decodes to NumPy's 6-by-8 CFA. Its
    // declared strip includes padding, so compressed bytes exceed pixel bytes.
    const COMPRESSED: usize = 16 << 10;
    let name = "grbg12_ljpeg_strip.dng";
    let mut b = dng_long_tags(
        fs::read(Path::new(RAW).join(name)).unwrap(),
        &[(279, 1, COMPRESSED as u32)],
    );
    // This fixture's single strip starts at byte 8.
    b.resize(8 + COMPRESSED, 0);
    let path = rawread_fix_file("padded-jpeg", &b);
    let mut e = Engine::with_limits(matrust::engine::Limits {
        // Fits the compressed input alone and any two of output (96 bytes),
        // decoded frame (96) and directory (56), but not all of them together.
        memory_bytes: COMPRESSED + 200,
        ..matrust::engine::Limits::local()
    });
    error(
        &mut e,
        &format!("x=rawread('{}');", quote(&path)),
        "rawread: the 6-by-8 CFA image exceeds",
    );
    let mut e = Engine::with_limits(matrust::engine::Limits {
        memory_bytes: 32 << 10,
        ..matrust::engine::Limits::local()
    });
    exec(&mut e, &format!("x=rawread('{}');", quote(&path)));
    assert_eq!(nums(&mut e, "x(:)"), column_major(&expected()[name], false));
    fs::remove_file(path).unwrap();
}

#[test]
fn rawread_rejects_nondefault_row_interleave_and_subtile_layouts() {
    // DNG 1.4 tags 50975/50974: absent or explicit 1 / [1 1] means raster
    // order. Other layouts must not be interpreted as ordinary raster data.
    for name in [
        "rggb16_le_strips.dng",
        "grbg12_ljpeg_strip.dng",
        "rggb16_ljpeg_tiles.dng",
    ] {
        let source = fs::read(Path::new(RAW).join(name)).unwrap();
        let be = &source[..2] == b"MM";
        for (row, block) in [
            (1, [1u32, 1]),
            (2, [1, 1]),
            (1, [2, 2]),
            (1, [1, 2]),
            (1, [2, 1]),
        ] {
            let mut b = source.clone();
            let at = b.len() as u32;
            for x in block {
                b.extend(if be { x.to_be_bytes() } else { x.to_le_bytes() });
            }
            let b = dng_long_tags(b, &[(50975, 1, row), (50974, 2, at)]);
            let path = rawread_fix_file(
                &format!("layout-{name}-{row}-{}-{}", block[0], block[1]),
                &b,
            );
            let mut e = Engine::default();
            for visible in [true, false] {
                let code = format!(
                    "x=rawread('{}','VisibleImageOnly',{});",
                    quote(&path),
                    visible
                );
                if row == 1 && block == [1, 1] {
                    exec(&mut e, &code);
                    assert_eq!(
                        nums(&mut e, "x(:)"),
                        column_major(&expected()[name], visible)
                    );
                } else {
                    error(
                        &mut e,
                        &code,
                        "rawread: unsupported DNG RowInterleaveFactor/SubTileBlockSize",
                    );
                }
            }
            fs::remove_file(path).unwrap();
        }
    }
}
