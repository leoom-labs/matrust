//! Tests for imwrite/imread/imfinfo of PBM/PGM/PPM/PNM, Sun raster (RAS), PCX and XWD.
//! References: the Netpbm format specs (pbm(5), pgm(5), ppm(5)) for the exact header and
//! raster bytes; Pillow 13 (PpmImagePlugin, PcxImagePlugin, SunImagePlugin) and a NumPy
//! parser (XWD, 32-bit RAS with the alpha byte first, byte-encoded RAS with padded rows as
//! ImageMagick/Netpbm read them; Pillow drops that padding) decoding the files in
//! tests/fixtures/image/imwrite_formats/files/, summarized in expected.json by
//! tool/refs/image/imwrite_formats.py (run with tool/ref-python.sh). Files written by
//! Pillow itself (pillow_*) check the readers against a second encoder.
//!
//! Regenerate: MATRUST_IMWRITE_FORMATS_DUMP=tests/fixtures/image/imwrite_formats/files
//! cargo test ... image_imwrite_formats::dump, then run the script.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/imwrite_formats"
);

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/imwrite_formats/expected.json"))
        .expect("valid expected.json")
}

fn in_folder() -> (Engine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    let p = dir.path().to_string_lossy().replace('\'', "''");
    e.execute(&format!("cd('{p}');")).unwrap();
    run(&mut e, INPUTS);
    (e, dir)
}

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("execution failed for `{code}`: {err}");
    }
}

fn err_text(e: &mut Engine, code: &str) -> String {
    e.execute(code)
        .expect_err(&format!("expected error for `{code}`"))
        .to_string()
}

fn num_vec(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({expr});"));
    e.variables["zz__"].data().to_vec()
}

/// Row-major interleaved samples (channel fastest), as Pillow/NumPy give them.
fn row_major(e: &mut Engine, expr: &str) -> Vec<f64> {
    num_vec(e, &format!("reshape(permute(double({expr}),[3 2 1]),1,[])"))
}

fn text_of(e: &Engine, name: &str) -> String {
    match e.array(name).unwrap() {
        Array::Character(c) => c.to_utf8(&AtomicBool::new(false)).unwrap(),
        other => panic!("{name} is not char: {other:?}"),
    }
}

fn class_of(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("zz__ = class({expr});"));
    text_of(e, "zz__")
}

fn json_nums(v: &Json) -> Vec<f64> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_f64().expect("number"))
        .collect()
}

/// The same arrays are defined in tool/refs/image/imwrite_formats.py.
const INPUTS: &str = "
L = logical([1 0 1 1 0; 0 1 0 0 1; 1 1 0 1 0; 0 0 1 1 1]);
G8 = uint8([0 255 128 192 200; 1 127 3 128 5; 250 250 250 250 250; 10 128 128 64 255]);
G16 = uint16([0 65535 257 1000 40000; 128 32767 32768 65280 5; 300 300 300 300 300; 12345 54321 2 65534 1]);
RGB = cat(3, G8, 255 - G8, uint8(reshape(10:10:200, 4, 5)));
X = uint8([0 1 2 3 0; 1 2 3 0 1; 2 3 0 1 2; 3 0 1 2 3]);
map = [0 0 0; 1 0 0; 0 0.5 1; 0.2 0.4 0.6];
map8 = round(map*255)/255;
gray = repmat((0:255)'/255, 1, 3);
R = uint8(zeros(3, 300)); R(1,:) = 7; R(2,1:2:end) = 128; R(2,2:2:end) = 197; R(2,100:180) = 128;
R(3,:) = mod(0:299, 256); R(3,250:299) = 200;
A8 = uint8([255 0 128 64 1; 2 3 4 5 6; 200 201 202 203 204; 9 8 7 6 5]);
";

/// (file, write statement, expected imread image, expected colormap or "").
const CASES: &[(&str, &str, &str, &str)] = &[
    ("pbm_L.pbm", "imwrite(L, 'pbm_L.pbm')", "L", ""),
    ("pbm_G8.pbm", "imwrite(G8, 'pbm_G8.pbm')", "G8 >= 128", ""),
    (
        "pbm_G16.pbm",
        "imwrite(G16, 'pbm_G16.pbm')",
        "im2uint8(G16) >= 128",
        "",
    ),
    ("pgm_L.pgm", "imwrite(L, 'pgm_L.pgm')", "uint8(L)*255", ""),
    ("pgm_G8.pgm", "imwrite(G8, 'pgm_G8.pgm')", "G8", ""),
    ("pgm_G16.pgm", "imwrite(G16, 'pgm_G16.pgm')", "G16", ""),
    (
        "ppm_L.ppm",
        "imwrite(L, 'ppm_L.ppm')",
        "repmat(uint8(L)*255, 1, 1, 3)",
        "",
    ),
    (
        "ppm_G8.ppm",
        "imwrite(G8, 'ppm_G8.ppm')",
        "repmat(G8, 1, 1, 3)",
        "",
    ),
    (
        "ppm_G16.ppm",
        "imwrite(G16, 'ppm_G16.ppm')",
        "repmat(G16, 1, 1, 3)",
        "",
    ),
    ("ppm_RGB.ppm", "imwrite(RGB, 'ppm_RGB.ppm')", "RGB", ""),
    (
        "ppm_X.ppm",
        "imwrite(X, map, 'ppm_X.ppm')",
        "im2uint8(ind2rgb(X, map))",
        "",
    ),
    ("pnm_L.pnm", "imwrite(L, 'pnm_L.pnm')", "L", ""),
    ("pnm_G8.pnm", "imwrite(G8, 'pnm_G8.pnm')", "G8", ""),
    ("pnm_G16.pnm", "imwrite(G16, 'pnm_G16.pnm')", "G16", ""),
    ("pnm_RGB.pnm", "imwrite(RGB, 'pnm_RGB.pnm')", "RGB", ""),
    (
        "pnm_X.pnm",
        "imwrite(X, map, 'pnm_X.pnm')",
        "im2uint8(ind2rgb(X, map))",
        "",
    ),
    (
        "pbm_L_ascii.pbm",
        "imwrite(L, 'pbm_L_ascii.pbm', 'Encoding', 'ASCII')",
        "L",
        "",
    ),
    (
        "pgm_G8_ascii.pgm",
        "imwrite(G8, 'pgm_G8_ascii.pgm', 'Encoding', 'ASCII')",
        "G8",
        "",
    ),
    (
        "pgm_G16_ascii.pgm",
        "imwrite(G16, 'pgm_G16_ascii.pgm', 'Encoding', 'ascii')",
        "G16",
        "",
    ),
    (
        "ppm_RGB_ascii.ppm",
        "imwrite(RGB, 'ppm_RGB_ascii.ppm', 'Encoding', 'ASCII')",
        "RGB",
        "",
    ),
    (
        "ppm_X_ascii.pnm",
        "imwrite(X, map, 'ppm_X_ascii.pnm', 'Encoding', 'ASCII')",
        "im2uint8(ind2rgb(X, map))",
        "",
    ),
    (
        "pgm_G8_max100.pgm",
        "imwrite(G8, 'pgm_G8_max100.pgm', 'MaxValue', 100)",
        "uint8(floor(double(G8)*100/255 + 0.5))",
        "",
    ),
    (
        "pgm_G8_max1000.pgm",
        "imwrite(G8, 'pgm_G8_max1000.pgm', 'MaxValue', 1000)",
        "uint16(floor(double(G8)*1000/255 + 0.5))",
        "",
    ),
    (
        "ppm_RGB_max1000.ppm",
        "imwrite(RGB, 'ppm_RGB_max1000.ppm', 'MaxValue', 1000, 'Encoding', 'rawbits')",
        "uint16(floor(double(RGB)*1000/255 + 0.5))",
        "",
    ),
    (
        "pgm_G16_max255.pgm",
        "imwrite(G16, 'pgm_G16_max255.pgm', 'MaxValue', 255)",
        "im2uint8(G16)",
        "",
    ),
    ("ras_L.ras", "imwrite(L, 'ras_L.ras')", "L", ""),
    ("ras_G8.ras", "imwrite(G8, 'ras_G8.ras')", "G8", ""),
    (
        "ras_G16.ras",
        "imwrite(G16, 'ras_G16.ras')",
        "im2uint8(G16)",
        "",
    ),
    ("ras_RGB.ras", "imwrite(RGB, 'ras_RGB.ras')", "RGB", ""),
    ("ras_X.ras", "imwrite(X, map, 'ras_X.ras')", "X", "map8"),
    (
        "ras_RGB_rgb.ras",
        "imwrite(RGB, 'ras_RGB_rgb.ras', 'Type', 'rgb')",
        "RGB",
        "",
    ),
    (
        "ras_RGB_alpha.ras",
        "imwrite(RGB, 'ras_RGB_alpha.ras', 'Alpha', A8)",
        "RGB",
        "",
    ),
    (
        "ras_R_std.ras",
        "imwrite(R, 'ras_R_std.ras', 'Type', 'standard')",
        "R",
        "",
    ),
    (
        "ras_R_rle.ras",
        "imwrite(R, 'ras_R_rle.ras', 'Type', 'rle')",
        "R",
        "",
    ),
    (
        "ras_X_rle.ras",
        "imwrite(X, map, 'ras_X_rle.ras', 'Type', 'rle')",
        "X",
        "map8",
    ),
    (
        "ras_L_rle.ras",
        "imwrite(L, 'ras_L_rle.ras', 'Type', 'rle')",
        "L",
        "",
    ),
    (
        "pcx_L.pcx",
        "imwrite(L, 'pcx_L.pcx')",
        "uint8(L)*255",
        "gray",
    ),
    ("pcx_G8.pcx", "imwrite(G8, 'pcx_G8.pcx')", "G8", "gray"),
    (
        "pcx_G16.pcx",
        "imwrite(G16, 'pcx_G16.pcx')",
        "im2uint8(G16)",
        "gray",
    ),
    ("pcx_RGB.pcx", "imwrite(RGB, 'pcx_RGB.pcx')", "RGB", ""),
    (
        "pcx_X.pcx",
        "imwrite(X, map, 'pcx_X.pcx')",
        "X",
        "[map8; zeros(252, 3)]",
    ),
    ("pcx_R.pcx", "imwrite(R, 'pcx_R.pcx')", "R", "gray"),
    (
        "pcx_RRGB.pcx",
        "imwrite(cat(3, R, fliplr(R), 255 - R), 'pcx_RRGB.pcx')",
        "cat(3, R, fliplr(R), 255 - R)",
        "",
    ),
    ("xwd_L.xwd", "imwrite(L, 'xwd_L.xwd')", "uint8(L)*255", ""),
    ("xwd_G8.xwd", "imwrite(G8, 'xwd_G8.xwd')", "G8", ""),
    (
        "xwd_G16.xwd",
        "imwrite(G16, 'xwd_G16.xwd')",
        "im2uint8(G16)",
        "",
    ),
    ("xwd_RGB.xwd", "imwrite(RGB, 'xwd_RGB.xwd')", "RGB", ""),
    ("xwd_X.xwd", "imwrite(X, map, 'xwd_X.xwd')", "X", "map8"),
];

#[test]
fn dump() {
    // Writes every case into $MATRUST_IMWRITE_FORMATS_DUMP (fixture regeneration only).
    let Ok(target) = std::env::var("MATRUST_IMWRITE_FORMATS_DUMP") else {
        return;
    };
    let (mut e, dir) = in_folder();
    fs::create_dir_all(&target).unwrap();
    for (file, stmt, _, _) in CASES {
        run(&mut e, &format!("{stmt};"));
        fs::copy(dir.path().join(file), Path::new(&target).join(file)).unwrap();
    }
}

#[test]
fn every_format_and_class_reads_back_exactly() {
    // Reference: Netpbm/Sun raster/PCX/XWD layouts; values are the documented class rules.
    let (mut e, _dir) = in_folder();
    for (file, stmt, want, want_map) in CASES {
        run(&mut e, &format!("{stmt}; [I, M] = imread('{file}');"));
        let want_class = class_of(&mut e, want);
        assert_eq!(class_of(&mut e, "I"), want_class, "{file}: class");
        run(&mut e, &format!("zz__ = size({want}); zz2__ = size(I);"));
        assert_eq!(
            e.variables["zz__"].data().to_vec(),
            e.variables["zz2__"].data().to_vec(),
            "{file}: size"
        );
        assert_eq!(
            num_vec(&mut e, "I"),
            num_vec(&mut e, want),
            "{file}: pixels"
        );
        if want_map.is_empty() {
            assert_eq!(num_vec(&mut e, "M"), Vec::<f64>::new(), "{file}: no map");
        } else {
            let got = num_vec(&mut e, "M");
            let exp = num_vec(&mut e, want_map);
            assert_eq!(got.len(), exp.len(), "{file}: map size");
            for (g, x) in got.iter().zip(&exp) {
                assert!((g - x).abs() < 1e-12, "{file}: map {g} vs {x}");
            }
        }
    }
}

#[test]
fn written_bytes_match_the_reference_decoded_files() {
    // Reference: Pillow 13 / NumPy decodes of these exact bytes (expected.json).
    let fx = fixture();
    let (mut e, dir) = in_folder();
    for (file, stmt, want, want_map) in CASES {
        run(&mut e, &format!("{stmt};"));
        let ours = fs::read(dir.path().join(file)).unwrap();
        let committed = fs::read(Path::new(FIXTURES).join("files").join(file)).unwrap();
        assert!(
            ours == committed,
            "{file}: bytes differ from the checked fixture"
        );
        let r = &fx["files"][file];
        assert!(r.is_object(), "{file}: missing from expected.json");
        let pixels = json_nums(&r["pixels"]);
        let mode = r["mode"].as_str().unwrap();
        // Pillow scales PNM samples with maxval other than 255/65535 to the full range;
        // the script records the raw (unscaled) samples next to them in "raw".
        let pixels = if r["raw"].is_array() {
            json_nums(&r["raw"])
        } else {
            pixels
        };
        let exp = row_major(&mut e, want);
        assert_eq!(pixels, exp, "{file}: reference pixels (mode {mode})");
        if mode == "P" && !want_map.is_empty() {
            let pal = json_nums(&r["palette"]);
            let k = num_vec(&mut e, &format!("size({want_map}, 1)"))[0] as usize;
            let exp_pal = row_major(&mut e, &format!("round({want_map}*255)"));
            assert_eq!(&pal[..3 * k], &exp_pal[..], "{file}: palette");
        }
    }
    // The 32-bit RAS alpha byte (NumPy parser, alpha first).
    assert_eq!(
        json_nums(&fx["files"]["ras_RGB_alpha.ras"]["alpha"]),
        row_major(&mut e, "A8")
    );
}

#[test]
fn pillow_written_files_read_back() {
    // Reference: files written by Pillow 13 from the same arrays (imwrite_formats.py).
    let (mut e, _dir) = in_folder();
    let dir = Path::new(FIXTURES).join("files");
    let p = |f: &str| dir.join(f).to_string_lossy().replace('\'', "''");
    for (file, want, want_map) in [
        ("pillow_L.pbm", "L", ""),
        ("pillow_G8.pgm", "G8", ""),
        ("pillow_RGB.ppm", "RGB", ""),
        ("pillow_G16.pgm", "G16", ""),
        ("pillow_X.pcx", "X", "[map8; zeros(252, 3)]"),
        ("pillow_RGB.pcx", "RGB", ""),
    ] {
        run(&mut e, &format!("[I, M] = imread('{}');", p(file)));
        assert_eq!(class_of(&mut e, "I"), class_of(&mut e, want), "{file}");
        assert_eq!(row_major(&mut e, "I"), row_major(&mut e, want), "{file}");
        if !want_map.is_empty() {
            let got = num_vec(&mut e, "M");
            let exp = num_vec(&mut e, want_map);
            assert_eq!(got.len(), exp.len(), "{file}: map size");
            for (g, x) in got.iter().zip(&exp) {
                assert!((g - x).abs() < 1e-12, "{file}: map");
            }
        }
    }
}

#[test]
fn netpbm_header_and_raster_bytes_follow_the_spec() {
    // Reference: Netpbm pbm(5)/pgm(5)/ppm(5): magic, width height, maxval, one whitespace.
    let (mut e, dir) = in_folder();
    let read = |f: &str| fs::read(dir.path().join(f)).unwrap();
    run(
        &mut e,
        "imwrite(G8, 'a.pgm', 'Encoding', 'ASCII'); imwrite(G8, 'r.pgm');
         imwrite(L, 'a.pbm', 'Encoding', 'ASCII'); imwrite(L, 'r.pbm');
         imwrite(RGB(1,1:2,:), 'r.ppm'); imwrite(G8(1,1:2), 'm.pgm', 'MaxValue', 1000);
         imwrite(uint8([1 2]), 'a.ppm', 'Encoding', 'ascii', 'MaxValue', 9);",
    );
    assert_eq!(
        read("a.pgm"),
        b"P2\n5 4\n255\n0 255 128 192 200\n1 127 3 128 5\n250 250 250 250 250\n10 128 128 64 255\n"
    );
    let mut raw = b"P5\n5 4\n255\n".to_vec();
    raw.extend([
        0, 255, 128, 192, 200, 1, 127, 3, 128, 5, 250, 250, 250, 250, 250, 10, 128, 128, 64, 255,
    ]);
    assert_eq!(read("r.pgm"), raw);
    // PBM: 1 is black (logical false); raw rows pad to a byte.
    assert_eq!(
        read("a.pbm"),
        b"P1\n5 4\n0 1 0 0 1\n1 0 1 1 0\n0 0 1 0 1\n1 1 0 0 0\n"
    );
    assert_eq!(read("r.pbm"), b"P4\n5 4\n\x48\xB0\x28\xC0".to_vec());
    assert_eq!(
        read("r.ppm"),
        b"P6\n2 1\n255\n\x00\xFF\x0A\xFF\x00\x32".to_vec()
    );
    // MaxValue above 255: two big-endian bytes per sample; 255 -> 1000 = 0x03E8.
    assert_eq!(read("m.pgm"), b"P5\n2 1\n1000\n\x00\x00\x03\xE8".to_vec());
    // MaxValue scaling: round(1*9/255) = 0, round(2*9/255) = 0; gray replicated in PPM.
    assert_eq!(read("a.ppm"), b"P3\n2 1\n9\n0 0 0 0 0 0\n".to_vec());
    // Lines of plain rasters stay within 70 characters.
    run(
        &mut e,
        "imwrite(uint16(60000*ones(1, 30)), 'w.pgm', 'Encoding', 'ASCII');",
    );
    let text = String::from_utf8(read("w.pgm")).unwrap();
    assert!(text.lines().all(|l| l.len() <= 70), "{text}");
    assert_eq!(text.split_whitespace().count(), 4 + 30);
}

#[test]
fn rle_files_decode_equal_to_raw() {
    // Reference: Sun raster byte-encoding and PCX RLE (Pillow decodes in expected.json).
    let (mut e, dir) = in_folder();
    run(
        &mut e,
        "imwrite(R, 's.ras'); imwrite(R, 'c.ras', 'Type', 'rle');
         a = imread('s.ras'); b = imread('c.ras');
         imwrite(R, 'p.pcx'); [c, cm] = imread('p.pcx');",
    );
    assert_eq!(num_vec(&mut e, "a"), num_vec(&mut e, "b"));
    assert_eq!(num_vec(&mut e, "a"), num_vec(&mut e, "R"));
    assert_eq!(num_vec(&mut e, "c"), num_vec(&mut e, "R"));
    let std_len = fs::metadata(dir.path().join("s.ras")).unwrap().len();
    let rle_len = fs::metadata(dir.path().join("c.ras")).unwrap().len();
    assert!(rle_len < std_len, "{rle_len} vs {std_len}");
    let rle = fs::read(dir.path().join("c.ras")).unwrap();
    // Header: magic, 300 x 3, depth 8, type 2 (byte-encoded), no map.
    assert_eq!(&rle[..4], &[0x59, 0xA6, 0x6A, 0x95]);
    assert_eq!(u32::from_be_bytes(rle[20..24].try_into().unwrap()), 2);
    assert_eq!(
        u32::from_be_bytes(rle[16..20].try_into().unwrap()) as usize,
        rle.len() - 32
    );
    // Row 1: 300 sevens = runs of 256 and 44.
    assert_eq!(&rle[32..38], &[0x80, 255, 7, 0x80, 43, 7]);
    let pcx = fs::read(dir.path().join("p.pcx")).unwrap();
    // Row 1 of the PCX: 63+63+63+63+48 sevens.
    assert_eq!(&pcx[128..130], &[0xFF, 7]);
    assert_eq!(&pcx[136..138], &[0xF0, 7]);
    assert_eq!(pcx[pcx.len() - 769], 0x0C);
}

#[test]
fn ras_alpha_type_and_imfinfo() {
    // Reference: Sun raster header fields; 32-bit pixels carry the alpha byte first.
    let (mut e, dir) = in_folder();
    run(
        &mut e,
        "imwrite(RGB, 'a.ras', 'Alpha', A8); [I, M, A] = imread('a.ras');
         imwrite(RGB, 'b.ras', 'type', 'RGB');
         info = imfinfo('a.ras'); w = info.Width; h = info.Height; d = info.BitDepth;
         f = info.Format; ct = info.ColorType;",
    );
    assert_eq!(num_vec(&mut e, "I"), num_vec(&mut e, "RGB"));
    assert_eq!(num_vec(&mut e, "A"), num_vec(&mut e, "A8"));
    assert_eq!(num_vec(&mut e, "M"), Vec::<f64>::new());
    assert_eq!(num_vec(&mut e, "[w h d]"), vec![5., 4., 32.]);
    assert_eq!(text_of(&e, "f"), "ras");
    let a = fs::read(dir.path().join("a.ras")).unwrap();
    // First pixel: alpha 255, then B G R = 10 255 0.
    assert_eq!(&a[32..36], &[255, 10, 255, 0]);
    let b = fs::read(dir.path().join("b.ras")).unwrap();
    assert_eq!(u32::from_be_bytes(b[20..24].try_into().unwrap()), 3);
    assert_eq!(&b[32..35], &[0, 255, 10]);
}

#[test]
fn imfinfo_reports_each_format() {
    // Reference: header fields of the files written here (Netpbm, Sun raster, PCX, XWD).
    let (mut e, _dir) = in_folder();
    for (stmt, file, fmt, depth, color) in [
        ("imwrite(L, 'i.pbm')", "i.pbm", "PBM", 1., "grayscale"),
        ("imwrite(G16, 'i.pgm')", "i.pgm", "PGM", 16., "grayscale"),
        ("imwrite(RGB, 'i.ppm')", "i.ppm", "PPM", 24., "truecolor"),
        ("imwrite(X, map, 'i.ras')", "i.ras", "ras", 8., "indexed"),
        ("imwrite(RGB, 'i.pcx')", "i.pcx", "pcx", 24., "truecolor"),
        ("imwrite(X, map, 'j.pcx')", "j.pcx", "pcx", 8., "indexed"),
        ("imwrite(G8, 'i.xwd')", "i.xwd", "xwd", 8., "grayscale"),
        ("imwrite(RGB, 'j.xwd')", "j.xwd", "xwd", 24., "truecolor"),
    ] {
        run(
            &mut e,
            &format!(
                "{stmt}; info = imfinfo('{file}'); f = info.Format; ct = info.ColorType;
                 v = [info.Width info.Height info.BitDepth];"
            ),
        );
        assert_eq!(text_of(&e, "f"), fmt, "{file}");
        assert_eq!(text_of(&e, "ct"), color, "{file}");
        assert_eq!(num_vec(&mut e, "v"), vec![5., 4., depth], "{file}");
    }
    run(
        &mut e,
        "imwrite(G8, 'k.pgm', 'Encoding', 'ASCII', 'MaxValue', 100); info = imfinfo('k.pgm');
         enc = info.Encoding; mv = info.MaxValue; I = imread('k.pgm', 'pnm');",
    );
    assert_eq!(text_of(&e, "enc"), "ASCII");
    assert_eq!(num_vec(&mut e, "mv"), vec![100.]);
    assert_eq!(class_of(&mut e, "I"), "uint8");
}

#[test]
fn bad_parameters_and_data_are_rejected() {
    // Reference: documented parameter values and data classes per format.
    let (mut e, _dir) = in_folder();
    for (code, needle) in [
        (
            "imwrite(G8, 'x.pgm', 'Encoding', 'binary')",
            "Encoding must be 'ASCII' or 'rawbits'",
        ),
        (
            "imwrite(G8, 'x.pgm', 'MaxValue', 0)",
            "MaxValue must be an integer scalar from 1 to 65535",
        ),
        (
            "imwrite(G8, 'x.pgm', 'MaxValue', 65536)",
            "MaxValue must be an integer scalar from 1 to 65535",
        ),
        (
            "imwrite(G8, 'x.ppm', 'MaxValue', 2.5)",
            "MaxValue must be an integer scalar from 1 to 65535",
        ),
        (
            "imwrite(G8, 'x.ppm', 'MaxValue', [1 2])",
            "MaxValue must be an integer scalar from 1 to 65535",
        ),
        (
            "imwrite(L, 'x.pbm', 'MaxValue', 1)",
            "MaxValue is available only for PGM and PPM",
        ),
        ("imwrite(RGB, 'x.pgm')", "PGM files hold MxN grayscale data"),
        (
            "imwrite(X, map, 'x.pbm')",
            "PBM files hold MxN bilevel data",
        ),
        (
            "imwrite(G8, 'x.pgm', 'Quality', 5)",
            "the PGM parameter 'quality' is not supported",
        ),
        (
            "imwrite(G8, 'x.ras', 'Type', 'packed')",
            "RAS Type must be 'standard', 'rgb', or 'rle'",
        ),
        (
            "imwrite(RGB, 'x.ras', 'Type', 'rle')",
            "'rle' encodes only 1-bit and 8-bit images",
        ),
        (
            "imwrite(RGB, 'x.ras', 'Alpha', A8(1:2,:))",
            "RAS Alpha must be an MxN array",
        ),
        (
            "imwrite(G8, 'x.ras', 'Alpha', A8)",
            "RAS Alpha needs an MxNx3 truecolor image",
        ),
        (
            "imwrite(G8, 'x.pcx', 'Compression', 'none')",
            "the PCX parameter 'compression' is not supported",
        ),
        (
            "imwrite(G8, 'x.xwd', 'Alpha', G8)",
            "the XWD parameter 'alpha' is not supported",
        ),
        ("imwrite(int8(G8), 'x.xwd')", "Instead its type was int8"),
        (
            "imwrite(X, [0 0 0; 1 1 1], 'x.pcx')",
            "Index values must be valid rows of the colormap",
        ),
        (
            "imwrite(cat(3, G8, G8), 'x.ras')",
            "RAS image data must be either MxN or MxNx3",
        ),
        (
            "imwrite(G8, 'x.ppm', 'Encoding')",
            "Parameter names and values must come in pairs",
        ),
    ] {
        let err = err_text(&mut e, code);
        assert!(err.contains(needle), "{code}: {err}");
    }
    // A damaged file is rejected, not read.
    run(&mut e, "imwrite(G8, 't.pgm'); fid = fopen('t.pgm', 'r'); b = fread(fid, Inf, 'uint8=>uint8'); fclose(fid);
                 fid = fopen('u.pgm', 'w'); fwrite(fid, b(1:end-3)); fclose(fid);");
    let err = err_text(&mut e, "imread('u.pgm')");
    assert!(err.contains("truncated or damaged"), "{err}");
}

#[test]
fn pcx_truncated_padded_scanlines_are_rejected() {
    let (mut e, dir) = in_folder();
    let mut header = [0u8; 128];
    header[0] = 10;
    header[1] = 5;
    header[2] = 1;
    header[3] = 8;
    header[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
    header[65] = 3;
    header[66..68].copy_from_slice(&65534u16.to_le_bytes());
    fs::write(dir.path().join("truncated.pcx"), header).unwrap();
    let err = err_text(&mut e, "imread('truncated.pcx')");
    assert!(err.contains("truncated") || err.contains("limit"), "{err}");
}

#[test]
fn netpbm_missing_raster_rejected_before_allocation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad.ppm");
    fs::write(&file, b"P6\n4096 4096\n255\n").unwrap();
    let mut e = Engine::default();
    assert!(e.execute(&format!("imread('{}')", file.display())).is_err());
}
