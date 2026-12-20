//! Tests for JPEG 2000: imread ('ReductionLevel', 'PixelRegion'), imwrite ('Mode',
//! 'CompressionRatio', 'ProgressionOrder', 'QualityLayers', 'ReductionLevels', 'TileSize',
//! 'Comment') and imfinfo of JP2 files and raw codestreams.
//!
//! Reference: OpenJPEG 2.5.4 through imagecodecs 2026.11.11 and Pillow 13.0.0, driven by
//! tool/refs/image/image_jp2.py (its header says how it is run):
//! * tests/fixtures/image/image_jp2/ref_* were written by OpenJPEG from the NumPy arrays of
//!   the script (the Rust side builds the same arrays from the same integer formulas; their
//!   SHA-256 is checked against expected.json["images"]). The lossless ones must decode to
//!   the array itself; for the lossy ones ref_*.bin holds the pixels OpenJPEG decodes.
//! * ref_*_r<n>.bin hold OpenJPEG's pixels with n resolution levels discarded; the script
//!   checks the lossless grayscale ones against the LL band of the reversible 5/3 wavelet
//!   computed from ITU-T T.800 Annex F.
//! * expected.json["ours"] is what OpenJPEG made of the files MatRust's imwrite writes
//!   (`--check-ours`): the lossless ones decode to the source pixels, the lossy ones reach
//!   the PSNR bound within the size of their 'CompressionRatio'. The SHA-256 of the
//!   single-layer lossless files is pinned there.
//!
//! Regenerate: the script without arguments; then
//! MATRUST_JP2_DUMP=<dir> cargo test ... image_jp2::dump and the script with
//! --check-ours <dir>.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/image_jp2"
);

/// The test images as MATLAB code: the same integer formulas as images() in the reference
/// script.
const IMAGES: [(&str, &str); 13] = [
    (
        "g8",
        "[c, r] = meshgrid(0:51, 0:39);
         S_g8 = uint8(mod(7*r + 3*c + 5*mod(r.*c, 13) + 20*mod(floor(r/8) + floor(c/8), 2), 256));",
    ),
    (
        "c8",
        "[c, r] = meshgrid(0:34, 0:28);
         S_c8 = uint8(cat(3, mod(5*r + 2*c + 3*mod(r.*c, 7), 256), 255 - mod(3*r + 4*c, 200), ...
             mod(r.*r + 2*c + 30*mod(r + c, 3), 256)));",
    ),
    (
        "g16",
        "[c, r] = meshgrid(0:40, 0:32);
         S_g16 = uint16(mod(1021*r + 517*c + 97*mod(r.*c, 31), 65536)); S_g16(1, 1:3) = [0 65535 32768];",
    ),
    (
        "s16",
        "[c, r] = meshgrid(0:37, 0:29);
         S_s16 = int16(mod(911*r + 613*c + 53*mod(r.*c, 17), 65536) - 32768); S_s16(1, 1:4) = [-32768 32767 -1 0];",
    ),
    (
        "s8",
        "[c, r] = meshgrid(0:25, 0:19);
         S_s8 = int8(mod(9*r + 14*c + 3*mod(r.*c, 5), 256) - 128); S_s8(1, 1:4) = [-128 127 -1 0];",
    ),
    (
        "g12",
        "[c, r] = meshgrid(0:35, 0:27);
         S_g12 = uint16(mod(113*r + 59*c + 11*mod(r.*c, 19), 4096)); S_g12(1, 1:2) = [0 4095];",
    ),
    (
        "bw",
        "[c, r] = meshgrid(0:39, 0:24);
         S_bw = mod(floor(r/3) + floor(c/5) + double(mod(r.*c, 7) == 0), 2) == 1;",
    ),
    // Binary noise: a bit of the squares modulo a prime.
    (
        "bwn",
        "[c, r] = meshgrid(0:199, 0:149);
         a = mod((r*64 + c + 1)*7919, 65521);
         S_bwn = mod(floor(mod(a.*a, 65521)/128), 2) == 1;",
    ),
    (
        "t8",
        "[c, r] = meshgrid(0:103, 0:79);
         S_t8 = uint8(mod(3*r + 2*c + 4*mod(r.*c, 9) + 60*mod(floor(r/20) + floor(c/25), 2), 256));",
    ),
    (
        "o8",
        "[c, r] = meshgrid(0:60, 0:46);
         S_o8 = uint8(mod(5*r + 9*c + 7*mod(r.*c, 5), 256));",
    ),
    (
        "rgba",
        "[c, r] = meshgrid(0:23, 0:19);
         S_rgba = uint8(cat(3, mod(11*r + 3*c, 256), mod(5*r + 7*c + 9*mod(r.*c, 4), 256), ...
             255 - mod(2*r + 9*c, 256), 100 + 155*mod(r + c, 2)));",
    ),
    // A picture-like image: ramps, a disc, blocks and a little texture.
    (
        "photo",
        "[c, r] = meshgrid(0:127, 0:95);
         S_photo = uint8(cat(3, floor(r*255/95) + 0*c, ...
             min(255, floor(c*235/127) + 20*mod(floor(r/12) + floor(c/12), 2)), ...
             100 + 80*double((r - 48).^2 + (c - 64).^2 < 1600) - 3*mod(r + c, 20) + mod(r.*c, 8)));",
    ),
    (
        "big",
        "[c, r] = meshgrid(0:299, 0:199);
         S_big = uint8(mod(floor((r*3 + c*2)/5) + 50*mod(floor(r/40) + floor(c/50), 2) + mod(r.*c, 5) + ...
             30*double((r - 100).^2 + (c - 150).^2 < 3600), 256));
         [c, r] = meshgrid(0:79, 0:59);
         S_p16 = uint16(floor(floor(r*65535/59)/2) + floor(c*30000/79) + 900*mod(floor(r/10) + floor(c/10), 2) + mod(r.*c, 64));",
    ),
];

/// The files of expected.json["ours"]: name, image, imwrite arguments, and for the lossy
/// ones the PSNR bound in dB against the source and the 'CompressionRatio' (0: none).
const OURS: [(&str, &str, &str, f64, f64); 18] = [
    ("g8_ll.jp2", "g8", "'Mode', 'lossless'", 0., 0.),
    ("c8_ll.j2c", "c8", "'Mode', 'lossless'", 0., 0.),
    ("g16_ll.jp2", "g16", "'Mode', 'lossless'", 0., 0.),
    ("s16_ll.jp2", "s16", "'Mode', 'lossless'", 0., 0.),
    (
        "s16_ll.j2k",
        "s16",
        "'Mode', 'lossless', 'ReductionLevels', 2",
        0.,
        0.,
    ),
    ("s8_ll.jp2", "s8", "'Mode', 'lossless'", 0., 0.),
    ("bw_ll.jp2", "bw", "'Mode', 'lossless'", 0., 0.),
    ("bwn_ll.jp2", "bwn", "'Mode', 'lossless'", 0., 0.),
    (
        "big_tiles.jp2",
        "big",
        "'Mode', 'lossless', 'TileSize', [128 128], 'ProgressionOrder', 'RPCL', 'ReductionLevels', 3, 'Comment', {'first', 'second'}",
        0.,
        0.,
    ),
    (
        "big_layers.j2k",
        "big",
        "'Mode', 'lossless', 'QualityLayers', 5",
        0.,
        0.,
    ),
    ("photo_r1.jp2", "photo", "'Mode', 'lossy'", 48., 0.),
    ("photo_r5.jp2", "photo", "'CompressionRatio', 5", 42., 5.),
    (
        "photo_r10.j2k",
        "photo",
        "'CompressionRatio', 10, 'QualityLayers', 3",
        35.,
        10.,
    ),
    (
        "photo_r20.jp2",
        "photo",
        "'CompressionRatio', 20, 'ProgressionOrder', 'CPRL'",
        31.,
        20.,
    ),
    ("photo_r40.jp2", "photo", "'CompressionRatio', 40", 28., 40.),
    (
        "big_r10_tiles.jp2",
        "big",
        "'CompressionRatio', 10, 'TileSize', [128 160]",
        42.,
        10.,
    ),
    ("p16_r8.jp2", "p16", "'CompressionRatio', 8", 60., 8.),
    ("s16_r3.jp2", "s16", "'CompressionRatio', 3", 55., 3.),
];

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_jp2/expected.json"))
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

/// The pixels of a fixture file (row by row, channels interleaved) of an image of `class`.
fn bin_file(name: &str, class: &str) -> Vec<f64> {
    let bytes = fs::read(Path::new(FIXTURES).join(name)).unwrap();
    match class {
        "uint16" => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f64::from(u16::from_le_bytes(*b)))
            .collect(),
        "uint8" => bytes.iter().map(|&b| f64::from(b)).collect(),
        other => panic!("no pixel files of class {other}"),
    }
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

/// Rows r0..=r1 and columns c0..=c1 (one-based) of row-major interleaved pixels.
fn crop(p: &[f64], w: usize, n: usize, [r0, r1, c0, c1]: [usize; 4]) -> Vec<f64> {
    (r0 - 1..r1)
        .flat_map(|r| p[(r * w + c0 - 1) * n..(r * w + c1) * n].iter().copied())
        .collect()
}

/// An engine in an empty folder with every test image defined as S_<name>, each checked
/// against the reference array (class, size and SHA-256 of the row-major bytes).
fn session() -> (Engine, tempfile::TempDir, Json) {
    let fx = fixture();
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quote(dir.path())));
    for (_, code) in IMAGES {
        run(&mut e, code);
    }
    for (name, want) in fx["images"].as_object().unwrap() {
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
                let v = v as i64 as u16;
                if class.ends_with("16") {
                    v.to_le_bytes().to_vec()
                } else {
                    vec![v as u8]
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

fn peak(fx: &Json, image: &str) -> f64 {
    f64::from((1u32 << fx["images"][image]["bits"].as_u64().unwrap()) - 1)
}

/// The codestream of a JP2 file (or the data itself).
fn codestream(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(&[0xFF, 0x4F]) {
        return bytes;
    }
    let mut pos = 12;
    loop {
        let length = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        if &bytes[pos + 4..pos + 8] == b"jp2c" {
            return &bytes[pos + 8..if length == 0 {
                bytes.len()
            } else {
                pos + length
            }];
        }
        pos += length;
    }
}

/// What the main header of a file says, and the tiles that follow it.
#[derive(Debug, Default)]
struct Head {
    size: [u32; 2],
    tile: [u32; 2],
    depth: Vec<u8>,
    signed: Vec<bool>,
    progression: u8,
    layers: u16,
    mct: u8,
    levels: u8,
    reversible: bool,
    comments: Vec<String>,
    tiles: usize,
}

fn head(bytes: &[u8]) -> Head {
    let cs = codestream(bytes);
    assert_eq!(cs[..2], [0xFF, 0x4F], "SOC");
    let be16 = |at: usize| usize::from(u16::from_be_bytes([cs[at], cs[at + 1]]));
    let be32 = |at: usize| u32::from_be_bytes(cs[at..at + 4].try_into().unwrap());
    let mut out = Head::default();
    let mut pos = 2;
    while be16(pos) != 0xFF90 {
        let (marker, length) = (be16(pos), be16(pos + 2));
        let body = pos + 4;
        match marker {
            0xFF51 => {
                out.size = [
                    be32(body + 2) - be32(body + 10),
                    be32(body + 6) - be32(body + 14),
                ];
                out.tile = [be32(body + 18), be32(body + 22)];
                for c in 0..be16(body + 34) {
                    out.depth.push((cs[body + 36 + 3 * c] & 0x7F) + 1);
                    out.signed.push(cs[body + 36 + 3 * c] & 0x80 != 0);
                    assert_eq!(cs[body + 37 + 3 * c..body + 39 + 3 * c], [1, 1]);
                }
            }
            0xFF52 => {
                out.progression = cs[body + 1];
                out.layers = be16(body + 2) as u16;
                out.mct = cs[body + 4];
                out.levels = cs[body + 5];
                out.reversible = cs[body + 9] == 1;
            }
            0xFF64 => {
                assert_eq!(be16(body), 1, "Rcom: Latin text");
                out.comments.push(
                    cs[body + 2..pos + 2 + length]
                        .iter()
                        .map(|&b| char::from(b))
                        .collect(),
                );
            }
            _ => {}
        }
        pos += 2 + length;
    }
    // Tile-parts: SOT with the tile index and the length up to the next one.
    let mut seen = std::collections::BTreeSet::new();
    while be16(pos) == 0xFF90 {
        seen.insert(be16(pos + 4));
        pos += be32(pos + 6) as usize;
    }
    assert_eq!(cs[pos..], [0xFF, 0xD9], "EOC ends the codestream");
    out.tiles = seen.len();
    out
}

#[test]
fn openjpeg_written_files_decode_to_the_reference_pixels() {
    let (mut e, _dir, fx) = session();
    for entry in fx["files"].as_array().unwrap() {
        let file = entry["file"].as_str().unwrap();
        let image = entry["image"].as_str().unwrap();
        let class = fx["images"][image]["class"].as_str().unwrap();
        let path = quote(&Path::new(FIXTURES).join(file));
        run(
            &mut e,
            &format!(
                "[A, map, alpha] = imread('{path}');
                 ok = [strcmp(class(A), class(S_{image})), isequal(size(A), size(S_{image})), isempty(map), isempty(alpha)];"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.; 4], "{file}");
        let decoded = pixels(&mut e, "A");
        let source = pixels(&mut e, &format!("S_{image}"));
        match entry["pixels"].as_str() {
            // Lossless: the image itself.
            None => assert_eq!(decoded, source, "{file}"),
            // Lossy (9/7 wavelet, floating point): the pixels OpenJPEG decodes. They are
            // the same on x86-64 Linux; one level is left for other platforms' arithmetic.
            Some(bin) => {
                let off = worst(&decoded, &bin_file(bin, class));
                assert!(off <= 1., "{file}: {off} levels from OpenJPEG's pixels");
                let level = psnr(&decoded, &source, peak(&fx, image));
                let want = entry["psnr"].as_f64().unwrap();
                assert!(
                    (level - want).abs() < 0.05,
                    "{file}: {level} dB, not {want} dB"
                );
            }
        }
        // The format argument only checks the contents.
        let fmt = if file.ends_with("jp2") { "jp2" } else { "j2k" };
        run(
            &mut e,
            &format!("B = imread('{path}', '{fmt}'); ok = isequal(A, B);"),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{file} as {fmt}");
    }
}

#[test]
fn reduction_levels_and_pixel_regions_follow_the_reference() {
    let (mut e, _dir, fx) = session();
    let mut checked = 0;
    for entry in fx["files"].as_array().unwrap() {
        let file = entry["file"].as_str().unwrap();
        let image = entry["image"].as_str().unwrap();
        let class = fx["images"][image]["class"].as_str().unwrap();
        let n = fx["images"][image]["channels"].as_u64().unwrap() as usize;
        let path = quote(&Path::new(FIXTURES).join(file));
        let levels = entry["header"]["levels"].as_u64().unwrap();
        // Lossless files give the reference pixels exactly, lossy ones within a level.
        let slack = if entry["pixels"].is_string() { 1. } else { 0. };
        // Level 0 is the image; the others are OpenJPEG's reduced pixels.
        let mut references = vec![(
            0,
            match entry["pixels"].as_str() {
                Some(bin) => bin_file(bin, class),
                None if class == "uint8" || class == "uint16" => {
                    pixels(&mut e, &format!("double(S_{image})"))
                }
                None => continue,
            },
        )];
        for (level, reduced) in entry["reduce"].as_object().unwrap() {
            references.push((
                level.parse::<u64>().unwrap(),
                bin_file(reduced["pixels"].as_str().unwrap(), class),
            ));
        }
        for (level, want) in references {
            run(
                &mut e,
                &format!(
                    "A = imread('{path}', 'ReductionLevel', {level}); s = [size(A, 1), size(A, 2), size(A, 3)];"
                ),
            );
            let size = num_vec(&mut e, "s");
            let (h, w) = (size[0] as usize, size[1] as usize);
            assert_eq!(size[2] as usize, n, "{file} at level {level}");
            if level > 0 {
                let reduced = &entry["reduce"][level.to_string()];
                assert_eq!(
                    [h as u64, w as u64],
                    [
                        reduced["height"].as_u64().unwrap(),
                        reduced["width"].as_u64().unwrap()
                    ],
                    "{file} at level {level}"
                );
            }
            assert_eq!(
                text_of(&mut e, "class(A)"),
                class,
                "{file} at level {level}"
            );
            let whole = pixels(&mut e, "A");
            assert!(worst(&whole, &want) <= slack, "{file} at level {level}");
            // Regions of that resolution: corners, single samples, strips, the whole.
            for region in [
                [1, h, 1, w],
                [1, 1, 1, 1],
                [h, h, w, w],
                [h.min(2), h - h / 3, w.min(3), w - w / 4],
                [h / 2 + 1, h, 1, w / 2],
                [1, h, w, w],
                [h / 3 + 1, h / 3 + 1, 1, w],
            ] {
                let [r0, r1, c0, c1] = region;
                run(
                    &mut e,
                    &format!(
                        "B = imread('{path}', 'PixelRegion', {{[{r0} {r1}], [{c0} {c1}]}}, 'reductionlevel', {level});"
                    ),
                );
                // A region is the same samples as the whole image there.
                assert_eq!(
                    pixels(&mut e, "B"),
                    crop(&whole, w, n, region),
                    "{file} at level {level}, region {region:?}"
                );
                assert_eq!(
                    num_vec(&mut e, "[size(B, 1), size(B, 2), size(B, 3)]"),
                    [(r1 - r0 + 1) as f64, (c1 - c0 + 1) as f64, n as f64],
                    "{file} at level {level}, region {region:?}"
                );
                checked += 1;
            }
        }
        // The file's own decomposition levels are the most that can be dropped.
        run(
            &mut e,
            &format!("A = imread('{path}', 'ReductionLevel', {levels}); i = imfinfo('{path}');"),
        );
        assert_eq!(
            num_vec(&mut e, "i.WaveletDecompositionLevels"),
            [levels as f64],
            "{file}"
        );
        let message = err_text(
            &mut e,
            &format!("imread('{path}', 'ReductionLevel', {});", levels + 1),
        );
        assert!(
            message.contains(&format!(
                "is more than the {levels} wavelet decomposition levels"
            )),
            "{file}: {message}"
        );
    }
    assert_eq!(checked, 7 * (7 + 4 + 3 + 2), "regions");
    // With the format name, a logical file and a region given as int32 and uint8 indices.
    let path = quote(&Path::new(FIXTURES).join("ref_bw_ll.jp2"));
    run(
        &mut e,
        &format!(
            "B = imread('{path}', 'jp2', 'PixelRegion', {{int32([3 20]), uint8([11 40])}});
             ok = [islogical(B), isequal(B, S_bw(3:20, 11:40))];"
        ),
    );
    assert_eq!(num_vec(&mut e, "ok"), [1., 1.]);
    let path = quote(&Path::new(FIXTURES).join("ref_s16_ll.j2k"));
    run(
        &mut e,
        &format!(
            "B = imread('{path}', 'j2k', 'PixelRegion', {{[30 30], [1 38]}}, 'V79Compatible', false);
             ok = [isa(B, 'int16'), isequal(B, S_s16(30, :))];"
        ),
    );
    assert_eq!(num_vec(&mut e, "ok"), [1., 1.]);
}

#[test]
fn lossless_files_round_trip_exactly() {
    let (mut e, dir, _) = session();
    // Every class, as a JP2 file and as a codestream under both extensions.
    for image in [
        "g8", "c8", "g16", "s16", "s8", "g12", "bw", "bwn", "t8", "photo", "p16",
    ] {
        for name in ["r.jp2", "r.j2c", "r.j2k"] {
            run(
                &mut e,
                &format!(
                    "imwrite(S_{image}, '{name}', 'Mode', 'lossless');
                     [B, map, alpha] = imread('{name}'); i = imfinfo('{name}');
                     ok = [isequal(B, S_{image}), strcmp(class(B), class(S_{image})), isempty(map), isempty(alpha)];"
                ),
            );
            assert_eq!(num_vec(&mut e, "ok"), [1.; 4], "{image} as {name}");
            let bytes = fs::read(dir.path().join(name)).unwrap();
            let h = head(&bytes);
            assert!(h.reversible, "{image} as {name}: 5/3 wavelet");
            // Three components take the reversible colour transform.
            assert_eq!(
                usize::from(h.mct),
                usize::from(h.depth.len() == 3),
                "{image}"
            );
            assert_eq!(
                bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]),
                name != "r.jp2",
                "{name}"
            );
            assert_eq!(
                text_of(&mut e, "i.Format"),
                if name == "r.jp2" { "jp2" } else { "j2c" },
                "{image} as {name}"
            );
        }
    }
    // The format argument instead of the extension.
    run(
        &mut e,
        "imwrite(S_g8, 'plain.dat', 'jp2', 'Mode', 'lossless'); imwrite(S_g8, 'stream.dat', 'j2k', 'Mode', 'lossless');
         a = imfinfo('plain.dat'); b = imfinfo('stream.dat');
         ok = [isequal(imread('plain.dat'), S_g8), isequal(imread('stream.dat', 'j2c'), S_g8)];",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1., 1.]);
    assert_eq!(text_of(&mut e, "[a.Format ' ' b.Format]"), "jp2 j2c");
    // One row, one column, one pixel; constant data; the extremes of each class.
    for data in [
        "uint8(200)",
        "uint8([0 255 0 255 128])",
        "uint8((0:17)' * 15)",
        "uint8(zeros(9, 13))",
        "uint8(cat(3, 7, 250, 99))",
        "uint16([65535; 0; 32768; 0; 32767; 65535])",
        "uint16(mod((0:399) * 7919, 65536))",
        "int16([-32768 32767; -1 0; 1 -2])",
        "int16(cat(3, [-32768 5], [32767 -7], [0 -1]))",
        "int8([-128 127 0 -1 1])",
        "true",
        "false(5, 7)",
        "logical(eye(17))",
        "logical(cat(3, eye(6), 1 - eye(6), ones(6)))",
    ] {
        run(
            &mut e,
            &format!(
                "A = {data}; imwrite(A, 's.jp2', 'Mode', 'lossless'); B = imread('s.jp2');
                 ok = isequal(B, A) && strcmp(class(B), class(A));"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{data}");
    }
    // Floating-point data scales to 8 bits (NaN and values above 1 give the maximum).
    run(
        &mut e,
        "D = [0 0.25 0.5; 0.75 1 2; -1 NaN 0.1];
         imwrite(D, 'd.jp2', 'Mode', 'lossless'); imwrite(single(D), 'f.j2k', 'Mode', 'lossless');
         d = imread('d.jp2'); f = imread('f.j2k');",
    );
    assert_eq!(text_of(&mut e, "[class(d) ' ' class(f)]"), "uint8 uint8");
    assert_eq!(
        num_vec(&mut e, "d'"),
        [0., 64., 128., 191., 255., 255., 0., 255., 26.]
    );
    assert_eq!(num_vec(&mut e, "isequal(d, f)"), [1.]);
    // An indexed image is written as its RGB colours.
    run(
        &mut e,
        "imwrite(uint8([0 1; 2 1]), [0 0 0; 1 0 0; 0 0.5 1], 'i.jp2', 'Mode', 'lossless'); I = imread('i.jp2');
         imwrite([1 2; 3 2], [0 0 0; 1 0 0; 0 0.5 1], 'j.jp2', 'Mode', 'lossless'); J = imread('j.jp2');",
    );
    assert_eq!(num_vec(&mut e, "size(I)"), [2., 2., 3.]);
    assert_eq!(
        pixels(&mut e, "I"),
        [0., 0., 0., 255., 0., 0., 0., 128., 255., 255., 0., 0.]
    );
    assert_eq!(num_vec(&mut e, "isequal(I, J)"), [1.]);
    // importdata reads the image as imread does.
    run(
        &mut e,
        "imwrite(S_c8, 'm.jp2', 'Mode', 'lossless'); M = importdata('m.jp2'); ok = isequal(M, S_c8);",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.]);
}

#[test]
fn lossy_files_meet_the_psnr_bound_for_their_compression_ratio() {
    let (mut e, dir, fx) = session();
    let mut sizes = Vec::new();
    for (name, image, arguments, bound, ratio) in OURS {
        if bound == 0. {
            continue;
        }
        run(
            &mut e,
            &format!(
                "imwrite(S_{image}, '{name}', {arguments}); A = imread('{name}');
                 ok = [strcmp(class(A), class(S_{image})), isequal(size(A), size(S_{image})), ~isequal(A, S_{image})];"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.; 3], "{name}");
        let bytes = fs::read(dir.path().join(name)).unwrap();
        let h = head(&bytes);
        // The irreversible 9/7 wavelet, with the irreversible colour transform for RGB.
        assert!(!h.reversible, "{name}");
        assert_eq!(
            usize::from(h.mct),
            usize::from(h.depth.len() == 3),
            "{name}"
        );
        let source = pixels(&mut e, &format!("S_{image}"));
        let level = psnr(&pixels(&mut e, "A"), &source, peak(&fx, image));
        assert!(
            level >= bound,
            "{name}: PSNR {level:.2} dB is under {bound} dB"
        );
        // The compression ratio: input bytes over codestream bytes (headers aside).
        let raw = source.len() as f64 * f64::from(h.depth[0]) / 8.;
        let stream = codestream(&bytes).len() as f64;
        if ratio > 0. {
            assert!(
                stream <= raw / ratio,
                "{name}: {stream} bytes of {raw} at ratio {ratio}"
            );
            // And not far under it: the rate is spent.
            assert!(
                stream >= 0.7 * raw / ratio,
                "{name}: {stream} bytes of {raw} at ratio {ratio}"
            );
        }
        // OpenJPEG decodes the file to within the same bound (--check-ours).
        let theirs = &fx["ours"][name];
        assert_eq!(
            theirs["bound"].as_f64(),
            Some(bound),
            "{name}: run --check-ours"
        );
        let reference = theirs["psnr"].as_f64().unwrap();
        assert!(reference >= bound, "{name}");
        assert!(
            (reference - level).abs() < 0.1,
            "{name}: {level:.3} dB, OpenJPEG {reference} dB"
        );
        if image == "photo" {
            sizes.push((ratio, stream, level));
        }
    }
    // A higher ratio gives a smaller file and a lower PSNR.
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(sizes.len(), 5);
    for pair in sizes.windows(2) {
        assert!(pair[1].1 < pair[0].1 && pair[1].2 < pair[0].2, "{pair:?}");
    }
    // 'Mode' 'lossy' is the default, and a ratio of 1 leaves the rate free.
    run(
        &mut e,
        "imwrite(S_photo, 'a.jp2'); imwrite(S_photo, 'b.jp2', 'Mode', 'lossy', 'CompressionRatio', 1);",
    );
    assert_eq!(
        fs::read(dir.path().join("a.jp2")).unwrap(),
        fs::read(dir.path().join("b.jp2")).unwrap()
    );
    assert_eq!(
        fs::read(dir.path().join("a.jp2")).unwrap(),
        fs::read(dir.path().join("photo_r1.jp2")).unwrap()
    );
    // A ratio beyond what the image can give still writes a (coarse) file.
    run(
        &mut e,
        "imwrite(S_photo, 'c.jp2', 'CompressionRatio', 5000); C = imread('c.jp2'); ok = isequal(size(C), size(S_photo));",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.]);
    // Every quality layer of a lossy file adds detail: the layers hold 4, 2 and 1 times
    // the ratio.
    let bytes = fs::read(dir.path().join("photo_r10.j2k")).unwrap();
    assert_eq!(head(&bytes).layers, 3);
}

#[test]
fn parameters_shape_the_codestream() {
    let (mut e, dir, _) = session();
    let written = |e: &mut Engine, image: &str, arguments: &str| -> Head {
        run(
            e,
            &format!(
                "imwrite(S_{image}, 'p.jp2', 'Mode', 'lossless'{arguments}); P = imread('p.jp2'); ok = isequal(P, S_{image});"
            ),
        );
        assert_eq!(num_vec(e, "ok"), [1.], "{image} with {arguments}");
        head(&fs::read(dir.path().join("p.jp2")).unwrap())
    };
    // The defaults: one tile, LRCP, one layer, 4 decomposition levels, no comment.
    let h = written(&mut e, "big", "");
    assert_eq!(
        (h.size, h.tile, h.tiles, h.progression, h.layers, h.levels),
        ([300, 200], [300, 200], 1, 0, 1, 4)
    );
    assert!(h.comments.is_empty() && h.depth == [8] && h.signed == [false]);
    for (order, code) in [
        ("LRCP", 0),
        ("RLCP", 1),
        ("RPCL", 2),
        ("PCRL", 3),
        ("cprl", 4),
    ] {
        let h = written(&mut e, "c8", &format!(", 'ProgressionOrder', '{order}'"));
        assert_eq!(h.progression, code, "{order}");
    }
    for layers in [1, 2, 7, 20] {
        let h = written(&mut e, "t8", &format!(", 'QualityLayers', {layers}"));
        assert_eq!(h.layers, layers);
    }
    for levels in 1..=7 {
        let h = written(&mut e, "big", &format!(", 'ReductionLevels', {levels}"));
        assert_eq!(h.levels, levels);
        run(&mut e, "i = imfinfo('p.jp2');");
        assert_eq!(
            num_vec(&mut e, "i.WaveletDecompositionLevels"),
            [f64::from(levels)]
        );
        // Every level can be dropped again on reading.
        run(
            &mut e,
            &format!("R = imread('p.jp2', 'ReductionLevel', {levels}); s = size(R);"),
        );
        let scale = f64::from(1u32 << levels);
        assert_eq!(
            num_vec(&mut e, "s"),
            [(200. / scale).ceil(), (300. / scale).ceil()]
        );
    }
    // A tile holds at most log2 of its shorter side levels: 8 on 200 rows gives 7, the
    // default 4 on a 29-row image stays, on 5 rows it gives 2 and on one row none.
    assert_eq!(written(&mut e, "big", ", 'ReductionLevels', 8").levels, 7);
    assert_eq!(written(&mut e, "c8", "").levels, 4);
    for (data, levels) in [
        ("uint8(magic(5))", 2),
        ("uint8(1:40)", 0),
        ("uint8(7)", 0),
        ("uint8(magic(16))", 4),
    ] {
        run(
            &mut e,
            &format!(
                "A = {data}; imwrite(A, 'q.j2c', 'Mode', 'lossless'); ok = isequal(imread('q.j2c'), A);"
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{data}");
        assert_eq!(
            head(&fs::read(dir.path().join("q.j2c")).unwrap()).levels,
            levels,
            "{data}"
        );
    }
    // Tiles: [height width], cut to the image; a tile as large as the image is one tile.
    let h = written(&mut e, "big", ", 'TileSize', [128 128]");
    assert_eq!((h.tile, h.tiles), ([128, 128], 6));
    let h = written(&mut e, "big", ", 'TileSize', [128 200]");
    assert_eq!((h.tile, h.tiles), ([200, 128], 4));
    let h = written(&mut e, "big", ", 'TileSize', [150 1000]");
    assert_eq!((h.tile, h.tiles), ([300, 150], 2));
    let h = written(&mut e, "big", ", 'TileSize', [200 300]");
    assert_eq!((h.tile, h.tiles), ([300, 200], 1));
    let h = written(&mut e, "c8", ", 'TileSize', [128 128]");
    assert_eq!((h.tile, h.tiles), ([35, 29], 1));
    // Tiles of 128 hold 7 levels.
    let h = written(
        &mut e,
        "big",
        ", 'TileSize', [128 128], 'ReductionLevels', 8",
    );
    assert_eq!(h.levels, 7);
    // Tiles, layers, an order and colour together, and regions across the tile borders.
    run(
        &mut e,
        "T = uint8(cat(3, S_big, 255 - S_big, S_big(end:-1:1, :)));
         imwrite(T, 't.j2k', 'Mode', 'lossless', 'TileSize', [128 130], 'QualityLayers', 4, 'ProgressionOrder', 'PCRL', 'ReductionLevels', 5);
         ok = [isequal(imread('t.j2k'), T), ...
               isequal(imread('t.j2k', 'PixelRegion', {[120 135], [125 262]}), T(120:135, 125:262, :)), ...
               isequal(size(imread('t.j2k', 'ReductionLevel', 5)), [7 10 3])];",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.; 3]);
    let h = head(&fs::read(dir.path().join("t.j2k")).unwrap());
    assert_eq!(
        (h.tile, h.tiles, h.layers, h.progression, h.levels, h.mct),
        ([130, 128], 6, 4, 3, 5, 1)
    );
    // Comments: one segment per entry, in column-major order; none by default.
    for (arguments, want) in [
        (", 'Comment', 'made here'", vec!["made here"]),
        (", 'Comment', \"a string\"", vec!["a string"]),
        (
            ", 'Comment', {'one', 'two'; 'three', 'four'}",
            vec!["one", "three", "two", "four"],
        ),
        (", 'Comment', {'x', '', \"yy\"}", vec!["x", "", "yy"]),
        (", 'Comment', {}", vec![]),
        ("", vec![]),
    ] {
        for image in ["g8", "s16"] {
            let h = written(&mut e, image, arguments);
            assert_eq!(h.comments, want, "{arguments}");
            run(
                &mut e,
                "i = imfinfo('p.jp2'); n = numel(i.Comment); ok = iscell(i.Comment);",
            );
            assert_eq!(
                num_vec(&mut e, "[n ok]"),
                [want.len() as f64, 1.],
                "{arguments}"
            );
            for (k, text) in want.iter().enumerate() {
                assert_eq!(
                    text_of(&mut e, &format!("i.Comment{{{}}}", k + 1)),
                    *text,
                    "{arguments}"
                );
            }
        }
    }
    // The comment is Latin text; a longest one fits a segment.
    run(
        &mut e,
        "long = repmat('k', 1, 65531); imwrite(S_g8, 'l.j2c', 'Comment', {long, 'caf\u{e9}'}); i = imfinfo('l.j2c');
         ok = [isequal(i.Comment{1}, long), isequal(double(i.Comment{2}), [99 97 102 233])];",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1., 1.]);
}

#[test]
fn imfinfo_reports_the_header() {
    let (mut e, dir, fx) = session();
    let fields = |e: &mut Engine, path: &str| -> (String, Vec<f64>, String) {
        run(e, &format!("i = imfinfo('{path}');"));
        (
            text_of(e, "i.Format"),
            num_vec(
                e,
                "[i.Width, i.Height, i.BitDepth, i.NumberOfSamples, i.WaveletDecompositionLevels, i.FileSize, size(i.ChannelDefinition)]",
            ),
            text_of(e, "i.ColorType"),
        )
    };
    let size = |file: &str| fs::metadata(Path::new(FIXTURES).join(file)).unwrap().len() as f64;
    let path = |file: &str| quote(&Path::new(FIXTURES).join(file));
    for (file, format, numbers, colour) in [
        (
            "ref_g8_ll.jp2",
            "jp2",
            [52., 40., 8., 1., 2., 1., 3.],
            "grayscale",
        ),
        (
            "ref_c8_ll.j2k",
            "j2c",
            [35., 29., 24., 3., 1., 3., 3.],
            "truecolor",
        ),
        (
            "ref_c8_q.jp2",
            "jp2",
            [35., 29., 24., 3., 1., 3., 3.],
            "truecolor",
        ),
        (
            "ref_g16_ll.jp2",
            "jp2",
            [41., 33., 16., 1., 2., 1., 3.],
            "grayscale",
        ),
        (
            "ref_s16_ll.j2k",
            "j2c",
            [38., 30., 16., 1., 1., 1., 3.],
            "grayscale",
        ),
        (
            "ref_g12_ll.jp2",
            "jp2",
            [36., 28., 12., 1., 1., 1., 3.],
            "grayscale",
        ),
        (
            "ref_bw_ll.jp2",
            "jp2",
            [40., 25., 1., 1., 1., 1., 3.],
            "grayscale",
        ),
        (
            "ref_rgba_ll.jp2",
            "jp2",
            [24., 20., 32., 4., 1., 4., 3.],
            "truecolor",
        ),
        (
            "ref_t8_tiles.jp2",
            "jp2",
            [104., 80., 8., 1., 3., 1., 3.],
            "grayscale",
        ),
        (
            "ref_o8_offset.j2k",
            "j2c",
            [61., 47., 8., 1., 2., 1., 3.],
            "grayscale",
        ),
    ] {
        let (got_format, got, got_colour) = fields(&mut e, &path(file));
        assert_eq!(got_format, format, "{file}");
        assert_eq!(got_colour, colour, "{file}");
        let mut want = numbers.to_vec();
        want.insert(5, size(file));
        // The decomposition levels as the script read them from the COD segment.
        let entry = fx["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["file"] == file)
            .unwrap();
        assert_eq!(entry["header"]["levels"].as_f64(), Some(want[4]), "{file}");
        assert_eq!(got, want, "{file}");
        assert_eq!(
            text_of(&mut e, "[i.FormatVersion i.FormatSignature]"),
            "",
            "{file}"
        );
        assert!(text_of(&mut e, "i.Filename").ends_with(file), "{file}");
        run(
            &mut e,
            &format!(
                "j = imfinfo('{}', '{format}'); ok = isequal(i, j);",
                path(file)
            ),
        );
        assert_eq!(num_vec(&mut e, "ok"), [1.], "{file}");
    }
    // The comment the reference wrote; its own default comment.
    run(
        &mut e,
        &format!(
            "i = imfinfo('{}'); k = imfinfo('{}');",
            path("ref_t8_tiles.jp2"),
            path("ref_g8_ll.jp2")
        ),
    );
    assert_eq!(text_of(&mut e, "i.Comment{1}"), "written by the reference");
    assert_eq!(
        text_of(&mut e, "k.Comment{1}"),
        "Created by OpenJPEG version 2.5.4"
    );
    assert_eq!(
        num_vec(&mut e, "[size(i.Comment), size(k.Comment)]"),
        [1., 1., 1., 1.]
    );
    // Channel definitions: position, type and mapping. A grayscale JP2 file, an RGB file
    // with an opacity channel over the whole image, and a codestream (no colour space).
    assert_eq!(num_vec(&mut e, "k.ChannelDefinition{1, 1}"), [1.]);
    assert_eq!(
        text_of(
            &mut e,
            "[k.ChannelDefinition{1, 2} ' ' k.ChannelDefinition{1, 3}]"
        ),
        "color gray"
    );
    run(
        &mut e,
        &format!(
            "i = imfinfo('{}'); d = i.ChannelDefinition;",
            path("ref_rgba_ll.jp2")
        ),
    );
    assert_eq!(num_vec(&mut e, "[d{:, 1}]"), [1., 2., 3., 4.]);
    assert_eq!(
        text_of(&mut e, "strjoin(d(:, 2)', ',')"),
        "color,color,color,opacity"
    );
    assert_eq!(
        text_of(&mut e, "strjoin(d(:, 3)', ',')"),
        "red,green,blue,whole image"
    );
    run(
        &mut e,
        &format!(
            "i = imfinfo('{}'); d = i.ChannelDefinition;",
            path("ref_c8_ll.j2k")
        ),
    );
    assert_eq!(
        num_vec(&mut e, "[d{:, 1}, d{:, 3}]"),
        [1., 2., 3., 1., 2., 3.]
    );
    assert_eq!(
        text_of(&mut e, "strjoin(d(:, 2)', ',')"),
        "color,color,color"
    );
    // The file MatRust writes: the fields of the image and of the parameters.
    run(
        &mut e,
        "imwrite(S_s16, 'w.jp2', 'Mode', 'lossless', 'ReductionLevels', 3, 'Comment', 'mine'); i = imfinfo('w.jp2');
         imwrite(S_c8, 'w.j2k'); k = imfinfo('w.j2k');",
    );
    assert_eq!(
        num_vec(
            &mut e,
            "[i.Width, i.Height, i.BitDepth, i.NumberOfSamples, i.WaveletDecompositionLevels, numel(i.Comment)]"
        ),
        [38., 30., 16., 1., 3., 1.]
    );
    assert_eq!(
        text_of(&mut e, "[i.Format ' ' i.ColorType ' ' i.Comment{1}]"),
        "jp2 grayscale mine"
    );
    assert_eq!(
        num_vec(
            &mut e,
            "[k.Width, k.Height, k.BitDepth, k.NumberOfSamples, k.WaveletDecompositionLevels, size(k.Comment)]"
        ),
        [35., 29., 24., 3., 4., 0., 0.]
    );
    assert_eq!(
        text_of(&mut e, "[k.Format ' ' k.ColorType]"),
        "j2c truecolor"
    );
    assert_eq!(
        num_vec(&mut e, "i.FileSize"),
        [fs::metadata(dir.path().join("w.jp2")).unwrap().len() as f64]
    );
    // A JPX file that keeps the JP2 structure: the brand of the file type box.
    let mut jpx = fs::read(Path::new(FIXTURES).join("ref_c8_q.jp2")).unwrap();
    assert_eq!(&jpx[16..24], b"ftypjp2 ");
    jpx[20..24].copy_from_slice(b"jpx ");
    fs::write(dir.path().join("brand.jpx"), &jpx).unwrap();
    run(
        &mut e,
        &format!(
            "i = imfinfo('brand.jpx'); k = imfinfo('brand.jpx', 'jpx'); A = imread('{}');
             ok = [isequal(imread('brand.jpx'), A), isequal(imread('brand.jpx', 'jpx'), A), isequal(imread('brand.jpx', 'jp2'), A), isequal(i, k)];",
            path("ref_c8_q.jp2")
        ),
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.; 4]);
    assert_eq!(text_of(&mut e, "i.Format"), "jpx");
}

#[test]
fn written_files_are_the_bytes_the_reference_decoded() {
    let (mut e, dir, fx) = session();
    let mut pinned = 0;
    for (name, image, arguments, bound, _) in OURS {
        let theirs = &fx["ours"][name];
        assert!(theirs.is_object(), "{name}: run --check-ours");
        run(
            &mut e,
            &format!("imwrite(S_{image}, '{name}', {arguments});"),
        );
        let bytes = fs::read(dir.path().join(name)).unwrap();
        if let Some(hash) = theirs["sha256"].as_str() {
            assert_eq!(bound, 0., "{name}: only lossless files are pinned");
            assert_eq!(
                hex(&Sha256::digest(&bytes)),
                hash,
                "{name}: not the bytes OpenJPEG decoded (see the module comment)"
            );
            pinned += 1;
        }
        if bound == 0. {
            run(
                &mut e,
                &format!("A = imread('{name}'); ok = isequal(A, S_{image});"),
            );
            assert_eq!(num_vec(&mut e, "ok"), [1.], "{name}");
        }
    }
    assert_eq!(pinned, 9);
}

#[test]
fn one_bit_noise_is_written_with_fewer_levels() {
    let (mut e, dir, _) = session();
    // The encoder has room for 1.4 times the raw samples; binary noise spread over
    // wavelet levels takes more (OpenJPEG's own encoder fails on this image from one
    // level on), so the file gets the levels that fit: none here.
    run(
        &mut e,
        "imwrite(S_bwn, 'n.jp2', 'Mode', 'lossless'); i = imfinfo('n.jp2'); ok = isequal(imread('n.jp2'), S_bwn);
         imwrite(S_bw, 'b.jp2', 'Mode', 'lossless'); k = imfinfo('b.jp2');",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.]);
    let noise = head(&fs::read(dir.path().join("n.jp2")).unwrap());
    assert_eq!(noise.levels, 0, "{noise:?}");
    assert_eq!(
        num_vec(&mut e, "[i.BitDepth, i.WaveletDecompositionLevels]"),
        [1., f64::from(noise.levels)]
    );
    // A binary image that compresses keeps the levels asked for.
    assert_eq!(
        num_vec(&mut e, "[k.BitDepth, k.WaveletDecompositionLevels]"),
        [1., 4.]
    );
    // Lossy binary files threshold back to logical.
    run(
        &mut e,
        "imwrite(S_bw, 'l.jp2'); L = imread('l.jp2'); ok = [islogical(L), isequal(size(L), size(S_bw))];",
    );
    assert_eq!(num_vec(&mut e, "ok"), [1., 1.]);
}

#[test]
fn bad_parameters_files_and_options_give_errors() {
    let (mut e, dir, _) = session();
    for (code, want) in [
        ("imwrite(S_g8, 'e.jpx')", "JPX files are not supported yet"),
        (
            "imwrite(S_g8, 'e.dat', 'jpx')",
            "JPX files are not supported yet",
        ),
        (
            "imwrite(int32(S_g8), 'e.jp2')",
            "Instead its type was int32.",
        ),
        (
            "imwrite(uint8(zeros(2, 2, 4)), 'e.jp2')",
            "JPEG 2000 image data must be either MxN or MxNx3.",
        ),
        (
            "imwrite(uint8(zeros(2, 2, 2)), 'e.j2c')",
            "JPEG 2000 image data must be either MxN or MxNx3.",
        ),
        (
            "imwrite(uint8(zeros(0, 3)), 'e.jp2')",
            "Expected DATA to be nonempty.",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Mode', 'fast')",
            "Mode must be 'lossy' or 'lossless'",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Mode', 1)",
            "Mode must be 'lossy' or 'lossless'",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'CompressionRatio', 0.5)",
            "CompressionRatio must be a scalar greater than or equal to 1",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'CompressionRatio', [2 3])",
            "CompressionRatio must be a scalar greater than or equal to 1",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'CompressionRatio', Inf)",
            "CompressionRatio must be a scalar greater than or equal to 1",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'CompressionRatio', 2, 'Mode', 'lossless')",
            "CompressionRatio is valid only with 'Mode' 'lossy'",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Mode', 'lossless', 'CompressionRatio', 1)",
            "CompressionRatio is valid only with 'Mode' 'lossy'",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'ProgressionOrder', 'LRPC')",
            "ProgressionOrder must be 'LRCP', 'RLCP', 'RPCL', 'PCRL' or 'CPRL'",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'QualityLayers', 0)",
            "QualityLayers must be an integer from 1 to 20",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'QualityLayers', 21)",
            "QualityLayers must be an integer from 1 to 20",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'QualityLayers', 2.5)",
            "QualityLayers must be an integer from 1 to 20",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'ReductionLevels', 0)",
            "ReductionLevels must be an integer from 1 to 8",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'ReductionLevels', 9)",
            "ReductionLevels must be an integer from 1 to 8",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'TileSize', [64 64])",
            "TileSize must be a two-element vector [height width] of integers of at least 128",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'TileSize', 128)",
            "TileSize must be a two-element vector",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'TileSize', [128.5 200])",
            "TileSize must be a two-element vector",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Comment', 5)",
            "Comment must be a string, character vector, or cell/string array of strings",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Comment', repmat('k', 1, 65532))",
            "a JPEG 2000 comment holds at most 65531 characters",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Quality', 90)",
            "the JPEG 2000 parameter 'Quality' is not supported",
        ),
        (
            "imwrite(S_g8, 'e.jp2', 'Mode')",
            "Parameter names and values must come in pairs.",
        ),
        (
            "imwrite(S_g8, [0 0 0; 1 1 1], 'e.jp2')",
            "Index values must be valid rows of the colormap.",
        ),
    ] {
        let message = err_text(&mut e, code);
        assert!(message.contains(want), "{code}: {message}");
    }
    assert!(!dir.path().join("e.jp2").exists() && !dir.path().join("e.jpx").exists());
    // imread options.
    let g8 = quote(&Path::new(FIXTURES).join("ref_g8_ll.jp2"));
    let rgba = quote(&Path::new(FIXTURES).join("ref_rgba_ll.jp2"));
    run(&mut e, "imwrite(S_g8, 'x.png');");
    for (code, want) in [
        (
            format!("imread('{g8}', 'ReductionLevel', 3)"),
            "'ReductionLevel' 3 is more than the 2 wavelet decomposition levels of the file",
        ),
        (
            format!("imread('{g8}', 'ReductionLevel', -1)"),
            "'ReductionLevel' must be a nonnegative integer",
        ),
        (
            format!("imread('{g8}', 'ReductionLevel', 1.5)"),
            "'ReductionLevel' must be a nonnegative integer",
        ),
        (
            format!("imread('{g8}', 'ReductionLevel', [1 2])"),
            "'ReductionLevel' must be a nonnegative integer",
        ),
        (
            format!("imread('{g8}', 'ReductionLevel')"),
            "parameter names and values must come in pairs",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', [1 2 3 4])"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[0 2], [1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[3 2], [1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 2 3], [1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 1.5], [1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{'ab', [1 2]}})"),
            "'PixelRegion' must be a cell array {rows, cols}",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 41], [1 2]}})"),
            "rows 1 to 41 and columns 1 to 2 are outside the 40-by-52 image",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 2], [50 53]}})"),
            "rows 1 to 2 and columns 50 to 53 are outside the 40-by-52 image",
        ),
        // The region counts in the reduced image.
        (
            format!("imread('{g8}', 'ReductionLevel', 1, 'PixelRegion', {{[1 21], [1 2]}})"),
            "rows 1 to 21 and columns 1 to 2 are outside the 20-by-26 image",
        ),
        (
            format!("imread('{g8}', 'PixelRegion', {{[1 21], [1 2]}}, 'ReductionLevel', 1)"),
            "are outside the 20-by-26 image",
        ),
        (
            format!("imread('{g8}', 'V79Compatible', 2)"),
            "'V79Compatible' must be true or false",
        ),
        (
            format!("imread('{rgba}', 'V79Compatible', true)"),
            "'V79Compatible' true is not supported for this file",
        ),
        (
            format!("imread('{g8}', 'ReductionLevel', 1, 'Frames', 2)"),
            "the JPEG 2000 parameter 'Frames' is not supported",
        ),
        (format!("imread('{g8}', 'j2c')"), "is not a J2C file."),
        (
            format!("imread('{g8}', 'j2k', 'ReductionLevel', 1)"),
            "is not a J2C file.",
        ),
        // The options of this format on another one.
        (
            "imread('x.png', 'ReductionLevel', 1)".to_owned(),
            "only imread(filename) and imread(filename, fmt) are supported yet",
        ),
        (
            "imread('x.png', 'png', 'PixelRegion', {[1 2], [1 2]})".to_owned(),
            "only imread(filename) and imread(filename, fmt) are supported yet",
        ),
    ] {
        let message = err_text(&mut e, &code);
        assert!(message.contains(want), "{code}: {message}");
    }
    run(
        &mut e,
        &format!("A = imread('{g8}', 'V79Compatible', true); ok = isequal(A, S_g8);"),
    );
    assert_eq!(num_vec(&mut e, "ok"), [1.]);
    let c8 = quote(&Path::new(FIXTURES).join("ref_c8_ll.j2k"));
    let message = err_text(&mut e, &format!("imread('{c8}', 'jp2')"));
    assert!(message.contains("is not a JP2 file."), "{message}");
    // Damaged and unsupported files.
    const BAD: &str = "JPEG 2000 file is truncated or damaged.";
    let check = |e: &mut Engine, bytes: &[u8], name: &str, want: &str, info: bool| {
        fs::write(dir.path().join(name), bytes).unwrap();
        let message = err_text(e, &format!("imread('{name}')"));
        assert!(message.contains(want), "{name}: {message}");
        if info {
            let message = err_text(e, &format!("imfinfo('{name}')"));
            assert!(message.contains(want), "imfinfo of {name}: {message}");
        } else {
            run(e, &format!("i = imfinfo('{name}');"));
        }
    };
    let jp2 = fs::read(Path::new(FIXTURES).join("ref_g8_ll.jp2")).unwrap();
    let j2k = fs::read(Path::new(FIXTURES).join("ref_c8_ll.j2k")).unwrap();
    let start = jp2.len() - codestream(&jp2).len();
    // Cut inside the boxes, inside the main header and inside the tile data.
    check(&mut e, &jp2[..30], "cut_boxes.jp2", BAD, true);
    check(&mut e, &jp2[..start + 20], "cut_header.jp2", BAD, true);
    check(&mut e, &j2k[..50], "cut_header.j2k", BAD, true);
    check(&mut e, &jp2[..jp2.len() - 400], "cut_data.jp2", BAD, true);
    check(
        &mut e,
        &j2k[..j2k.len() / 2],
        "cut_data.j2k",
        "cannot decode the JPEG 2000 file",
        false,
    );
    // No codestream box; a box length that runs past the file; no COD segment.
    check(&mut e, &jp2[..start - 8], "no_stream.jp2", BAD, true);
    let mut bad = jp2.clone();
    bad[12..16].copy_from_slice(&0x7FFF_FFFFu32.to_be_bytes());
    check(&mut e, &bad, "long_box.jp2", BAD, true);
    let cod = j2k.windows(2).position(|w| w == [0xFF, 0x52]).unwrap();
    let mut bad = j2k.clone();
    bad[cod + 1] = 0x58;
    check(&mut e, &bad, "no_cod.j2k", BAD, true);
    // More decomposition levels than the standard allows, no components, an empty image.
    let mut bad = j2k.clone();
    bad[cod + 9] = 40;
    check(&mut e, &bad, "levels.j2k", BAD, true);
    let mut bad = j2k.clone();
    bad[8..12].copy_from_slice(&0u32.to_be_bytes());
    check(&mut e, &bad, "empty.j2k", BAD, true);
    // SIZ starts at byte 2: marker, length, Rsiz, eight sizes, Csiz, then three bytes
    // per component (depth and sign, horizontal and vertical subsampling).
    let mut bad = j2k.clone();
    bad[43] = 2;
    check(
        &mut e,
        &bad,
        "subsampled.j2k",
        "subsampled components are not supported",
        false,
    );
    let mut bad = j2k.clone();
    bad[42] = 23;
    check(
        &mut e,
        &bad,
        "deep.j2k",
        "samples of 24 bits are not supported (at most 16)",
        false,
    );
    let mut bad = j2k.clone();
    bad[45] |= 0x80;
    check(
        &mut e,
        &bad,
        "signs.j2k",
        "mix signed and unsigned components",
        false,
    );
    // A header that asks for millions of 4-by-4 code-blocks (6000 by 6000 samples in
    // three components): refused before the decoder builds a record for each of them.
    let mut bad = j2k.clone();
    for at in [8, 12, 24, 28] {
        bad[at..at + 4].copy_from_slice(&6000u32.to_be_bytes());
    }
    bad[cod + 10] = 0;
    bad[cod + 11] = 0;
    fs::write(dir.path().join("blocks.j2k"), &bad).unwrap();
    let message = err_text(
        &mut e,
        "imread('blocks.j2k', 'PixelRegion', {[1 10], [1 10]})",
    );
    assert!(
        message.contains("the coding structure of the JPEG 2000 file exceeds the")
            && message.contains("MiB memory limit"),
        "{message}"
    );
    let message = err_text(&mut e, "imread('blocks.j2k')");
    assert!(message.contains("element limit"), "{message}");
    run(&mut e, "i = imfinfo('blocks.j2k');");
    assert_eq!(num_vec(&mut e, "[i.Width, i.Height]"), [6000., 6000.]);
    // A palette box in the JP2 header: indexed images are refused.
    let header = jp2.windows(4).position(|w| w == b"jp2h").unwrap() - 4;
    let length = u32::from_be_bytes(jp2[header..header + 4].try_into().unwrap()) as usize;
    let mut palette: Vec<u8> = vec![0, 0, 0, 14];
    palette.extend_from_slice(b"pclr");
    palette.extend_from_slice(&[0, 2, 1, 7, 0, 255]);
    let mut bad = jp2[..header + length].to_vec();
    bad[header..header + 4].copy_from_slice(&((length + palette.len()) as u32).to_be_bytes());
    bad.extend_from_slice(&palette);
    bad.extend_from_slice(&jp2[header + length..]);
    check(
        &mut e,
        &bad,
        "palette.jp2",
        "Indexed JPEG 2000 images are not supported.",
        false,
    );
    assert_eq!(text_of(&mut e, "i.ColorType"), "indexed");
    // Not an image at all under the extension.
    fs::write(dir.path().join("text.jp2"), b"not a JPEG 2000 file").unwrap();
    let message = err_text(&mut e, "imread('text.jp2')");
    assert!(
        message.contains("Unable to determine the file format."),
        "{message}"
    );
}

/// Writes the files of OURS for `tool/refs/image/image_jp2.py --check-ours`.
#[test]
fn dump() {
    let Ok(folder) = std::env::var("MATRUST_JP2_DUMP") else {
        return;
    };
    let (mut e, dir, _) = session();
    fs::create_dir_all(&folder).unwrap();
    for (name, image, arguments, _, _) in OURS {
        run(
            &mut e,
            &format!("imwrite(S_{image}, '{name}', {arguments});"),
        );
        fs::copy(
            dir.path().join(name),
            Path::new(&folder).join(format!("ours_{name}")),
        )
        .unwrap();
    }
}

/// Manual timing of whole imwrite / imread calls on 1024-by-1024 images:
/// `cargo test ... --test suite_signal -- image_jp2::timing --ignored --nocapture`.
#[test]
#[ignore = "manual timing"]
fn timing() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quote(dir.path())));
    run(
        &mut e,
        "[c, r] = meshgrid(0:1023, 0:1023);
         G = uint8(mod(floor((r*3 + c*2)/5) + 50*mod(floor(r/40) + floor(c/50), 2) + mod(r.*c, 5), 256));
         C = cat(3, G, 255 - G, G');",
    );
    for (label, code) in [
        (
            "write gray lossless",
            "imwrite(G, 'g.jp2', 'Mode', 'lossless');",
        ),
        ("read gray lossless", "A = imread('g.jp2');"),
        (
            "write gray ratio 10",
            "imwrite(G, 'q.jp2', 'CompressionRatio', 10);",
        ),
        ("read gray ratio 10", "A = imread('q.jp2');"),
        (
            "write RGB lossless, tiles of 256",
            "imwrite(C, 'c.jp2', 'Mode', 'lossless', 'TileSize', [256 256]);",
        ),
        ("read RGB", "A = imread('c.jp2');"),
        (
            "read RGB, region of 100 x 100",
            "A = imread('c.jp2', 'PixelRegion', {[400 499], [400 499]});",
        ),
        (
            "read RGB, reduction level 3",
            "A = imread('c.jp2', 'ReductionLevel', 3);",
        ),
    ] {
        let start = std::time::Instant::now();
        run(&mut e, code);
        eprintln!("{label}: {:.0} ms", start.elapsed().as_secs_f64() * 1000.);
    }
}
