#![cfg(feature = "plot-export")]

//! Tests for the TIFF CCITT schemes: imwrite(BW, f, 'Compression', 'ccitt' | 'fax3' |
//! 'fax4') and imread / imfinfo of such files (TIFF Compression 2, 3 and 4).
//!
//! Reference: Pillow 13.0.0 + libtiff 4.7.2, driven by tool/refs/image/image_ccitt.py
//! (run with tool/ref-python.sh):
//! * tests/fixtures/image/image_ccitt/pillow_*.tif were written by libtiff from the
//!   NumPy arrays of the script (the Rust side builds the same arrays; their SHA-256 is
//!   checked against expected.json["images"]). They cover PhotometricInterpretation 0 and
//!   1, FillOrder 1 and 2, T4Options 0, 1, 4 and 5, several strips, a big-endian file and
//!   a Group 3 strip that ends with a return-to-control.
//! * expected.json["ours"] pins the SHA-256 of the files MatRust's imwrite writes; the
//!   script pinned each one only after libtiff decoded it to the source pixels
//!   (`--check-ours`). With the same strip layout the strips are also byte-identical to
//!   the ones libtiff wrote, which the test checks against the pillow_* files directly.
//! * Single-row code streams are spelled out from the code tables of ITU-T T.4 (07/2003)
//!   Tables 2 to 4 and ITU-T T.6 (11/1988).
//!
//! Regenerate: tool/ref-python.sh tool/refs/image/image_ccitt.py; then
//! MATRUST_CCITT_DUMP=<dir> cargo test ... image_ccitt::dump and
//! tool/ref-python.sh tool/refs/image/image_ccitt.py --check-ours <dir>.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/image_ccitt"
);

/// (fixture tag, imwrite 'Compression' value, TIFF Compression, imfinfo name).
const SCHEMES: [(&str, &str, u32, &str); 3] = [
    ("mh", "ccitt", 2, "CCITT"),
    ("g3", "fax3", 3, "CCITT Group 3"),
    ("g4", "fax4", 4, "CCITT Group 4"),
];

/// The test images as MATLAB code (the same arrays as images() in the reference script);
/// the ones without code are read from the PBM fixtures the script wrote from NumPy.
const IMAGES: [(&str, &str); 9] = [
    (
        "sweep",
        "k = 3:42; L = [0:130, reshape([64*k - 1; 64*k], 1, [])]; A = (0:2699) < L'; S_sweep = [A; ~A];",
    ),
    ("wide", "c = 0:5199; S_wide = [c >= 0; c < 0; c < 17];"),
    ("white", "S_white = true(40, 70);"),
    ("black", "S_black = false(40, 70);"),
    ("w1", "S_w1 = logical([1; 0; 0; 1; 1]);"),
    ("h1", "c = 0:76; S_h1 = mod(c .* c, 5) < 2;"),
    ("noise", ""),
    ("blobs", ""),
    ("text", ""),
];

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_ccitt/expected.json"))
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

/// An engine in an empty folder with every test image defined as S_<name>, each checked
/// against the reference array (class, size and SHA-256 of the row-major 0/1 bytes).
fn session() -> (Engine, tempfile::TempDir, Json) {
    let fx = fixture();
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quote(dir.path())));
    for (name, code) in IMAGES {
        if code.is_empty() {
            let pbm = Path::new(FIXTURES).join(format!("{name}.pbm"));
            run(&mut e, &format!("S_{name} = imread('{}');", quote(&pbm)));
        } else {
            run(&mut e, code);
        }
        let want = &fx["images"][name];
        assert_eq!(
            num_vec(&mut e, &format!("[islogical(S_{name}), size(S_{name})]")),
            [
                1.,
                want["height"].as_f64().unwrap(),
                want["width"].as_f64().unwrap()
            ],
            "{name}: class and size"
        );
        let pixels: Vec<u8> = num_vec(&mut e, &format!("S_{name}'"))
            .iter()
            .map(|&v| v as u8)
            .collect();
        assert_eq!(
            hex(&Sha256::digest(&pixels)),
            want["sha256"].as_str().unwrap(),
            "{name}: not the array of the reference script"
        );
    }
    (e, dir, fx)
}

/// A classic little-endian TIFF as the test reads it (its own parser, not the engine's):
/// SHORT/LONG fields by tag with the position of their value slot, and the strips.
struct Tiff {
    fields: BTreeMap<u16, (usize, Vec<u32>)>,
    strips: Vec<Vec<u8>>,
}

impl Tiff {
    fn value(&self, tag: u16) -> u32 {
        self.fields[&tag].1[0]
    }
}

fn parse_tiff(b: &[u8]) -> Tiff {
    assert_eq!(&b[..4], b"II*\0", "little-endian classic TIFF");
    let u16_at = |at: usize| u16::from_le_bytes(b[at..at + 2].try_into().unwrap());
    let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let ifd = u32_at(4) as usize;
    let mut fields: BTreeMap<u16, (usize, Vec<u32>)> = BTreeMap::new();
    for entry in 0..usize::from(u16_at(ifd)) {
        let at = ifd + 2 + 12 * entry;
        let (tag, kind, n) = (u16_at(at), u16_at(at + 2), u32_at(at + 4) as usize);
        let size = match kind {
            3 => 2,
            4 => 4,
            _ => continue,
        };
        let base = if n * size <= 4 {
            at + 8
        } else {
            u32_at(at + 8) as usize
        };
        let values: Vec<u32> = (0..n)
            .map(|k| {
                if size == 2 {
                    u32::from(u16_at(base + 2 * k))
                } else {
                    u32_at(base + 4 * k)
                }
            })
            .collect();
        fields.insert(tag, (at + 8, values));
    }
    let strips = fields[&273]
        .1
        .iter()
        .zip(&fields[&279].1)
        .map(|(&o, &n)| b[o as usize..(o + n) as usize].to_vec())
        .collect();
    Tiff { fields, strips }
}

/// One file MatRust writes: its name, source image, scheme and further imwrite arguments.
struct Case {
    file: String,
    image: &'static str,
    scheme: (&'static str, &'static str, u32, &'static str),
    args: String,
    /// The libtiff-written file with the same strip layout, if any.
    twin: Option<String>,
}

fn cases(fx: &Json) -> Vec<Case> {
    let mut out = Vec::new();
    for (image, _) in IMAGES {
        for scheme in SCHEMES {
            let twin = format!("pillow_{image}_{}.tif", scheme.0);
            let rows = fx["pillow"][&twin]["rows_per_strip"].as_u64().unwrap();
            out.push(Case {
                file: format!("ours_{image}_{}.tif", scheme.0),
                image,
                scheme,
                args: format!(", 'RowsPerStrip', {rows}"),
                twin: Some(twin),
            });
        }
    }
    // The default strip size (about 8 KB of pixels) and the optional tags.
    for (image, scheme, tag, args) in [
        ("sweep", SCHEMES[2], "default", ""),
        ("blobs", SCHEMES[0], "default", ""),
        ("text", SCHEMES[1], "default", ""),
        ("noise", SCHEMES[2], "default", ""),
        ("wide", SCHEMES[1], "default", ""),
        (
            "text",
            SCHEMES[2],
            "tags",
            ", 'Description', 'CCITT page', 'Resolution', [204 196], 'RowsPerStrip', 16",
        ),
    ] {
        out.push(Case {
            file: format!("ours_{image}_{}_{tag}.tif", scheme.0),
            image,
            scheme,
            args: args.to_owned(),
            twin: None,
        });
    }
    out
}

fn write_case(e: &mut Engine, case: &Case) {
    run(
        e,
        &format!(
            "imwrite(S_{}, '{}', 'Compression', '{}'{});",
            case.image, case.file, case.scheme.1, case.args
        ),
    );
}

#[test]
fn dump() {
    // Writes the files for `image_ccitt.py --check-ours` (no-op without the variable).
    let Ok(target) = std::env::var("MATRUST_CCITT_DUMP") else {
        return;
    };
    let (mut e, dir, fx) = session();
    fs::create_dir_all(&target).unwrap();
    for case in cases(&fx) {
        write_case(&mut e, &case);
        fs::copy(
            dir.path().join(&case.file),
            Path::new(&target).join(&case.file),
        )
        .unwrap();
    }
}

#[test]
fn libtiff_written_files_decode_to_the_reference_pixels() {
    // Reference: Pillow + libtiff wrote these files (expected.json["pillow"]).
    let (mut e, _dir, fx) = session();
    let files = fx["pillow"].as_object().unwrap();
    assert!(files.len() >= 46, "manifest lists {} files", files.len());
    let mut seen = BTreeSet::new();
    for (file, spec) in files {
        let image = spec["image"].as_str().unwrap();
        let path = quote(&Path::new(FIXTURES).join(file));
        run(
            &mut e,
            &format!("[A, map, alpha] = imread('{path}'); info = imfinfo('{path}');"),
        );
        assert_eq!(
            num_vec(
                &mut e,
                &format!("[islogical(A), isequal(A, S_{image}), isempty(map), isempty(alpha)]")
            ),
            [1., 1., 1., 1.],
            "{file}: pixels"
        );
        let number = |key: &str| spec[key].as_f64().unwrap();
        let size = &fx["images"][image];
        assert_eq!(
            num_vec(
                &mut e,
                "[info.Width, info.Height, info.BitDepth, info.BitsPerSample, info.RowsPerStrip]"
            ),
            [
                size["width"].as_f64().unwrap(),
                size["height"].as_f64().unwrap(),
                1.,
                1.,
                number("rows_per_strip")
            ],
            "{file}: imfinfo numbers"
        );
        let compression = spec["compression"].as_u64().unwrap() as u32;
        let scheme = SCHEMES.iter().find(|s| s.2 == compression).unwrap();
        assert_eq!(text_of(&mut e, "info.Compression"), scheme.3, "{file}");
        let photometric = spec["photometric"].as_u64().unwrap();
        assert_eq!(
            text_of(&mut e, "info.PhotometricInterpretation"),
            ["WhiteIsZero", "BlackIsZero"][photometric as usize],
            "{file}"
        );
        assert_eq!(text_of(&mut e, "info.ColorType"), "grayscale", "{file}");
        assert_eq!(
            text_of(&mut e, "info.ByteOrder"),
            spec["byte_order"].as_str().unwrap(),
            "{file}"
        );
        seen.insert((
            compression,
            photometric,
            spec["fill_order"].as_u64().unwrap(),
            spec["t4_options"].as_u64().unwrap(),
        ));
    }
    // Every scheme with both photometric interpretations and both fill orders, and the
    // Group 3 options (1 = two-dimensional rows, 4 = fill bits).
    for compression in [2, 3, 4] {
        for photometric in [0, 1] {
            for fill_order in [1, 2] {
                assert!(
                    seen.contains(&(compression, photometric, fill_order, 0)),
                    "no fixture for {compression}/{photometric}/{fill_order}"
                );
            }
        }
    }
    for (fill_order, options) in [(1, 1), (1, 4), (1, 5), (2, 1)] {
        assert!(seen.contains(&(3, 0, fill_order, options)));
    }
    // The format argument and a single output.
    let path = quote(&Path::new(FIXTURES).join("pillow_text_g4.tif"));
    run(&mut e, &format!("B = imread('{path}', 'tif');"));
    assert_eq!(num_vec(&mut e, "isequal(B, S_text)"), [1.]);
}

#[test]
fn written_files_are_the_bytes_the_reference_decoded() {
    // Reference: expected.json["ours"] (libtiff decoded these exact bytes to the source
    // image) and the strips of the libtiff-written pillow_* files.
    let (mut e, dir, fx) = session();
    for case in cases(&fx) {
        let file = &case.file;
        write_case(&mut e, &case);
        let ours = fs::read(dir.path().join(file)).unwrap();
        let pinned = &fx["ours"][file];
        assert!(
            pinned["pillow_pixels_equal"] == Json::Bool(true),
            "{file}: not checked by the reference yet (see the regenerate note)"
        );
        assert_eq!(
            hex(&Sha256::digest(&ours)),
            pinned["sha256"].as_str().unwrap(),
            "{file}: bytes differ from the ones the reference decoded"
        );
        let tiff = parse_tiff(&ours);
        assert_eq!(tiff.value(259), case.scheme.2, "{file}: Compression");
        assert_eq!(tiff.value(262), 0, "{file}: WhiteIsZero");
        assert_eq!(
            [tiff.value(258), tiff.value(266), tiff.value(277)],
            [1, 1, 1]
        );
        if let Some(twin) = &case.twin {
            let theirs = parse_tiff(&fs::read(Path::new(FIXTURES).join(twin)).unwrap());
            assert_eq!(theirs.value(262), 0, "{twin}");
            assert!(
                tiff.strips == theirs.strips,
                "{file}: strips differ from libtiff's ({twin})"
            );
        }
        // Our decoder reads the file back; imfinfo names the scheme.
        run(
            &mut e,
            &format!("A = imread('{file}'); info = imfinfo('{file}');"),
        );
        assert_eq!(
            num_vec(
                &mut e,
                &format!("[islogical(A), isequal(A, S_{})]", case.image)
            ),
            [1., 1.],
            "{file}: read back"
        );
        assert_eq!(text_of(&mut e, "info.Compression"), case.scheme.3, "{file}");
        assert_eq!(
            text_of(&mut e, "info.PhotometricInterpretation"),
            "WhiteIsZero"
        );
    }
    // Default strips hold about 8 KB of pixels: 2700 columns are 338 bytes a row.
    let sweep = parse_tiff(&fs::read(dir.path().join("ours_sweep_g4_default.tif")).unwrap());
    assert_eq!(sweep.value(278), 8192 / 338);
    assert_eq!(sweep.strips.len(), 422usize.div_ceil(8192 / 338));
    // The optional tags and the documented default resolution of 72.
    run(
        &mut e,
        "t = imfinfo('ours_text_g4_tags.tif'); d = imfinfo('ours_text_g3_default.tif');",
    );
    assert_eq!(text_of(&mut e, "t.ImageDescription"), "CCITT page");
    assert_eq!(text_of(&mut e, "t.ResolutionUnit"), "Inch");
    assert_eq!(
        num_vec(&mut e, "[t.XResolution, t.YResolution, t.RowsPerStrip]"),
        [204., 196., 16.]
    );
    assert_eq!(
        num_vec(&mut e, "[d.XResolution, d.YResolution, d.BitDepth]"),
        [72., 72., 1.]
    );
}

#[test]
fn single_row_code_streams_follow_the_tables() {
    // Reference: ITU-T T.4 (07/2003) Tables 2 to 4 / ITU-T T.6, spelled out by hand:
    // white 70 = make-up 64 "11011" + terminating 6 "1110"; white 0 "00110101";
    // black 3 "10"; EOL "000000000001"; V0 "1"; EOFB = two EOL.
    let (mut e, dir, _) = session();
    let mut strip = |code: &str| -> Vec<u8> {
        run(&mut e, code);
        let tiff = parse_tiff(&fs::read(dir.path().join("row.tif")).unwrap());
        assert_eq!(tiff.strips.len(), 1);
        tiff.strips[0].clone()
    };
    // 110111110 and zero padding.
    assert_eq!(
        strip("imwrite(true(1, 70), 'row.tif', 'Compression', 'ccitt');"),
        [0xDF, 0x00]
    );
    // 00110101 10 and padding.
    assert_eq!(
        strip("imwrite(false(1, 3), 'row.tif', 'Compression', 'ccitt');"),
        [0x35, 0x80]
    );
    // EOL, then 110111110.
    assert_eq!(
        strip("imwrite(true(1, 70), 'row.tif', 'Compression', 'fax3');"),
        [0x00, 0x1D, 0xF0]
    );
    // V0 against the white reference row, then EOFB.
    assert_eq!(
        strip("imwrite(true(1, 70), 'row.tif', 'Compression', 'fax4');"),
        [0x80, 0x08, 0x00, 0x80]
    );
    // Black from column 1, three columns left of b1 (the end of the white reference
    // row): VL3 "0000010", then V0 for the end of the row, then EOFB.
    assert_eq!(
        strip("imwrite(false(1, 3), 'row.tif', 'Compression', 'fax4');"),
        [0x05, 0x00, 0x10, 0x01]
    );
    // Ten columns are too far for vertical mode: horizontal mode "001", white 0
    // "00110101", black 10 "0000100", then EOFB.
    assert_eq!(
        strip("imwrite(false(1, 10), 'row.tif', 'Compression', 'fax4');"),
        [0x26, 0xA1, 0x00, 0x04, 0x00, 0x40]
    );
    // Rows of 'ccitt' start on byte boundaries; 'fax3' rows only get an EOL.
    assert_eq!(
        strip("imwrite(true(2, 70), 'row.tif', 'Compression', 'ccitt');"),
        [0xDF, 0x00, 0xDF, 0x00]
    );
    assert_eq!(
        strip("imwrite(true(2, 70), 'row.tif', 'Compression', 'fax3');"),
        [0x00, 0x1D, 0xF0, 0x00, 0xEF, 0x80]
    );
}

#[test]
fn every_scheme_round_trips_over_sizes_densities_and_strips() {
    // Reference: self-consistency (imread of imwrite); the codes themselves are checked
    // against libtiff in the tests above.
    let (mut e, _dir, _) = session();
    run(&mut e, "rng(27);");
    let mut files = 0;
    for (h, w) in [
        (1, 1),
        (1, 9),
        (7, 8),
        (5, 64),
        (23, 65),
        (40, 257),
        (6, 2561),
        (3, 5300),
    ] {
        for density in [0.03, 0.5, 0.93] {
            run(&mut e, &format!("B = rand({h}, {w}) < {density};"));
            for scheme in SCHEMES {
                for rows in ["", ", 'RowsPerStrip', 1", ", 'RowsPerStrip', 5"] {
                    run(
                        &mut e,
                        &format!(
                            "imwrite(B, 'r.tif', 'Compression', '{}'{rows}); A = imread('r.tif'); info = imfinfo('r.tif');",
                            scheme.1
                        ),
                    );
                    assert_eq!(
                        num_vec(
                            &mut e,
                            "[islogical(A), isequal(A, B), info.Width, info.Height, numel(info)]"
                        ),
                        [1., 1., f64::from(w), f64::from(h), 1.],
                        "{h}x{w} density {density} {} {rows}",
                        scheme.1
                    );
                    files += 1;
                }
            }
        }
    }
    assert_eq!(files, 8 * 3 * 3 * 3);
    // Long runs of both colours in every scheme (make-up codes up to 2560, repeated).
    for scheme in SCHEMES {
        run(
            &mut e,
            &format!(
                "B = [true(2, 9000); false(2, 9000); [true(1, 2560) false(1, 6440)]; [false(1, 5120) true(1, 3880)]];
                 imwrite(B, 'long.tif', 'Compression', '{}'); A = imread('long.tif');",
                scheme.1
            ),
        );
        assert_eq!(num_vec(&mut e, "isequal(A, B)"), [1.], "{}", scheme.1);
    }
}

#[test]
fn only_binary_images_take_the_ccitt_schemes() {
    // Documented: 'ccitt', 'fax3' and 'fax4' are for binary images only.
    let (mut e, dir, _) = session();
    for scheme in SCHEMES {
        for image in [
            "uint8([0 255; 255 0])",
            "[0 1; 1 0]",
            "single([0 1; 1 0])",
            "uint16([0 65535])",
            "true(4, 4, 3)",
        ] {
            let message = err_text(
                &mut e,
                &format!("imwrite({image}, 'no.tif', 'Compression', '{}')", scheme.1),
            );
            assert!(
                message.contains("binary images only") && message.contains(scheme.1),
                "{image}: {message}"
            );
        }
        // An indexed image with a colormap is not a binary image either.
        let message = err_text(
            &mut e,
            &format!(
                "imwrite(logical([1 0; 0 1]), [0 0 0; 1 1 1], 'no.tif', 'Compression', '{}')",
                scheme.1
            ),
        );
        assert!(message.contains("binary images only"), "{message}");
    }
    assert!(!dir.path().join("no.tif").exists());
    assert!(
        err_text(&mut e, "imwrite(true(2), 'no.tif', 'Compression', 'fax5')")
            .contains("invalid TIFF Compression 'fax5'")
    );
    assert!(
        err_text(&mut e, "imwrite(true(2), 'no.tif', 'Compression', 'jpeg')")
            .contains("not supported")
    );
    // The names are case-insensitive, as the other compression names.
    run(
        &mut e,
        "imwrite(true(2), 'ok.tif', 'compression', 'FAX4'); i = imfinfo('ok.tif');",
    );
    assert_eq!(text_of(&mut e, "i.Compression"), "CCITT Group 4");
}

#[test]
fn pages_append_and_mix_with_other_compressions() {
    let (mut e, _dir, _) = session();
    run(
        &mut e,
        "G = uint8(magic(6));
         imwrite(S_text, 'm.tif', 'Compression', 'fax4', 'Description', 'one');
         imwrite(S_noise, 'm.tif', 'WriteMode', 'append', 'Compression', 'fax3');
         imwrite(G, 'm.tif', 'WriteMode', 'append', 'Compression', 'lzw');
         imwrite(S_blobs, 'm.tif', 'WriteMode', 'append', 'Compression', 'ccitt', 'Description', 'four');
         info = imfinfo('m.tif'); A = imread('m.tif');",
    );
    assert_eq!(num_vec(&mut e, "numel(info)"), [4.]);
    for (page, name) in ["CCITT Group 4", "CCITT Group 3", "LZW", "CCITT"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            text_of(&mut e, &format!("info({}).Compression", page + 1)),
            *name
        );
    }
    assert_eq!(
        num_vec(
            &mut e,
            "[info(1).Width info(2).Width info(3).Width info(4).Width info(4).Height info(4).BitDepth]"
        ),
        [200., 83., 6., 173., 120., 1.]
    );
    assert_eq!(text_of(&mut e, "info(1).ImageDescription"), "one");
    assert_eq!(text_of(&mut e, "info(4).ImageDescription"), "four");
    // imread gives the first page.
    assert_eq!(
        num_vec(&mut e, "[islogical(A), isequal(A, S_text)]"),
        [1., 1.]
    );
    // A CCITT page after an 8-bit first page leaves that page readable.
    run(
        &mut e,
        "imwrite(G, 'g.tif'); imwrite(S_h1, 'g.tif', 'WriteMode', 'append', 'Compression', 'fax4');
         A = imread('g.tif'); info = imfinfo('g.tif');",
    );
    assert_eq!(
        num_vec(&mut e, "[isa(A, 'uint8'), isequal(A, G), numel(info)]"),
        [1., 1., 2.]
    );
    assert_eq!(text_of(&mut e, "info(2).Compression"), "CCITT Group 4");
    // 'append' to a missing file creates it.
    run(
        &mut e,
        "imwrite(S_w1, 'new.tif', 'WriteMode', 'append', 'Compression', 'ccitt'); A = imread('new.tif');",
    );
    assert_eq!(num_vec(&mut e, "isequal(A, S_w1)"), [1.]);
}

#[test]
fn damaged_and_unsupported_files_give_errors() {
    let (mut e, dir, _) = session();
    for scheme in SCHEMES {
        run(
            &mut e,
            &format!(
                "imwrite(S_blobs, 'good.tif', 'Compression', '{}', 'RowsPerStrip', 120);",
                scheme.1
            ),
        );
        let good = fs::read(dir.path().join("good.tif")).unwrap();
        let tiff = parse_tiff(&good);
        let (offset, len) = (
            tiff.fields[&273].1[0] as usize,
            tiff.fields[&279].1[0] as usize,
        );
        let mut check = |bytes: &[u8], want: &str| {
            fs::write(dir.path().join("bad.tif"), bytes).unwrap();
            let message = err_text(&mut e, "A = imread('bad.tif')");
            assert!(message.contains(want), "{}: {message}", scheme.1);
        };
        // No code starts with thirteen 0 bits and no EOL is found in them.
        let mut zeros = good.clone();
        zeros[offset..offset + len].fill(0);
        check(&zeros, "row 1 is damaged");
        // The data stops halfway: the rows after it cannot be decoded.
        let mut half = good.clone();
        half[offset + len / 2..offset + len].fill(0);
        check(&half, "is damaged");
        // The strip runs past the end of the file.
        let mut long = good.clone();
        let at = tiff.fields[&279].0;
        long[at..at + 4].copy_from_slice(&(good.len() as u32).to_le_bytes());
        check(&long, "truncated or damaged");
        // Eight-bit samples cannot be CCITT data.
        let mut deep = good.clone();
        let at = tiff.fields[&258].0;
        deep[at..at + 2].copy_from_slice(&8u16.to_le_bytes());
        check(&deep, "1-bit pixels");
        // The uncompressed-mode extension (T4Options / T6Options bit 1) is refused.
        if let Some(tag) = [None, Some(292), Some(293)][(scheme.2 - 2) as usize] {
            let mut raw = good.clone();
            let at = tiff.fields[&tag].0;
            raw[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
            check(&raw, "uncompressed mode is not supported");
        }
        // A row count the data cannot fill.
        let mut tall = good.clone();
        let at = tiff.fields[&257].0;
        tall[at..at + 4].copy_from_slice(&121u32.to_le_bytes());
        let at = tiff.fields[&278].0;
        tall[at..at + 4].copy_from_slice(&121u32.to_le_bytes());
        check(&tall, "row 121 is damaged");
    }
    // The engine still reads a good file afterwards.
    run(&mut e, "A = imread('good.tif');");
    assert_eq!(num_vec(&mut e, "isequal(A, S_blobs)"), [1.]);
}

#[test]
fn a_single_strip_without_byte_counts_is_read_to_the_end() {
    // TIFF 6.0 requires StripByteCounts, but old writers left it out; the rows are
    // counted, so the data needs no length.
    let (mut e, dir, _) = session();
    for scheme in SCHEMES {
        run(
            &mut e,
            &format!(
                "imwrite(S_text, 'one.tif', 'Compression', '{}', 'RowsPerStrip', 48);",
                scheme.1
            ),
        );
        let mut bytes = fs::read(dir.path().join("one.tif")).unwrap();
        let entry = parse_tiff(&bytes).fields[&279].0 - 8;
        // Rename the StripByteCounts entry to a private tag.
        bytes[entry..entry + 2].copy_from_slice(&65000u16.to_le_bytes());
        fs::write(dir.path().join("nocount.tif"), &bytes).unwrap();
        run(&mut e, "A = imread('nocount.tif');");
        assert_eq!(
            num_vec(&mut e, "[islogical(A), isequal(A, S_text)]"),
            [1., 1.],
            "{}",
            scheme.1
        );
    }
}

#[test]
fn corrupted_code_bits_never_crash_the_reader() {
    // Random strips and single flipped bits: imread gives an image of the header's size
    // or an error, never a panic or an out-of-range access.
    let (mut e, dir, _) = session();
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        // xorshift64
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut read, mut refused) = (0, 0);
    for scheme in SCHEMES {
        for rows in [120, 7] {
            run(
                &mut e,
                &format!(
                    "imwrite(S_blobs, 'good.tif', 'Compression', '{}', 'RowsPerStrip', {rows});",
                    scheme.1
                ),
            );
            let good = fs::read(dir.path().join("good.tif")).unwrap();
            let tiff = parse_tiff(&good);
            let (offset, len) = (
                tiff.fields[&273].1[0] as usize,
                tiff.fields[&279].1[0] as usize,
            );
            for round in 0..120 {
                let mut bytes = good.clone();
                if round % 3 == 0 {
                    for b in &mut bytes[offset..offset + len] {
                        *b = next() as u8;
                    }
                } else {
                    let bit = next() as usize % (8 * len);
                    bytes[offset + bit / 8] ^= 0x80 >> (bit % 8);
                }
                fs::write(dir.path().join("fuzz.tif"), &bytes).unwrap();
                match e.execute("A = imread('fuzz.tif');") {
                    Ok(_) => {
                        assert_eq!(num_vec(&mut e, "[islogical(A), size(A)]"), [1., 120., 173.]);
                        read += 1;
                    }
                    Err(message) => {
                        let message = message.to_string();
                        assert!(message.contains("damaged"), "{message}");
                        refused += 1;
                    }
                }
            }
        }
    }
    assert_eq!(read + refused, 3 * 2 * 120);
    assert!(refused > 100, "only {refused} corrupted files were refused");
}

#[test]
fn all_zero_strip_errors_without_hanging() {
    let (mut e, dir, _) = session();
    for scheme in SCHEMES {
        run(
            &mut e,
            &format!(
                "imwrite(S_blobs, 'good_zero.tif', 'Compression', '{}');",
                scheme.1
            ),
        );
        let mut bytes = fs::read(dir.path().join("good_zero.tif")).unwrap();
        let tiff = parse_tiff(&bytes);
        let (offset, len) = (
            tiff.fields[&273].1[0] as usize,
            tiff.fields[&279].1[0] as usize,
        );
        bytes[offset..offset + len].fill(0);
        fs::write(dir.path().join("all_zero.tif"), &bytes).unwrap();
        let err = e
            .execute("imread('all_zero.tif');")
            .expect_err("all-zero strip must error");
        assert!(
            err.to_string().contains("damaged"),
            "{}: expected damaged error, got {err}",
            scheme.1
        );
    }
}

#[test]
fn ccitt_decode_is_cancellable() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let (mut e, dir, _) = session();
    // Checkerboard 4096x4096: dense transitions so CCITT Group 3 decode takes >= 100 ms uncancelled.
    run(
        &mut e,
        "c = repmat(logical([0 1; 1 0]), 2048, 2048); imwrite(c, 'big_ccitt.tif', 'Compression', 'fax3', 'RowsPerStrip', 4096);",
    );
    let _ = dir.path();

    let t0 = Instant::now();
    run(&mut e, "B = imread('big_ccitt.tif');");
    let uncancelled = t0.elapsed();
    assert!(
        uncancelled >= Duration::from_millis(100),
        "expected >= 100 ms uncancelled CCITT decode, got {uncancelled:?}"
    );

    let cancel = e.cancellation();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        cancel.store(true, Ordering::Relaxed);
    });
    let res = e.execute("B = imread('big_ccitt.tif');");
    handle.join().unwrap();
    e.cancellation().store(false, Ordering::Relaxed);

    let err = res.expect_err("CCITT decode should have been cancelled");
    assert!(
        err.to_string().to_ascii_lowercase().contains("cancel"),
        "expected cancelled error, got: {err}"
    );
}

#[test]
fn repeated_strip_tags_are_read_once() {
    use std::time::{Duration, Instant};
    let (mut e, dir, _) = session();
    // 2000 (or 65535) StripOffsets entries, each naming the same 4 Mi BYTE values: every
    // entry was read again (16-24 s for 2000), uncancellable. Now only the last one is
    // read, and over 4096 entries the directory is left to the general decoder.
    const COUNT: usize = 1 << 22;
    for entries in [2000usize, 65535] {
        let data = 8 + 2 + 12 * entries + 4;
        let mut b = Vec::with_capacity(data + COUNT);
        b.extend_from_slice(b"II*\0");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&(entries as u16).to_le_bytes());
        for _ in 0..entries {
            b.extend_from_slice(&273u16.to_le_bytes());
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&(COUNT as u32).to_le_bytes());
            b.extend_from_slice(&(data as u32).to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes());
        b.resize(data + COUNT, 0);
        fs::write(dir.path().join("strips.tif"), &b).unwrap();
        let t0 = Instant::now();
        let message = err_text(&mut e, "A = imread('strips.tif');");
        let took = t0.elapsed();
        assert!(took < Duration::from_secs(1), "{entries} entries: {took:?}");
        assert!(message.contains("imread"), "{entries} entries: {message}");
    }
    // A repeated tag: the last entry counts (as in the general decoder and imfinfo).
    // A decoy StripOffsets / StripByteCounts entry before each real one is ignored.
    run(
        &mut e,
        "imwrite(S_blobs, 'good.tif', 'Compression', 'fax4', 'RowsPerStrip', 16);",
    );
    let good = fs::read(dir.path().join("good.tif")).unwrap();
    let ifd = u32::from_le_bytes(good[4..8].try_into().unwrap()) as usize;
    let n = usize::from(u16::from_le_bytes(good[ifd..ifd + 2].try_into().unwrap()));
    let mut list = Vec::new();
    for entry in good[ifd + 2..ifd + 2 + 12 * n].as_chunks::<12>().0 {
        let tag = u16::from_le_bytes([entry[0], entry[1]]);
        if tag == 273 || tag == 279 {
            let mut decoy = entry[..2].to_vec();
            decoy.extend_from_slice(&4u16.to_le_bytes());
            decoy.extend_from_slice(&1u32.to_le_bytes());
            decoy.extend_from_slice(&0u32.to_le_bytes());
            list.push(decoy);
        }
        list.push(entry.to_vec());
    }
    let mut dup = good.clone();
    dup.resize(good.len().next_multiple_of(2), 0);
    let at = dup.len() as u32;
    dup[4..8].copy_from_slice(&at.to_le_bytes());
    dup.extend_from_slice(&(list.len() as u16).to_le_bytes());
    dup.extend(list.concat());
    dup.extend_from_slice(&0u32.to_le_bytes());
    fs::write(dir.path().join("dup.tif"), &dup).unwrap();
    run(&mut e, "A = imread('good.tif'); B = imread('dup.tif');");
    assert_eq!(
        num_vec(&mut e, "[isequal(A, S_blobs), isequal(B, S_blobs)]"),
        [1., 1.]
    );
}
