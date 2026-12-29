//! Tests for 12-bit and lossless JPEG: imwrite(A, f, 'BitDepth', 12) (extended sequential
//! DCT, SOF1), imwrite(A, f, 'Mode', 'lossless', 'BitDepth', 8 | 12 | 16) (SOF3) and
//! imread / imfinfo of such files.
//!
//! Reference: libjpeg-turbo 3.2.1 through imagecodecs 2026.11.11, driven by
//! tool/refs/image/image_jpeg_ext.py (its header says how it is run):
//! * tests/fixtures/image/image_jpeg_ext/ref_*.jpg were written by libjpeg-turbo from the
//!   NumPy arrays of the script (the Rust side builds the same arrays from the same integer
//!   formulas; their SHA-256 is checked against expected.json["images"]). The lossless ones
//!   must decode to the array itself; for the 12-bit lossy ones ref_*.u16 holds the pixels
//!   libjpeg-turbo decodes.
//! * hand_*.jpg cover what that encoder does not offer (restart intervals, a point
//!   transform, 16-bit quantization table entries): built by the script from ITU-T T.81 and
//!   kept only after libjpeg-turbo decoded them.
//! * expected.json["ours"] pins the SHA-256 of the files MatRust's imwrite writes; the
//!   script pinned each one only after libjpeg-turbo decoded it: to the source pixels for the
//!   lossless files, and above the PSNR bound of the script for the 12-bit lossy ones
//!   (`--check-ours`). ours_*.u16 holds libjpeg-turbo's pixels of two of the lossy files.
//!
//! Regenerate: the script without arguments; then
//! MATRUST_JPEG_EXT_DUMP=<dir> cargo test ... image_jpeg_ext::dump and the script with
//! --check-ours <dir>.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/image_jpeg_ext"
);

/// The test images as MATLAB code: the same integer formulas as images() in the reference
/// script.
const IMAGES: [(&str, &str); 7] = [
    (
        "g12",
        "[c, r] = meshgrid(0:32, 0:26);
         S_g12 = uint16(40*r + 50*c + 9*mod(r.*c, 7) + max(0, 1200 - 12*(r - 13).^2 - 9*(c - 16).^2));",
    ),
    (
        "c12",
        "[c, r] = meshgrid(0:21, 0:18);
         S_c12 = uint16(cat(3, 150*r + 50*c + 5*mod(r.*c, 11), 4095 - 90*c - 60*r - 7*mod(r + 2*c, 5), ...
             max(0, 3500 - 30*(r - 9).^2 - 25*(c - 11).^2) + 3*mod(r.*r + c, 13)));",
    ),
    (
        "g16",
        "[c, r] = meshgrid(0:30, 0:22);
         S_g16 = uint16(mod(2621*r.*c + 977*r + 331*c.*c, 65536)); S_g16(1, 1:4) = [0 32768 0 65535];",
    ),
    (
        "g8",
        "[c, r] = meshgrid(0:26, 0:19);
         S_g8 = uint8(mod(9*r + 5*c + 2*mod(r.*c, 9), 256));",
    ),
    (
        "c8",
        "[c, r] = meshgrid(0:21, 0:16);
         S_c8 = uint8(cat(3, mod(13*r + 3*c, 256), 255 - 9*c - 2*mod(r.*c, 6), ...
             mod(7*r.*r + 5*c + 40*mod(r + c, 2), 256)));",
    ),
    // One row whose 17 difference categories occur 1, 1, 2, 3, 5, ... times: with the
    // reserved code the Huffman tree is 17 levels deep and has to be shortened to 16 bits.
    (
        "fib",
        "n = [1 1 2 3 5 8 13 21 34 55 89 144 233 377 610 987 1597];
         S_fib = uint16(mod(32768 + cumsum(repelem([32768, 2.^(14:-1:0), 0], n)), 65536));",
    ),
    // The largest coefficients (a checkerboard of 0 and 4095) beside pseudo-noise.
    (
        "n12",
        "[c, r] = meshgrid(0:39, 0:23);
         S_n12 = uint16((c < 16) .* (4095 * mod(r + c, 2)) + (c >= 16) .* mod(37*r.*r + 91*c.*c + 53*r.*c + 7*r, 4096));",
    ),
];

/// The files of expected.json["ours"]: name, image, imwrite arguments.
const OURS: [(&str, &str, &str); 13] = [
    ("g8_ll", "g8", "'Mode', 'lossless'"),
    ("g12_ll", "g12", "'Mode', 'lossless', 'BitDepth', 12"),
    ("g16_ll", "g16", "'BitDepth', 16, 'Mode', 'lossless'"),
    ("c8_ll", "c8", "'Mode', 'lossless', 'BitDepth', 8"),
    ("c12_ll", "c12", "'Mode', 'lossless', 'BitDepth', 12"),
    ("fib_ll", "fib", "'Mode', 'lossless', 'BitDepth', 16"),
    ("g12_q10", "g12", "'BitDepth', 12, 'Quality', 10"),
    ("g12_q75", "g12", "'BitDepth', 12"),
    ("g12_q100", "g12", "'BitDepth', 12, 'Quality', 100"),
    ("c12_q75", "c12", "'BitDepth', 12, 'Mode', 'lossy'"),
    ("c12_q100", "c12", "'BitDepth', 12, 'Quality', 100"),
    ("n12_q40", "n12", "'BitDepth', 12, 'Quality', 40"),
    ("n12_q100", "n12", "'BitDepth', 12, 'Quality', 100"),
];

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_jpeg_ext/expected.json"))
        .expect("valid expected.json")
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

fn text_of(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("zt__ = {expr};"));
    match e.array("zt__").unwrap() {
        Array::Character(c) => c.to_utf8(&AtomicBool::new(false)).unwrap(),
        other => panic!("{expr} is not char: {other:?}"),
    }
}

fn quote(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The pixels of an image row by row, channels interleaved.
fn pixels(e: &mut Engine, expr: &str) -> Vec<f64> {
    num_vec(e, &format!("permute({expr}, [3 2 1])"))
}

/// Little-endian uint16 pixels of a fixture file, row by row, channels interleaved.
fn u16_file(name: &str) -> Vec<f64> {
    fs::read(Path::new(FIXTURES).join(name))
        .unwrap()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f64::from(u16::from_le_bytes(*b)))
        .collect()
}

fn psnr(a: &[f64], b: &[f64], peak: f64) -> f64 {
    assert_eq!(a.len(), b.len());
    let mse = a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>() / a.len() as f64;
    10. * (peak * peak / mse).log10()
}

fn worst(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0., f64::max)
}

/// An engine in an empty folder with every test image defined as S_<name>, each checked
/// against the reference array (class, size and SHA-256 of the row-major bytes).
fn session() -> (Engine, tempfile::TempDir, Json) {
    let fx = fixture();
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quote(dir.path())));
    for (name, code) in IMAGES {
        run(&mut e, code);
        let want = &fx["images"][name];
        let class = want["class"].as_str().unwrap();
        assert_eq!(
            text_of(&mut e, &format!("class(S_{name})")),
            class,
            "{name}"
        );
        assert_eq!(
            num_vec(
                &mut e,
                &format!("[size(S_{name}, 1), size(S_{name}, 2), size(S_{name}, 3)]")
            ),
            ["height", "width", "channels"].map(|k| want[k].as_f64().unwrap()),
            "{name}: size"
        );
        let bytes: Vec<u8> = pixels(&mut e, &format!("S_{name}"))
            .iter()
            .flat_map(|&v| {
                let v = v as u16;
                if class == "uint8" {
                    vec![v as u8]
                } else {
                    v.to_le_bytes().to_vec()
                }
            })
            .collect();
        assert_eq!(
            hex(&Sha256::digest(&bytes)),
            want["sha256"].as_str().unwrap(),
            "{name}: the image is not the reference array"
        );
    }
    (e, dir, fx)
}

/// Peak-to-peak bits of the test image `name`.
fn bits_of(fx: &Json, name: &str) -> u32 {
    fx["images"][name]["bits"].as_u64().unwrap() as u32
}

#[test]
fn lossless_files_round_trip_exactly() {
    let (mut e, _dir, _) = session();
    // Every test image at its own depth, and deeper files of the same data.
    for (image, depths) in [
        ("g8", &[8][..]),
        ("c8", &[8][..]),
        ("g12", &[12, 16][..]),
        ("c12", &[12][..]),
        ("g16", &[16][..]),
        ("fib", &[16][..]),
        ("n12", &[12, 16][..]),
    ] {
        for depth in depths {
            run(
                &mut e,
                &format!(
                    "imwrite(S_{image}, 'r.jpg', 'Mode', 'lossless', 'BitDepth', {depth});
                     [B, map, alpha] = imread('r.jpg');
                     ok = [isequal(B, S_{image}), strcmp(class(B), class(S_{image})), isempty(map), isempty(alpha)];"
                ),
            );
            assert_eq!(num_vec(&mut e, "ok"), [1.; 4], "{image} at {depth} bits");
        }
    }
    // 'Mode' alone: 8 bits. Sizes of one row, one column and one pixel; constant data
    // (a single Huffman code) and the extreme differences.
    for data in [
        "uint8(200)",
        "uint8([0 255 0 255 128])",
        "uint8((0:17)' * 15)",
        "uint8(zeros(9, 13))",
        "uint8(cat(3, 7, 250, 99))",
    ] {
        run(
            &mut e,
            &format!(
                "A = {data}; imwrite(A, 's.jpg', 'Mode', 'lossless'); B = imread('s.jpg');
                 ok = isequal(B, A) && isa(B, 'uint8');"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{data}");
    }
    for data in [
        "uint16(40000)",
        "uint16(0:5000:65000)",
        "uint16([65535; 0; 32768; 0; 32767; 65535])",
        "uint16(65535 * ones(5, 7))",
        "uint16(zeros(3, 4))",
        "uint16(mod((0:399) * 7919, 65536))",
    ] {
        run(
            &mut e,
            &format!(
                "A = {data}; imwrite(A, 's.jpg', 'BitDepth', 16, 'Mode', 'lossless'); B = imread('s.jpg');
                 ok = isequal(B, A) && isa(B, 'uint16');"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{data}");
    }
    // Floating-point and logical data scale to the bit depth (as the 8-bit files).
    run(
        &mut e,
        "D = [0 0.25 0.5; 0.75 1 2; -1 NaN 0.1];
         imwrite(D, 'd8.jpg', 'Mode', 'lossless');
         imwrite(D, 'd12.jpg', 'Mode', 'lossless', 'BitDepth', 12);
         imwrite(single(D), 'd16.jpg', 'Mode', 'lossless', 'BitDepth', 16);
         imwrite(D > 0.4, 'l12.jpg', 'Mode', 'lossless', 'BitDepth', 12);
         d8 = imread('d8.jpg'); d12 = imread('d12.jpg'); d16 = imread('d16.jpg'); l12 = imread('l12.jpg');",
    );
    assert_eq!(text_of(&mut e, "class(d8)"), "uint8");
    assert_eq!(
        num_vec(&mut e, "d8'"),
        [0., 64., 128., 191., 255., 255., 0., 255., 26.]
    );
    assert_eq!(text_of(&mut e, "class(d12)"), "uint16");
    assert_eq!(
        num_vec(&mut e, "d12'"),
        [0., 1024., 2048., 3071., 4095., 4095., 0., 4095., 410.]
    );
    assert_eq!(
        num_vec(&mut e, "d16'"),
        [
            0., 16384., 32768., 49151., 65535., 65535., 0., 65535., 6554.
        ]
    );
    assert_eq!(
        num_vec(&mut e, "l12'"),
        [0., 0., 4095., 4095., 4095., 4095., 0., 0., 0.]
    );
    // An indexed image is written as its RGB colours.
    run(
        &mut e,
        "imwrite(uint8([0 1; 2 1]), [0 0 0; 1 0 0; 0 0.5 1], 'i.jpg', 'Mode', 'lossless'); I = imread('i.jpg');",
    );
    assert_eq!(num_vec(&mut e, "size(I)"), [2., 2., 3.]);
    assert_eq!(
        pixels(&mut e, "I"),
        [0., 0., 0., 255., 0., 0., 0., 128., 255., 255., 0., 0.]
    );
}

#[test]
fn twelve_bit_lossy_files_meet_the_psnr_bound() {
    let (mut e, dir, _) = session();
    // PSNR bounds in dB against the source, peak 4095, at quality 10, 75 and 100
    // (libjpeg-turbo reaches 53.6 dB on g12 and 48.4 dB on c12 at quality 75 without
    // subsampling: expected.json["lossy"]).
    for (image, bounds) in [("g12", [42., 50., 80.]), ("c12", [36., 45., 70.])] {
        let source = pixels(&mut e, &format!("S_{image}"));
        let mut sizes = Vec::new();
        let mut levels = Vec::new();
        for (quality, bound) in [10, 75, 100].into_iter().zip(bounds) {
            run(
                &mut e,
                &format!(
                    "imwrite(S_{image}, 'q.jpg', 'BitDepth', 12, 'Quality', {quality}); A = imread('q.jpg');
                     ok = [isa(A, 'uint16'), isequal(size(A), size(S_{image})), max(A(:)) <= 4095];"
                ),
            );
            assert_eq!(num_vec(&mut e, "ok"), [1.; 3], "{image} at {quality}");
            let decoded = pixels(&mut e, "A");
            let level = psnr(&decoded, &source, 4095.);
            assert!(
                level >= bound,
                "{image} at quality {quality}: PSNR {level:.2} dB is under {bound} dB"
            );
            levels.push(level);
            sizes.push(fs::metadata(dir.path().join("q.jpg")).unwrap().len());
            if quality == 100 {
                // Unit quantization steps: only the rounding of the coefficients (and
                // of the colour transform) is lost.
                let most = if image == "g12" { 2. } else { 4. };
                assert!(worst(&decoded, &source) <= most, "{image} at quality 100");
            }
        }
        assert!(levels[0] < levels[1] && levels[1] < levels[2], "{levels:?}");
        assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
        // The default quality is 75.
        run(
            &mut e,
            &format!(
                "imwrite(S_{image}, 'd.jpg', 'BitDepth', 12); imwrite(S_{image}, 'e.jpg', 'BitDepth', 12, 'Quality', 75);"
            ),
        );
        assert_eq!(
            fs::read(dir.path().join("d.jpg")).unwrap(),
            fs::read(dir.path().join("e.jpg")).unwrap()
        );
    }
    // Floating-point data in [0, 1] takes the 12-bit range; sizes that are not whole
    // blocks, down to one pixel.
    run(
        &mut e,
        "[c, r] = meshgrid(0:40, 0:28); D = (r + 2*c) / 110;
         imwrite(D, 'f.jpg', 'BitDepth', 12, 'Quality', 95); F = imread('f.jpg');
         worst = max(abs(double(F(:)) - round(D(:) * 4095)));
         imwrite(uint16(3000), 'p.jpg', 'BitDepth', 12); P = imread('p.jpg');
         imwrite(uint16(100 * (1:9)), 'w.jpg', 'BitDepth', 12, 'Quality', 100); W = imread('w.jpg');",
    );
    assert_eq!(num_vec(&mut e, "size(F)"), [29., 41.]);
    assert!(num_vec(&mut e, "worst")[0] <= 8.);
    assert_eq!(num_vec(&mut e, "P"), [3000.]);
    assert_eq!(num_vec(&mut e, "size(W)"), [1., 9.]);
    assert!(num_vec(&mut e, "max(abs(double(W) - 100 * (1:9)))")[0] <= 2.);
}

#[test]
fn libjpeg_turbo_written_files_decode_to_the_reference_pixels() {
    let (mut e, _dir, fx) = session();
    let lossless = fx["lossless"].as_array().unwrap();
    assert!(lossless.len() >= 16);
    for entry in lossless {
        let (file, image) = (
            entry["file"].as_str().unwrap(),
            entry["image"].as_str().unwrap(),
        );
        let point = entry["point"].as_u64().unwrap();
        run(
            &mut e,
            &format!(
                "A = imread('{}'); ok = [strcmp(class(A), class(S_{image})), isequal(size(A), size(S_{image}))];",
                quote(&Path::new(FIXTURES).join(file))
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.; 2], "{file}: class and size");
        // A point transform drops the low bits of the source.
        let expected: Vec<f64> = pixels(&mut e, &format!("S_{image}"))
            .iter()
            .map(|&v| f64::from(((v as u32) >> point) << point))
            .collect();
        assert_eq!(pixels(&mut e, "A"), expected, "{file}");
        // imfinfo: the depth over all samples and the lossless process.
        run(
            &mut e,
            &format!("i = imfinfo('{}');", quote(&Path::new(FIXTURES).join(file))),
        );
        let samples = entry["samples"].as_f64().unwrap();
        assert_eq!(
            num_vec(&mut e, "[i.BitDepth, i.NumberOfSamples]"),
            [f64::from(bits_of(&fx, image)) * samples, samples],
            "{file}"
        );
        assert_eq!(text_of(&mut e, "i.CodingProcess"), "Lossless", "{file}");
    }
    let lossy = fx["lossy"].as_array().unwrap();
    assert_eq!(lossy.len(), 7);
    for entry in lossy {
        let (file, image) = (
            entry["file"].as_str().unwrap(),
            entry["image"].as_str().unwrap(),
        );
        run(
            &mut e,
            &format!(
                "A = imread('{}'); ok = [isa(A, 'uint16'), isequal(size(A), size(S_{image}))];",
                quote(&Path::new(FIXTURES).join(file))
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.; 2], "{file}: class and size");
        let decoded = pixels(&mut e, "A");
        // libjpeg-turbo's own pixels: the inverse DCT is an integer approximation on
        // both sides, so a sample may differ by one level of 4095, and by up to three
        // after the colour transform.
        let reference = u16_file(entry["pixels"].as_str().unwrap());
        let most = if image == "c12" { 3. } else { 1. };
        let off = worst(&decoded, &reference);
        assert!(
            off <= most,
            "{file}: {off} levels from libjpeg-turbo's pixels"
        );
        let source = pixels(&mut e, &format!("S_{image}"));
        let level = psnr(&decoded, &source, 4095.);
        let want = entry["psnr"].as_f64().unwrap();
        assert!(
            (level - want).abs() < 0.05,
            "{file}: PSNR {level:.3} dB, libjpeg-turbo decodes to {want} dB"
        );
        run(
            &mut e,
            &format!("i = imfinfo('{}');", quote(&Path::new(FIXTURES).join(file))),
        );
        let samples = if image == "c12" { 3. } else { 1. };
        assert_eq!(
            num_vec(&mut e, "[i.BitDepth, i.NumberOfSamples]"),
            [12. * samples, samples],
            "{file}"
        );
        assert_eq!(text_of(&mut e, "i.CodingProcess"), "Sequential", "{file}");
    }
}

#[test]
fn written_files_are_the_bytes_the_reference_decoded() {
    let (mut e, dir, fx) = session();
    for (name, image, arguments) in OURS {
        run(
            &mut e,
            &format!("imwrite(S_{image}, 'o.jpg', {arguments}); A = imread('o.jpg');"),
        );
        let bytes = fs::read(dir.path().join("o.jpg")).unwrap();
        let pinned = &fx["ours"][name];
        assert_eq!(
            hex(&Sha256::digest(&bytes)),
            pinned["sha256"].as_str().unwrap_or("not pinned"),
            "{name}: not the bytes libjpeg-turbo decoded (see the module comment)"
        );
        let decoded = pixels(&mut e, "A");
        let source = pixels(&mut e, &format!("S_{image}"));
        if let Some(bound) = pinned["bound"].as_f64() {
            // The reference decoder's PSNR is over the bound, and so is ours.
            assert!(pinned["psnr"].as_f64().unwrap() >= bound, "{name}");
            let peak = f64::from((1u32 << bits_of(&fx, image)) - 1);
            assert!(psnr(&decoded, &source, peak) >= bound, "{name}");
        } else {
            assert_eq!(decoded, source, "{name}");
        }
        // A grayscale lossless file is byte for byte the one libjpeg-turbo writes (the
        // same header and the same Huffman table procedure).
        if let Some(theirs) = match name {
            "g8_ll" => Some("ref_g8_ll.jpg"),
            "g12_ll" => Some("ref_g12_ll_p1.jpg"),
            "g16_ll" => Some("ref_g16_ll.jpg"),
            _ => None,
        } {
            assert_eq!(
                bytes,
                fs::read(Path::new(FIXTURES).join(theirs)).unwrap(),
                "{name}"
            );
        }
        if let Some(file) = pinned["pixels"].as_str() {
            let off = worst(&decoded, &u16_file(file));
            let most = if image == "c12" { 3. } else { 1. };
            assert!(
                off <= most,
                "{name}: {off} levels from libjpeg-turbo's pixels"
            );
        }
    }
}

/// The body of the first segment with `marker`.
fn segment(bytes: &[u8], marker: u8) -> Option<&[u8]> {
    let mut pos = 2;
    while pos + 4 <= bytes.len() && bytes[pos] == 0xFF {
        let length = usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        if bytes[pos + 1] == marker {
            return bytes.get(pos + 4..pos + 2 + length);
        }
        if bytes[pos + 1] == 0xDA {
            break;
        }
        pos += 2 + length;
    }
    None
}

#[test]
fn file_structure_and_imfinfo_follow_the_process() {
    let (mut e, dir, _) = session();
    run(
        &mut e,
        "imwrite(S_g12, 'g.jpg', 'BitDepth', 12, 'Comment', 'twelve bits');
         imwrite(S_c12, 'c.jpg', 'BitDepth', 12);
         imwrite(S_g16, 'l.jpg', 'BitDepth', 16, 'Mode', 'lossless', 'Comment', {'one', 'two'});
         imwrite(S_c8, 'k.jpg', 'Mode', 'lossless');
         g = imfinfo('g.jpg'); c = imfinfo('c.jpg'); l = imfinfo('l.jpg'); k = imfinfo('k.jpg');",
    );
    let read = |name: &str| fs::read(dir.path().join(name)).unwrap();
    // 12-bit gray: JFIF, one quantization table, SOF1 with precision 12, one scan of
    // the whole spectrum.
    let g = read("g.jpg");
    assert_eq!(&g[..4], [0xFF, 0xD8, 0xFF, 0xE0]);
    assert_eq!(&g[6..11], b"JFIF\0");
    assert_eq!(&g[g.len() - 2..], [0xFF, 0xD9]);
    assert_eq!(
        segment(&g, 0xC1).unwrap(),
        [12, 0, 27, 0, 33, 1, 1, 0x11, 0]
    );
    assert!(segment(&g, 0xC0).is_none() && segment(&g, 0xC3).is_none());
    assert_eq!(segment(&g, 0xDB).unwrap().len(), 65);
    assert_eq!(segment(&g, 0xDA).unwrap(), [1, 1, 0x00, 0, 63, 0]);
    // 12-bit colour: Y, Cb, Cr without subsampling, two tables of each kind.
    let c = read("c.jpg");
    assert_eq!(&c[6..11], b"JFIF\0");
    assert_eq!(
        segment(&c, 0xC1).unwrap(),
        [12, 0, 19, 0, 22, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]
    );
    assert_eq!(
        segment(&c, 0xDA).unwrap(),
        [3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]
    );
    // Lossless gray: SOF3 with the bit depth, predictor 1, no point transform.
    let l = read("l.jpg");
    assert_eq!(
        segment(&l, 0xC3).unwrap(),
        [16, 0, 23, 0, 31, 1, 1, 0x11, 0]
    );
    assert!(segment(&l, 0xDB).is_none());
    assert_eq!(segment(&l, 0xDA).unwrap(), [1, 1, 0x00, 1, 0, 0]);
    // Lossless colour: R, G and B stored as such (Adobe marker, transform 0).
    let k = read("k.jpg");
    assert_eq!(segment(&k, 0xEE).unwrap(), b"Adobe\0\x64\0\0\0\0\0");
    assert_eq!(
        segment(&k, 0xC3).unwrap(),
        [
            8, 0, 17, 0, 22, 3, b'R', 0x11, 0, b'G', 0x11, 0, b'B', 0x11, 0
        ]
    );
    assert_eq!(
        segment(&k, 0xDA).unwrap(),
        [3, b'R', 0x00, b'G', 0x10, b'B', 0x20, 1, 0, 0]
    );

    for (info, depth, samples, colour, process, size) in [
        ("g", 12., 1., "grayscale", "Sequential", [33., 27.]),
        ("c", 36., 3., "truecolor", "Sequential", [22., 19.]),
        ("l", 16., 1., "grayscale", "Lossless", [31., 23.]),
        ("k", 24., 3., "truecolor", "Lossless", [22., 17.]),
    ] {
        assert_eq!(text_of(&mut e, &format!("{info}.Format")), "jpg");
        assert_eq!(
            num_vec(
                &mut e,
                &format!("[{info}.BitDepth, {info}.NumberOfSamples, {info}.Width, {info}.Height]")
            ),
            [depth, samples, size[0], size[1]],
            "{info}"
        );
        assert_eq!(text_of(&mut e, &format!("{info}.ColorType")), colour);
        assert_eq!(text_of(&mut e, &format!("{info}.CodingMethod")), "Huffman");
        assert_eq!(text_of(&mut e, &format!("{info}.CodingProcess")), process);
        assert_eq!(
            num_vec(&mut e, &format!("{info}.FileSize")),
            [read(&format!("{info}.jpg")).len() as f64]
        );
    }
    // Comments are kept, and the files still decode.
    assert_eq!(text_of(&mut e, "g.Comment{1}"), "twelve bits");
    assert_eq!(
        text_of(&mut e, "[l.Comment{1} '+' l.Comment{2}]"),
        "one+two"
    );
    assert_eq!(num_vec(&mut e, "numel(c.Comment)"), [0.]);
    assert_eq!(num_vec(&mut e, "isequal(imread('l.jpg'), S_g16)"), [1.]);
    assert_eq!(num_vec(&mut e, "size(imread('g.jpg'))"), [27., 33.]);
}

#[test]
fn bit_depth_class_and_mode_errors() {
    let (mut e, dir, _) = session();
    for (code, expected) in [
        // 16 bits: lossless only, grayscale only.
        ("imwrite(S_g16, 'x.jpg', 'BitDepth', 16)", "'lossless'"),
        (
            "imwrite(S_g16, 'x.jpg', 'BitDepth', 16, 'Mode', 'lossy')",
            "'lossless'",
        ),
        (
            "imwrite(S_c12, 'x.jpg', 'BitDepth', 16, 'Mode', 'lossless')",
            "color images must be 8 or 12",
        ),
        // The class against the depth.
        (
            "imwrite(S_g8, 'x.jpg', 'BitDepth', 12)",
            "uint8 data is written with BitDepth 8",
        ),
        (
            "imwrite(S_c8, 'x.jpg', 'BitDepth', 12, 'Mode', 'lossless')",
            "uint8 data is written with BitDepth 8",
        ),
        (
            "imwrite(S_g8, 'x.jpg', 'BitDepth', 16, 'Mode', 'lossless')",
            "uint8 data is written with BitDepth 8",
        ),
        (
            "imwrite(S_g12, 'x.jpg', 'Mode', 'lossless')",
            "needs BitDepth 12 or 16",
        ),
        (
            "imwrite(S_g12, 'x.jpg', 'Mode', 'lossless', 'BitDepth', 8)",
            "needs BitDepth 12 or 16",
        ),
        // 12 bits hold 0 to 4095.
        ("imwrite(S_g16, 'x.jpg', 'BitDepth', 12)", "range [0, 4095]"),
        (
            "imwrite(uint16([0 4096]), 'x.jpg', 'BitDepth', 12, 'Mode', 'lossless')",
            "range [0, 4095]",
        ),
        // The values of the two parameters.
        (
            "imwrite(S_g12, 'x.jpg', 'BitDepth', 10)",
            "BitDepth must be 8, 12, or 16",
        ),
        (
            "imwrite(S_g12, 'x.jpg', 'BitDepth', [12 12])",
            "BitDepth must be 8, 12, or 16",
        ),
        (
            "imwrite(S_g12, 'x.jpg', 'Mode', 'exact')",
            "Mode must be 'lossy' or 'lossless'",
        ),
        (
            "imwrite(S_g12, 'x.jpg', 'Mode', 12)",
            "Mode must be 'lossy' or 'lossless'",
        ),
    ] {
        let message = err_text(&mut e, code);
        assert!(
            message.contains(expected),
            "{code}: got `{message}`, expected `{expected}`"
        );
        assert!(
            !dir.path().join("x.jpg").exists(),
            "{code}: a file was left"
        );
    }
    // The limits themselves are fine.
    run(
        &mut e,
        "imwrite(uint16([0 4095]), 'x.jpg', 'BitDepth', 12, 'Mode', 'lossless'); A = imread('x.jpg');",
    );
    assert_eq!(num_vec(&mut e, "A"), [0., 4095.]);
}

#[test]
fn damaged_and_unsupported_files_give_errors() {
    let (mut e, dir, _) = session();
    run(
        &mut e,
        "imwrite(S_g12, 'a.jpg', 'BitDepth', 12);
         imwrite(S_c12, 'b.jpg', 'BitDepth', 12, 'Mode', 'lossless');
         imwrite(S_g16, 'c.jpg', 'BitDepth', 16, 'Mode', 'lossless');",
    );
    let files: Vec<Vec<u8>> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|n| fs::read(dir.path().join(n)).unwrap())
        .collect();
    let target = dir.path().join("t.jpg");
    let attempt = |e: &mut Engine, bytes: &[u8]| -> Result<(), String> {
        fs::write(&target, bytes).unwrap();
        e.execute("T = imread('t.jpg');")
            .map(|_| ())
            .map_err(|err| err.to_string())
    };
    for (k, bytes) in files.iter().enumerate() {
        // The whole file reads; without the EOI marker the data is still complete.
        attempt(&mut e, bytes).unwrap();
        attempt(&mut e, &bytes[..bytes.len() - 2]).unwrap();
        // Any shorter file is an error: every 5th length, and each of the last 48.
        let end = bytes.len() - 3;
        for len in (0..end).step_by(5).chain(end - 48..=end) {
            let message = attempt(&mut e, &bytes[..len])
                .expect_err(&format!("file {k} cut to {len} of {} bytes", bytes.len()));
            assert!(!message.is_empty());
        }
        // A changed byte never panics; with the data cut after it, it is an error.
        let scan = bytes.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        let mut state = 12345u32;
        for _ in 0..60 {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let at = scan + 12 + (state >> 8) as usize % (bytes.len() - scan - 14);
            let mut changed = bytes.clone();
            changed[at] ^= 1 << (state >> 29);
            let _ = attempt(&mut e, &changed);
        }
    }
    let sof =
        |bytes: &[u8], marker: u8| bytes.windows(2).position(|w| w == [0xFF, marker]).unwrap();
    let sos = |bytes: &[u8]| sof(bytes, 0xDA);
    let check = |e: &mut Engine, bytes: &[u8], expected: &str| {
        let message = attempt(e, bytes).expect_err(expected);
        assert!(
            message.contains(expected),
            "got `{message}`, expected `{expected}`"
        );
    };
    const DAMAGED: &str = "truncated or damaged";
    // Lossless gray (file c): predictor 0, a point transform of the whole precision, a
    // sample over the precision (12 bits claimed for 16-bit data), no lines, a restart
    // interval that is not whole lines.
    let c = &files[2];
    let (frame, scan) = (sof(c, 0xC3), sos(c));
    let mut bad = c.clone();
    bad[scan + 7] = 0;
    check(&mut e, &bad, DAMAGED);
    let mut bad = c.clone();
    bad[scan + 9] = 16;
    check(&mut e, &bad, DAMAGED);
    let mut bad = c.clone();
    bad[frame + 4] = 12;
    check(&mut e, &bad, DAMAGED);
    let mut bad = c.clone();
    bad[frame + 5..frame + 7].fill(0);
    check(&mut e, &bad, "DNL");
    let mut bad = c.clone();
    bad.splice(scan..scan, [0xFF, 0xDD, 0, 4, 0, 30]);
    check(&mut e, &bad, "whole number of lines");
    // A restart interval without the restart markers in the data.
    let mut bad = c.clone();
    bad.splice(scan..scan, [0xFF, 0xDD, 0, 4, 0, 31]);
    check(&mut e, &bad, DAMAGED);
    // Lossless colour (file b): four components; a scan of one component only.
    let b = &files[1];
    let (frame, scan) = (sof(b, 0xC3), sos(b));
    let mut bad = b[..frame].to_vec();
    bad.extend_from_slice(&[0xFF, 0xC3, 0, 20, 12, 0, 19, 0, 22, 4]);
    bad.extend_from_slice(&[1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 4, 0x11, 0]);
    bad.extend_from_slice(&b[frame + 19..]);
    check(&mut e, &bad, "CMYK");
    let mut bad = b[..scan].to_vec();
    bad.extend_from_slice(&[0xFF, 0xDA, 0, 8, 1, b'R', 0, 1, 0, 0]);
    bad.extend_from_slice(&b[scan + 14..]);
    check(&mut e, &bad, "only some of the components");
    // 12-bit sequential (file a): a spectral selection that is not the whole block, a
    // missing Huffman table, a missing quantization table.
    let a = &files[0];
    let scan = sos(a);
    let mut bad = a.clone();
    bad[scan + 8] = 5;
    check(&mut e, &bad, DAMAGED);
    let mut bad = a.clone();
    bad[scan + 6] = 0x22;
    check(&mut e, &bad, DAMAGED);
    let table = sof(a, 0xDB);
    let mut bad = a.clone();
    bad[table + 4] = 3;
    check(&mut e, &bad, DAMAGED);
    // A zero quantization entry (T.81 B.2.4.1); a second scan before EOI.
    let mut bad = a.clone();
    bad[table + 6] = 0;
    check(&mut e, &bad, DAMAGED);
    let mut bad = a[..a.len() - 2].to_vec();
    bad.extend_from_slice(&a[scan..]);
    check(&mut e, &bad, "more than one scan");
}

/// Writes the files of OURS for `tool/refs/image/image_jpeg_ext.py --check-ours`.
#[test]
fn dump() {
    let Ok(folder) = std::env::var("MATRUST_JPEG_EXT_DUMP") else {
        return;
    };
    let (mut e, dir, _) = session();
    fs::create_dir_all(&folder).unwrap();
    for (name, image, arguments) in OURS {
        run(
            &mut e,
            &format!("imwrite(S_{image}, 'o.jpg', {arguments});"),
        );
        fs::copy(
            dir.path().join("o.jpg"),
            Path::new(&folder).join(format!("ours_{name}.jpg")),
        )
        .unwrap();
    }
}

#[test]
fn a_cut_off_file_reads_with_a_warning() {
    const ID: &str = "MATLAB:imagesci:jpg:libraryMessage";
    let (mut e, dir, _) = session();
    run(
        &mut e,
        "imwrite(S_c8, 'whole.jpg'); lastwarn('');
         A = imread('whole.jpg'); [text, id] = lastwarn;",
    );
    assert_eq!((text_of(&mut e, "text"), text_of(&mut e, "id")).0, "");
    let bytes = fs::read(dir.path().join("whole.jpg")).unwrap();
    let scan = bytes.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    // Inside the picture data, and only without the end-of-image marker.
    for len in [scan + (bytes.len() - scan) * 2 / 3, bytes.len() - 2] {
        fs::write(dir.path().join("cut.jpg"), &bytes[..len]).unwrap();
        for read in ["B = imread('cut.jpg')", "B = importdata('cut.jpg')"] {
            run(
                &mut e,
                &format!("lastwarn(''); {read}; [text, id] = lastwarn;"),
            );
            assert_eq!(text_of(&mut e, "id"), ID, "{read}");
            assert!(text_of(&mut e, "text").contains("ends before"), "{read}");
            // The picture keeps its size and its first rows.
            assert_eq!(
                num_vec(
                    &mut e,
                    "isequal(size(A), size(B)) && isequal(A(1,1,:), B(1,1,:))"
                ),
                [1.]
            );
        }
    }
    // The warning can be switched off by its identifier.
    run(
        &mut e,
        &format!(
            "on = evalc('B = imread(''cut.jpg'');'); warning('off', '{ID}');
             off = evalc('B = imread(''cut.jpg'');'); warning('on', '{ID}');"
        ),
    );
    assert!(text_of(&mut e, "on").contains("ends before"));
    assert_eq!(text_of(&mut e, "off"), "");
}

/// Every JPEG among the fixtures is whole: none may warn.
#[test]
fn whole_files_read_without_a_warning() {
    fn collect(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, found);
            } else if path.extension().is_some_and(|x| x == "jpg" || x == "jpeg") {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    collect(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")),
        &mut files,
    );
    assert!(files.len() >= 20, "{}", files.len());
    let mut e = Engine::default();
    for path in &files {
        run(
            &mut e,
            &format!(
                "lastwarn(''); A = imread('{}'); text = lastwarn;",
                quote(path)
            ),
        );
        assert_eq!(text_of(&mut e, "text"), "", "{}", path.display());
    }
}
