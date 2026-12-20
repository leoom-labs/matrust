//! Reference: libdf 4.2.16 DFR8setpalette/addimage/getdims/getimage and
//! DF24addimage; tool/refs/image/hdf4_fixtures.py generates the checked-in
//! rasters and expected row-major pixels/interleaved palettes. Container
//! mutations below follow HDF4 Spec/Developer's Guide chapters 2 and 9.
use matrust::{Engine, engine::Limits};
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/image/hdf4")
        .join(name)
}

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn check(engine: &mut Engine, path: &Path, expected: &str, format: &str) {
    engine
        .execute(&format!(
            "[X,map,alpha] = imread('{}'{format}); assert(isa(X,'uint8')); \
             assert(isa(map,'double')); assert(isempty(alpha)); D = double(X); S = size(X); M = map;",
            quoted(path)
        ))
        .unwrap();
    let metadata: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/hdf4/expected.json")).unwrap();
    let image = &metadata["images"][expected][0];
    let (w, h) = (
        image["width"].as_u64().unwrap() as usize,
        image["height"].as_u64().unwrap() as usize,
    );
    assert_eq!(engine.variables["S"].data(), &[h as f64, w as f64]);
    let pixels = fs::read(fixture(&format!("{expected}.pixels"))).unwrap();
    let mut column_major = Vec::new();
    for c in 0..w {
        for r in 0..h {
            column_major.push(f64::from(pixels[r * w + c]));
        }
    }
    assert_eq!(engine.variables["D"].data(), column_major);
    let palette = fs::read(fixture(&format!("{expected}.palette"))).unwrap();
    if palette.is_empty() {
        engine.execute("assert(isequal(size(map),[0 0]));").unwrap();
    } else {
        engine
            .execute("assert(isequal(size(map),[256 3]));")
            .unwrap();
        let expected: Vec<_> = (0..768)
            .map(|i| f64::from(palette[(i % 256) * 3 + i / 256]) / 255.)
            .collect();
        assert_eq!(engine.variables["M"].data(), expected);
    }
}

#[test]
fn palette_non_square_matches_libdf() {
    check(
        &mut Engine::default(),
        &fixture("palette.hdf"),
        "palette",
        "",
    );
}

#[test]
fn no_palette_matches_libdf() {
    check(&mut Engine::default(), &fixture("gray.hdf"), "gray", "");
}

#[test]
fn first_of_two_images_matches_libdf() {
    check(&mut Engine::default(), &fixture("two.hdf"), "two", "");
    let mut engine = Engine::default();
    engine.execute(&format!(
        "X = imread('{}'); assert(isa(X,'uint8')); assert(isequal(size(X),[5 7])); assert(X(1,1)==3);",
        quoted(&fixture("two.hdf"))
    )).unwrap();
}

#[test]
fn explicit_format_and_magic_without_extension() {
    check(
        &mut Engine::default(),
        &fixture("palette.hdf"),
        "palette",
        ",'hdf'",
    );
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = dir.path().join("raster.data");
    fs::copy(fixture("gray.hdf"), &path).unwrap();
    check(&mut Engine::default(), &path, "gray", "");
}

#[test]
fn legacy_ris8_matches_libdf() {
    check(&mut Engine::default(), &fixture("legacy.hdf"), "legacy", "");
}

fn u16_at(b: &[u8], p: usize) -> u16 {
    u16::from_be_bytes(b[p..p + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], p: usize) -> usize {
    u32::from_be_bytes(b[p..p + 4].try_into().unwrap()) as usize
}

fn put16(b: &mut [u8], p: usize, n: u16) {
    b[p..p + 2].copy_from_slice(&n.to_be_bytes());
}

fn put32(b: &mut [u8], p: usize, n: u32) {
    b[p..p + 4].copy_from_slice(&n.to_be_bytes());
}

fn descriptor(b: &[u8], tag: u16) -> usize {
    let count = u16_at(b, 4) as usize;
    (10..10 + count * 12)
        .step_by(12)
        .find(|&p| u16_at(b, p) == tag)
        .unwrap()
}

fn altered_file(bytes: &[u8], f: impl FnOnce(&Path)) {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = dir.path().join("altered.hdf");
    fs::write(&path, bytes).unwrap();
    f(&path);
}

fn error(bytes: &[u8], expected: &str) {
    altered_file(bytes, |path| {
        let message = Engine::default()
            .execute(&format!("X=imread('{}');", quoted(path)))
            .unwrap_err()
            .to_string();
        assert!(
            message.contains(expected),
            "expected {expected:?}, got {message}"
        );
    });
}

#[test]
fn rig_uses_member_references_and_ignores_legacy_aliases() {
    let mut b = fs::read(fixture("palette.hdf")).unwrap();
    let id = descriptor(&b, 300);
    put16(&mut b, id + 2, 97);
    let group = u32_at(&b, descriptor(&b, 306) + 4);
    put16(&mut b, group + 2, 97);
    let legacy = descriptor(&b, 202);
    put32(&mut b, legacy + 8, 0);
    altered_file(&b, |path| {
        check(&mut Engine::default(), path, "palette", "")
    });
}

#[test]
fn linked_descriptor_blocks() {
    let mut b = fs::read(fixture("palette.hdf")).unwrap();
    let count = u16_at(&b, 4) as usize;
    let entries = b[10..10 + count * 12].to_vec();
    let first = b.len();
    let second = first + 6 + 4 * 12;
    put16(&mut b, 4, 0);
    put32(&mut b, 6, first as u32);
    b.extend_from_slice(&4u16.to_be_bytes());
    b.extend_from_slice(&(second as u32).to_be_bytes());
    b.extend_from_slice(&entries[..4 * 12]);
    b.extend_from_slice(&((count - 4) as u16).to_be_bytes());
    b.extend_from_slice(&0u32.to_be_bytes());
    b.extend_from_slice(&entries[4 * 12..]);
    altered_file(&b, |path| {
        check(&mut Engine::default(), path, "palette", "")
    });
}

#[test]
fn all_truncated_prefixes_error_cleanly() {
    let b = fs::read(fixture("palette.hdf")).unwrap();
    // libdf appends one unused byte; dropping only that byte is valid.
    let used_end = (10..10 + usize::from(u16_at(&b, 4)) * 12)
        .step_by(12)
        .filter(|&p| u16_at(&b, p) != 1)
        .map(|p| u32_at(&b, p + 4) + u32_at(&b, p + 8))
        .max()
        .unwrap();
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = dir.path().join("truncated.hdf");
    let mut engine = Engine::default();
    for length in 0..used_end {
        fs::write(&path, &b[..length]).unwrap();
        let err = engine
            .execute(&format!("imread('{}');", quoted(&path)))
            .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains(if length < 4 { "format" } else { "HDF4" }),
            "length {length}: {message}"
        );
    }
}

#[test]
fn malformed_descriptors_and_raster_metadata_are_bounded() {
    let original = fs::read(fixture("palette.hdf")).unwrap();
    let ri = descriptor(&original, 302);
    let id = u32_at(&original, descriptor(&original, 300) + 4);
    let rig = descriptor(&original, 306);
    let group = u32_at(&original, rig + 4);
    let pal = descriptor(&original, 301);
    let nt = u32_at(&original, descriptor(&original, 106) + 4);
    for (offset, value) in [
        (6, 4),
        (6, u32::MAX),
        (ri + 4, u32::MAX),
        (ri + 8, u32::MAX),
        (ri + 8, 1),
        (pal + 8, 767),
        (rig + 8, 11),
        (id, 0),
        (id, u32::MAX),
    ] {
        let mut b = original.clone();
        put32(&mut b, offset, value);
        // The huge dimension may be rejected by the shared image size guard.
        error(
            &b,
            if offset == id && value == u32::MAX {
                "limit"
            } else {
                "HDF4"
            },
        );
    }
    for (offset, value) in [(group + 2, 999), (id + 14, 99), (ri, 302 | 0x4000)] {
        let mut b = original.clone();
        put16(&mut b, offset, value);
        error(&b, "HDF4");
    }
    let mut b = original.clone();
    b[nt + 2] = 16;
    error(&b, "not supported yet");
    let mut b = original.clone();
    let legacy = descriptor(&b, 202);
    let duplicate = b[ri..ri + 12].to_vec();
    b[legacy..legacy + 12].copy_from_slice(&duplicate);
    error(&b, "duplicate tag/reference");
    let mut b = original;
    put16(&mut b, group + 8, 302);
    error(&b, "duplicate member");
}

#[test]
fn unsupported_compression_and_components_error_clearly() {
    // Spec compression tags: IMCOMP=12, JPEG=13/14.
    for (compression, scheme) in [(12, "IMCOMP"), (13, "JPEG"), (14, "JPEG")] {
        let mut b = fs::read(fixture("palette.hdf")).unwrap();
        let id = u32_at(&b, descriptor(&b, 300) + 4);
        put16(&mut b, id + 16, compression);
        error(&b, scheme);
        error(&b, "not supported yet");
    }
    let mut b = fs::read(fixture("legacy.hdf")).unwrap();
    let ri = descriptor(&b, 202);
    put16(&mut b, ri, 204);
    error(&b, "IMCOMP");

    let mut b = fs::read(fixture("rgb.hdf")).unwrap();
    let id = u32_at(&b, descriptor(&b, 300) + 4);
    put16(&mut b, id + 12, 4);
    error(&b, "not supported yet");
}

fn check_rgb(engine: &mut Engine, path: &Path, expected: &str, w: usize, h: usize) {
    engine
        .execute(&format!(
            "[X,map,alpha] = imread('{}'); assert(isa(X,'uint8')); \
             assert(isa(map,'double')); assert(isequal(size(map),[0 0])); \
             assert(isempty(alpha)); D = double(X); S = size(X);",
            quoted(path)
        ))
        .unwrap();
    assert_eq!(engine.variables["S"].data(), &[h as f64, w as f64, 3.0]);
    let pixels = fs::read(fixture(&format!("{expected}.pixels"))).unwrap();
    let mut column_major = Vec::with_capacity(h * w * 3);
    for ch in 0..3 {
        for c in 0..w {
            for r in 0..h {
                column_major.push(f64::from(pixels[(r * w + c) * 3 + ch]));
            }
        }
    }
    assert_eq!(engine.variables["D"].data(), column_major);
}

fn check_8bit_dims(engine: &mut Engine, path: &Path, expected: &str, w: usize, h: usize) {
    engine
        .execute(&format!(
            "[X,map,alpha] = imread('{}'); assert(isa(X,'uint8')); \
             assert(isa(map,'double')); assert(isempty(alpha)); D = double(X); S = size(X);",
            quoted(path)
        ))
        .unwrap();
    assert_eq!(engine.variables["S"].data(), &[h as f64, w as f64]);
    let pixels = fs::read(fixture(&format!("{expected}.pixels"))).unwrap();
    let mut column_major = Vec::with_capacity(h * w);
    for c in 0..w {
        for r in 0..h {
            column_major.push(f64::from(pixels[r * w + c]));
        }
    }
    assert_eq!(engine.variables["D"].data(), column_major);
    let palette = fs::read(fixture(&format!("{expected}.palette"))).unwrap();
    if palette.is_empty() {
        engine.execute("assert(isequal(size(map),[0 0]));").unwrap();
    } else {
        engine
            .execute("assert(isequal(size(map),[256 3]));")
            .unwrap();
    }
}

#[test]
fn rgb_interlace_modes_match_libdf() {
    let metadata: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/hdf4/expected.json")).unwrap();
    for name in ["rgb", "rgb_line", "rgb_plane"] {
        let info = &metadata["rgb"][name];
        let w = info["width"].as_u64().unwrap() as usize;
        let h = info["height"].as_u64().unwrap() as usize;
        check_rgb(
            &mut Engine::default(),
            &fixture(&format!("{name}.hdf")),
            name,
            w,
            h,
        );
    }
}

#[test]
fn rle_8bit_and_24bit_match_reference() {
    check(&mut Engine::default(), &fixture("rle.hdf"), "rle", "");
    let metadata: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/hdf4/expected.json")).unwrap();
    for name in ["rle_gray", "rle_edge"] {
        let info = &metadata["rle_extra"][name];
        let w = info["width"].as_u64().unwrap() as usize;
        let h = info["height"].as_u64().unwrap() as usize;
        check_8bit_dims(
            &mut Engine::default(),
            &fixture(&format!("{name}.hdf")),
            name,
            w,
            h,
        );
    }
    let rle24 = &metadata["rle_extra"]["rle24"];
    check_rgb(
        &mut Engine::default(),
        &fixture("rle24.hdf"),
        "rle24",
        rle24["width"].as_u64().unwrap() as usize,
        rle24["height"].as_u64().unwrap() as usize,
    );
}

#[test]
fn corrupt_rle_streams_error_cleanly() {
    error(&fs::read(fixture("rle_corrupt.hdf")).unwrap(), "RLE");

    let base = fs::read(fixture("rle.hdf")).unwrap();
    let ci_dd = descriptor(&base, 303);
    let ci_off = u32_at(&base, ci_dd + 4);
    // Zero-length run (0x00 and 0x80), run exceeding image size (0xff on 35-byte image),
    // truncated literal run (0x7f with <127 bytes), truncated repeat run (0x82 with no value).
    for payload in [
        vec![0x00],
        vec![0x80, 0x01],
        vec![0xff, 0x01],
        vec![0x05, 0x01, 0x02],
        vec![0x82],
    ] {
        let mut b = base.clone();
        let new_off = b.len();
        b.extend_from_slice(&payload);
        put32(&mut b, ci_dd + 4, new_off as u32);
        put32(&mut b, ci_dd + 8, payload.len() as u32);
        let _ = ci_off;
        error(&b, "RLE");
    }

    // Legacy CI8 (203) with uncompressed 35-byte data is not valid RLE and errors cleanly.
    let mut legacy = fs::read(fixture("legacy.hdf")).unwrap();
    let ri = descriptor(&legacy, 202);
    put16(&mut legacy, ri, 203);
    error(&legacy, "RLE");
}

#[test]
fn descriptor_and_workspace_limits() {
    let mut b = vec![0x0e, 0x03, 0x13, 0x01];
    // Two full blocks of NULL entries: reject the total slot count, even
    // though they would add no live descriptors to the lookup table.
    b.extend_from_slice(&u16::MAX.to_be_bytes());
    let next = 10 + 12 * usize::from(u16::MAX);
    b.extend_from_slice(&(next as u32).to_be_bytes());
    for _ in 0..u16::MAX {
        b.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    b.extend_from_slice(&[0, 2, 0, 0, 0, 0]);
    error(&b, "descriptor limit exceeded");
    let limits = Limits {
        memory_bytes: 2048,
        ..Limits::default()
    };
    let mut engine = Engine::with_limits(limits);
    let err = engine
        .execute(&format!("imread('{}');", quoted(&fixture("palette.hdf"))))
        .unwrap_err()
        .to_string();
    assert!(err.contains("HDF4 workspace"), "{err}");
}

struct ExpectedInfo<'a> {
    path: &'a Path,
    size: usize,
    version: &'a str,
    n_images: usize,
    w: usize,
    h: usize,
    bit_depth: usize,
    color_type: &'a str,
    compression: &'a str,
    interlace: &'a str,
    reference: u16,
}

fn check_imfinfo_row(engine: &mut Engine, expr: &str, expected: &ExpectedInfo<'_>) {
    engine
        .execute(&format!(
            "S_info = {expr}; \
             F_names = fieldnames(S_info); \
             assert(strcmp(S_info.Filename, '{}')); \
             assert(~isempty(S_info.FileModDate)); \
             assert(S_info.FileSize == {}); \
             assert(strcmp(S_info.Format, 'hdf')); \
             assert(strcmp(S_info.FormatVersion, '{}')); \
             assert(S_info.Width == {}); \
             assert(S_info.Height == {}); \
             assert(S_info.BitDepth == {}); \
             assert(strcmp(S_info.ColorType, '{}')); \
             assert(isa(S_info.FormatSignature, 'double') && isequal(S_info.FormatSignature, [14 3 19 1])); \
             assert(S_info.NumberOfImages == {}); \
             assert(strcmp(S_info.Compression, '{}')); \
             assert(strcmp(S_info.Interlace, '{}')); \
             assert(isa(S_info.Reference, 'double') && S_info.Reference == {});",
            quoted(expected.path),
            expected.size,
            expected.version,
            expected.w,
            expected.h,
            expected.bit_depth,
            expected.color_type,
            expected.n_images,
            expected.compression,
            expected.interlace,
            expected.reference,
        ))
        .unwrap();
}

#[test]
fn imfinfo_field_names_order_and_values_match_libdf() {
    let metadata: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/hdf4/expected.json")).unwrap();
    let expected_fields = [
        "Filename",
        "FileModDate",
        "FileSize",
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
        "NumberOfImages",
        "Compression",
        "Interlace",
        "Reference",
    ];
    let mut engine = Engine::default();
    let single_cases = [
        ("palette.hdf", 7, 5, 8, "indexed", "none", "none", 2),
        ("gray.hdf", 3, 2, 8, "grayscale", "none", "none", 2),
        ("legacy.hdf", 7, 5, 8, "indexed", "none", "none", 2),
        ("rle.hdf", 7, 5, 8, "indexed", "rle", "none", 2),
        ("rle_gray.hdf", 6, 4, 8, "grayscale", "rle", "none", 2),
        ("rgb.hdf", 3, 2, 24, "truecolor", "none", "pixel", 1),
        ("rgb_line.hdf", 5, 3, 24, "truecolor", "none", "line", 1),
        ("rgb_plane.hdf", 5, 3, 24, "truecolor", "none", "plane", 1),
        ("rle24.hdf", 4, 3, 24, "truecolor", "rle", "pixel", 1),
    ];
    for (name, w, h, bd, ct, comp, il, ref_num) in single_cases {
        let p = fixture(name);
        let sz = fs::metadata(&p).unwrap().len() as usize;
        for fmt_arg in ["", ", 'hdf'"] {
            let expr = format!("imfinfo('{}'{fmt_arg})", quoted(&p));
            engine
                .execute(&format!(
                    "I_all = {expr}; assert(isequal(size(I_all), [1 1]));"
                ))
                .unwrap();
            check_imfinfo_row(
                &mut engine,
                "I_all(1)",
                &ExpectedInfo {
                    path: &p,
                    size: sz,
                    version: "4.2.16",
                    n_images: 1,
                    w,
                    h,
                    bit_depth: bd,
                    color_type: ct,
                    compression: comp,
                    interlace: il,
                    reference: ref_num,
                },
            );
            for (idx, field) in expected_fields.iter().enumerate() {
                engine
                    .execute(&format!(
                        "assert(strcmp(F_names{{{}}}, '{field}'));",
                        idx + 1
                    ))
                    .unwrap_or_else(|e| panic!("{name} field {idx}: {e}"));
            }
            engine
                .execute(&format!(
                    "assert(numel(F_names) == {});",
                    expected_fields.len()
                ))
                .unwrap();
        }
    }

    // Multi-image three.hdf: 1x3 struct array in file order.
    let three_path = fixture("three.hdf");
    let three_size = fs::metadata(&three_path).unwrap().len() as usize;
    let three_meta = metadata["three"].as_array().unwrap();
    assert_eq!(three_meta.len(), 3);
    for fmt_arg in ["", ", 'hdf'"] {
        engine
            .execute(&format!(
                "I3 = imfinfo('{}'{fmt_arg}); assert(isequal(size(I3), [1 3]));",
                quoted(&three_path)
            ))
            .unwrap();
        for (idx, entry) in three_meta.iter().enumerate() {
            check_imfinfo_row(
                &mut engine,
                &format!("I3({})", idx + 1),
                &ExpectedInfo {
                    path: &three_path,
                    size: three_size,
                    version: "4.2.16",
                    n_images: 3,
                    w: entry["width"].as_u64().unwrap() as usize,
                    h: entry["height"].as_u64().unwrap() as usize,
                    bit_depth: entry["bit_depth"].as_u64().unwrap() as usize,
                    color_type: entry["color_type"].as_str().unwrap(),
                    compression: entry["compression"].as_str().unwrap(),
                    interlace: entry["interlace"].as_str().unwrap(),
                    reference: entry["reference"].as_u64().unwrap() as u16,
                },
            );
        }
    }

    // Missing version tag -> FormatVersion ''.
    let mut no_ver = fs::read(fixture("palette.hdf")).unwrap();
    let ver_dd = descriptor(&no_ver, 30);
    put16(&mut no_ver, ver_dd, 1);
    altered_file(&no_ver, |path| {
        let sz = fs::metadata(path).unwrap().len() as usize;
        check_imfinfo_row(
            &mut Engine::default(),
            &format!("imfinfo('{}')", quoted(path)),
            &ExpectedInfo {
                path,
                size: sz,
                version: "",
                n_images: 1,
                w: 7,
                h: 5,
                bit_depth: 8,
                color_type: "indexed",
                compression: "none",
                interlace: "none",
                reference: 2,
            },
        );
    });

    // Unsupported compression (IMCOMP=12, JPEG=13) still returns imfinfo row.
    for (compression, scheme) in [(12u16, "imcomp"), (13u16, "jpeg")] {
        let mut b = fs::read(fixture("palette.hdf")).unwrap();
        let id = u32_at(&b, descriptor(&b, 300) + 4);
        put16(&mut b, id + 16, compression);
        altered_file(&b, |path| {
            let sz = fs::metadata(path).unwrap().len() as usize;
            check_imfinfo_row(
                &mut Engine::default(),
                &format!("imfinfo('{}')", quoted(path)),
                &ExpectedInfo {
                    path,
                    size: sz,
                    version: "4.2.16",
                    n_images: 1,
                    w: 7,
                    h: 5,
                    bit_depth: 8,
                    color_type: "indexed",
                    compression: scheme,
                    interlace: "none",
                    reference: 2,
                },
            );
        });
    }
}

#[test]
fn imread_three_image_by_ref_and_default_match_libdf() {
    let metadata: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/hdf4/expected.json")).unwrap();
    let three_meta = metadata["three"].as_array().unwrap();
    let three_path = fixture("three.hdf");
    let mut engine = Engine::default();

    // Default (no ref) reads the first image in file order (three_1).
    let px1 = fs::read(fixture("three_1.pixels")).unwrap();
    let pal1 = fs::read(fixture("three_1.palette")).unwrap();
    let expected_pal1: Vec<f64> = (0..768)
        .map(|i| f64::from(pal1[(i % 256) * 3 + i / 256]) / 255.)
        .collect();
    let mut col1 = Vec::with_capacity(35);
    for c in 0..7 {
        for r in 0..5 {
            col1.push(f64::from(px1[r * 7 + c]));
        }
    }
    for fmt_arg in ["", ", 'hdf'"] {
        engine
            .execute(&format!(
                "[X1,map1,alpha1] = imread('{}'{fmt_arg}); assert(isa(X1,'uint8')); \
                 assert(isequal(size(X1),[5 7])); assert(isequal(size(map1),[256 3])); \
                 assert(isempty(alpha1)); D1 = double(X1); M1 = map1;",
                quoted(&three_path)
            ))
            .unwrap();
        assert_eq!(engine.variables["D1"].data(), col1);
        assert_eq!(engine.variables["M1"].data(), expected_pal1);
    }

    // Read each image by its reference number, both imread(f, ref) and imread(f, 'hdf', ref).
    let r1 = three_meta[0]["reference"].as_u64().unwrap();
    let r2 = three_meta[1]["reference"].as_u64().unwrap();
    let r3 = three_meta[2]["reference"].as_u64().unwrap();

    for fmt_arg in ["", ", 'hdf'"] {
        engine
            .execute(&format!(
                "[X1,map1,alpha1] = imread('{}'{fmt_arg}, {r1}); assert(isa(X1,'uint8')); \
                 assert(isequal(size(X1),[5 7])); assert(isequal(size(map1),[256 3])); \
                 assert(isempty(alpha1)); D1 = double(X1); M1 = map1;",
                quoted(&three_path)
            ))
            .unwrap();
        assert_eq!(engine.variables["D1"].data(), col1);
        assert_eq!(engine.variables["M1"].data(), expected_pal1);
        engine
            .execute(&format!(
                "[X,map,alpha] = imread('{}'{fmt_arg}, {r2}); assert(isa(X,'uint8')); \
                 assert(isequal(size(X),[3 4 3])); assert(isequal(size(map),[0 0])); \
                 assert(isempty(alpha)); D2 = double(X);",
                quoted(&three_path)
            ))
            .unwrap();
        let px2 = fs::read(fixture("three_2.pixels")).unwrap();
        let mut col2 = Vec::with_capacity(36);
        for ch in 0..3 {
            for c in 0..4 {
                for r in 0..3 {
                    col2.push(f64::from(px2[(r * 4 + c) * 3 + ch]));
                }
            }
        }
        assert_eq!(engine.variables["D2"].data(), col2);

        engine
            .execute(&format!(
                "[X3,map3,alpha3] = imread('{}'{fmt_arg}, {r3}); assert(isa(X3,'uint8')); \
                 assert(isequal(size(X3),[4 6])); assert(isequal(size(map3),[0 0])); \
                 assert(isempty(alpha3)); D3 = double(X3);",
                quoted(&three_path)
            ))
            .unwrap();
        let px3 = fs::read(fixture("three_3.pixels")).unwrap();
        let mut col3 = Vec::with_capacity(24);
        for c in 0..6 {
            for r in 0..4 {
                col3.push(f64::from(px3[r * 6 + c]));
            }
        }
        assert_eq!(engine.variables["D3"].data(), col3);
    }
}

#[test]
fn imread_ref_errors_and_non_hdf_third_arg() {
    let three_path = fixture("three.hdf");
    let mut engine = Engine::default();

    // Unknown ref names the ref.
    for expr in [
        format!("imread('{}', 99)", quoted(&three_path)),
        format!("imread('{}', 'hdf', 99)", quoted(&three_path)),
    ] {
        let msg = engine.execute(&expr).unwrap_err().to_string();
        assert!(msg.contains("99"), "expected 99 in error, got: {msg}");
    }

    // Non-integer / non-scalar / non-positive / string ref errors.
    for bad_ref in ["0", "-1", "1.5", "[1 2]", "NaN", "Inf", "'2'"] {
        for expr in [
            format!("imread('{}', 'hdf', {bad_ref})", quoted(&three_path)),
            format!("imread('{}', {bad_ref})", quoted(&three_path)),
        ] {
            if bad_ref == "'2'" && !expr.contains("'hdf'") {
                // imread(f, '2') treats '2' as format name, which also errors.
                assert!(engine.execute(&expr).is_err());
            } else {
                let msg = engine.execute(&expr).unwrap_err().to_string();
                assert!(
                    msg.contains("positive integer scalar"),
                    "bad_ref={bad_ref}: {msg}"
                );
            }
        }
    }

    // Non-HDF file with 3rd arg keeps its "not supported yet" error.
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let png = dir.path().join("sample.png");
    engine
        .execute(&format!("imwrite(uint8([1 2; 3 4]), '{}');", quoted(&png)))
        .unwrap();
    let msg3 = engine
        .execute(&format!("imread('{}', 'png', 1);", quoted(&png)))
        .unwrap_err()
        .to_string();
    assert!(
        msg3.contains("only imread(filename) and imread(filename, fmt) are supported yet"),
        "{msg3}"
    );

    let msg2 = engine
        .execute(&format!("imread('{}', 1);", quoted(&png)))
        .unwrap_err()
        .to_string();
    assert!(msg2.contains("character vector"), "{msg2}");
}

#[test]
fn imread_numeric_ref_rejects_options_and_reads_without_options() {
    let three_path = fixture("three.hdf");
    let mut engine = Engine::default();
    engine
        .execute(&format!(
            "info = imfinfo('{}'); r2 = info(2).Reference;",
            quoted(&three_path)
        ))
        .unwrap();
    let msg = engine
        .execute(&format!(
            "imread('{}', r2, 'PixelRegion', {{[1 2], [1 2]}})",
            quoted(&three_path)
        ))
        .unwrap_err()
        .to_string();
    assert!(
        msg.contains("only imread(filename) and imread(filename, fmt) are supported yet"),
        "expected unsupported-options error, got: {msg}"
    );
    engine
        .execute(&format!(
            "X = imread('{}', r2); assert(isequal(size(X), [3 4 3]));",
            quoted(&three_path)
        ))
        .unwrap();
}

#[test]
fn imfinfo_rejects_excessive_rig_count_without_panic() {
    let rig_count = matrust::script_containers::MAX_CELL_SLOTS / 11 + 1;
    let total_dds = rig_count + 3; // NT + ID + RI + RIGs
    let header_len = 4 + 6 + total_dds * 12;
    let nt_offset = header_len;
    let id_offset = nt_offset + 4;
    let ri_offset = id_offset + 20;
    let rig_data_offset = ri_offset + 1;

    let mut bytes = Vec::with_capacity(rig_data_offset + 8);
    bytes.extend_from_slice(&[0x0e, 0x03, 0x13, 0x01]);
    bytes.extend_from_slice(&(total_dds as u16).to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());

    let push_dd = |buf: &mut Vec<u8>, tag: u16, reference: u16, offset: usize, len: usize| {
        buf.extend_from_slice(&tag.to_be_bytes());
        buf.extend_from_slice(&reference.to_be_bytes());
        buf.extend_from_slice(&(offset as u32).to_be_bytes());
        buf.extend_from_slice(&(len as u32).to_be_bytes());
    };
    push_dd(&mut bytes, 106, 1, nt_offset, 4);
    push_dd(&mut bytes, 300, 1, id_offset, 20);
    push_dd(&mut bytes, 302, 1, ri_offset, 1);
    for r in 1..=rig_count {
        push_dd(&mut bytes, 306, r as u16, rig_data_offset, 8);
    }

    // NT: uint8 (DFNT_UINT8 = 21)
    bytes.extend_from_slice(&[1, 21, 8, 1]);
    // ID: 1x1, NT ref 1, 1 component, pixel interlace, no compression
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&106u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    // RI: 1x1 pixel
    bytes.push(42);
    // RIG data: ID(300, 1) + RI(302, 1)
    bytes.extend_from_slice(&300u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&302u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());

    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = dir.path().join("many_rigs.hdf");
    fs::write(&path, &bytes).unwrap();

    let mut engine = Engine::default();
    let msg = engine
        .execute(&format!("imfinfo('{}');", quoted(&path)))
        .unwrap_err()
        .to_string();
    assert!(
        msg.contains("imfinfo: HDF4 image count exceeds the struct array limit"),
        "expected struct array limit error, got: {msg}"
    );
}
