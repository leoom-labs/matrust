//! hdrread, hdrwrite, interfileinfo, interfileread and imformats.
//! RGBE references: tool/ref-python.sh tool/refs/image/image_hdr_interfile.py writes
//! tests/fixtures/image/hdr_interfile/ (an OpenCV-written run-length file, a flat file and an
//! old-style run file with a rotated orientation) and expected.json (NumPy decoder per Walter's
//! rgbe.c, cross-checked against OpenCV's decoder; NumPy encode/decode of the round-trip input).
//! Interfile raw bytes come from NumPy dtypes '>i2', '<i2', '>f4', '<f4' in the same JSON; the
//! tests write the Interfile 3.3 headers. imformats: the public MathWorks page (doc example).
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::fs;
use std::path::Path;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/hdr_interfile"
);

fn refs() -> Json {
    serde_json::from_str(include_str!("fixtures/image/hdr_interfile/expected.json")).unwrap()
}

fn floats(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn quote(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

fn exec(e: &mut Engine, src: &str) {
    e.execute(src).unwrap_or_else(|x| panic!("{src}: {x}"));
}

fn in_folder() -> (Engine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    exec(&mut e, &format!("cd('{}');", quote(dir.path())));
    (e, dir)
}

fn err(e: &mut Engine, src: &str) -> String {
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error"),
        Err(x) => x,
    }
}

fn err_has(e: &mut Engine, src: &str, text: &str) {
    let x = err(e, src);
    assert!(x.contains(text), "{src} -> {x}\nwanted: {text}");
}

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    exec(e, &format!("tmp_v = double({expr});"));
    e.variables["tmp_v"].data().to_vec()
}

fn text(e: &mut Engine, expr: &str) -> String {
    exec(e, &format!("tmp_text = {expr};"));
    match e.array("tmp_text").unwrap() {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        other => panic!("expected char from `{expr}`, got {other:?}"),
    }
}

fn yes(e: &mut Engine, expr: &str) {
    exec(e, &format!("tmp_y = {expr};"));
    assert_eq!(values(e, "all(tmp_y(:))"), [1.0], "{expr}");
}

fn same(actual: &[f64], expected: &[f64], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: length");
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        // Both sides are float32 values held exactly in doubles.
        assert!(a == b, "{what} at {i}: got {a:e}, expected {b:e}");
    }
}

#[test]
fn hdrread_matches_numpy_and_opencv_on_rle_flat_and_old_run_fixtures() {
    let r = refs();
    let mut e = Engine::default();
    for case in ["rle_opencv", "flat", "old_rle"] {
        let c = &r[case];
        let file = Path::new(FIXTURES).join(c["file"].as_str().unwrap());
        exec(&mut e, &format!("X = hdrread('{}');", quote(&file)));
        let (rows, cols) = (c["rows"].as_u64().unwrap(), c["cols"].as_u64().unwrap());
        assert_eq!(
            values(&mut e, "size(X)"),
            [rows as f64, cols as f64, 3.],
            "{case}"
        );
        assert_eq!(text(&mut e, "class(X)"), "single", "{case}");
        same(&values(&mut e, "X"), &floats(&c["data"]), case);
    }
    // String scalar filename.
    let file = Path::new(FIXTURES).join("flat.hdr");
    exec(
        &mut e,
        &format!("Y = hdrread(\"{}\");", file.to_string_lossy()),
    );
    yes(&mut e, &format!("isequal(Y, hdrread('{}'))", quote(&file)));
}

#[test]
fn hdrwrite_round_trip_matches_numpy_rgbe_quantization() {
    let r = refs();
    let c = &r["roundtrip"];
    let (rows, cols) = (c["rows"].as_u64().unwrap(), c["cols"].as_u64().unwrap());
    let input = floats(&c["input"]);
    let (mut e, dir) = in_folder();
    let list = |v: &[f64]| {
        v.iter()
            .map(|x| format!("{x:e}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    exec(
        &mut e,
        &format!(
            "x = reshape([{}], [{rows} {cols} 3]); hdrwrite(x, 'rt.hdr'); y = hdrread('rt.hdr');",
            list(&input)
        ),
    );
    assert_eq!(text(&mut e, "class(y)"), "single");
    same(&values(&mut e, "y"), &floats(&c["expected"]), "round trip");
    // Quantized values are fixed points of encode/decode, also from single input.
    exec(&mut e, "hdrwrite(y, 'rt2.hdr'); z = hdrread('rt2.hdr');");
    yes(&mut e, "isequal(z, y)");
    // Header and the first new-style run-length scanline marker (2, 2, width).
    let bytes = fs::read(dir.path().join("rt.hdr")).unwrap();
    let head = format!(
        "#?RADIANCE\n# Made with MatRust hdrwrite\nFORMAT=32-bit_rle_rgbe\n\n-Y {rows} +X {cols}\n"
    );
    assert!(
        bytes.starts_with(head.as_bytes()),
        "{:?}",
        String::from_utf8_lossy(&bytes[..60])
    );
    assert_eq!(bytes[head.len()..head.len() + 4], [2, 2, 0, cols as u8]);
    // Run-length coding shrinks a constant image far below 4 bytes per pixel.
    exec(
        &mut e,
        "hdrwrite(repmat(reshape([0.5 2 7], 1, 1, 3), 50, 100), 'const.hdr'); c = hdrread('const.hdr');",
    );
    yes(&mut e, "size(c) == [50 100 3]");
    yes(&mut e, "c(:,:,1) == 0.5 & c(:,:,2) == 2 & c(:,:,3) == 7");
    let size = fs::metadata(dir.path().join("const.hdr")).unwrap().len();
    assert!(size < 2000, "constant 50x100 image took {size} bytes");
    // Widths below 8 are written flat (4 bytes per pixel).
    exec(
        &mut e,
        "w = reshape(1:15, 1, 5, 3); hdrwrite(w, 'narrow.hdr'); n = hdrread('narrow.hdr');",
    );
    yes(&mut e, "isequal(n, single(w))");
    let narrow = fs::read(dir.path().join("narrow.hdr")).unwrap();
    let h =
        b"#?RADIANCE\n# Made with MatRust hdrwrite\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 5\n".len();
    assert_eq!(narrow.len(), h + 5 * 4);
    // Zeros (and values below 1e-32) are black pixels.
    exec(
        &mut e,
        "hdrwrite(cat(3, [0 1e-40], [0 0], [0 0]), 'z.hdr'); q = hdrread('z.hdr');",
    );
    yes(&mut e, "q == 0");
}

#[test]
fn hdr_errors_name_the_problem() {
    let (mut e, dir) = in_folder();
    fs::write(dir.path().join("text.hdr"), "hello\n").unwrap();
    fs::write(
        dir.path().join("xyze.hdr"),
        b"#?RADIANCE\nFORMAT=32-bit_rle_xyze\n\n-Y 1 +X 1\n\x01\x02\x03\x80",
    )
    .unwrap();
    fs::write(
        dir.path().join("short.hdr"),
        b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 2\n\x01\x02\x03\x80",
    )
    .unwrap();
    fs::write(dir.path().join("res.hdr"), "#?RADIANCE\n\n-Y 2 -Y 2\n").unwrap();
    err_has(
        &mut e,
        "hdrread('missing.hdr')",
        "hdrread: file \"missing.hdr\" does not exist",
    );
    err_has(
        &mut e,
        "hdrread('text.hdr')",
        "hdrread: not a Radiance RGBE file",
    );
    err_has(
        &mut e,
        "hdrread('xyze.hdr')",
        "hdrread: XYZE files (FORMAT=32-bit_rle_xyze) are not supported",
    );
    err_has(
        &mut e,
        "hdrread('short.hdr')",
        "hdrread: the file ends before the last scanline",
    );
    err_has(
        &mut e,
        "hdrread('res.hdr')",
        "hdrread: invalid resolution line '-Y 2 -Y 2'",
    );
    err_has(
        &mut e,
        "hdrread(3)",
        "hdrread: FILENAME must be a character vector or string scalar",
    );
    err_has(&mut e, "hdrread()", "hdrread: expected one input argument");
    err_has(
        &mut e,
        "hdrwrite(-ones(2,2,3), 'n.hdr')",
        "hdrwrite: HDR values must be finite and nonnegative",
    );
    err_has(
        &mut e,
        "hdrwrite(NaN(2,2,3), 'n.hdr')",
        "hdrwrite: HDR values must be finite and nonnegative",
    );
    err_has(
        &mut e,
        "hdrwrite(1e39*ones(2,2,3), 'n.hdr')",
        "hdrwrite: HDR values must be below 2^127",
    );
    err_has(
        &mut e,
        "hdrwrite(ones(2,2), 'n.hdr')",
        "hdrwrite: HDR must be an M-by-N-by-3 array",
    );
    err_has(
        &mut e,
        "hdrwrite(uint8(ones(2,2,3)), 'n.hdr')",
        "hdrwrite: HDR must be a single or double array",
    );
    err_has(
        &mut e,
        "hdrwrite(zeros(0,2,3), 'n.hdr')",
        "hdrwrite: HDR must be nonempty",
    );
    err_has(
        &mut e,
        "hdrwrite(ones(2,2,3))",
        "hdrwrite: expected two input arguments",
    );
    err_has(
        &mut e,
        "[a, b] = hdrread('x.hdr')",
        "hdrread: too many output arguments",
    );
    assert!(!dir.path().join("n.hdr").exists());
}

const STATIC: &str = "!INTERFILE :=
!imaging modality := nucmed
!version of keys := 3.3
; a comment line
!GENERAL DATA :=
!data offset in bytes := 16
!name of data file := {data}
patient name := Test Patient ; trailing comment
!GENERAL IMAGE DATA :=
!type of data := Static
!total number of images := 4
imagedata byte order := {order}
!STATIC STUDY (General) :=
number of images/energy window := 4
!number format := {format}
!number of bytes per pixel := {bytes}
!matrix size [1] := 5
!matrix size [2] := 3
scaling factor (mm/pixel) [1] := 2.5
!END OF INTERFILE :=
";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Header `name.hdr` and data `name.img` (16 bytes of padding first, as the header says).
fn write_interfile(dir: &Path, name: &str, header: &str, data: &[u8]) {
    let mut bytes = vec![0xEE; 16];
    bytes.extend_from_slice(data);
    fs::write(dir.join(format!("{name}.img")), bytes).unwrap();
    fs::write(
        dir.join(format!("{name}.hdr")),
        header.replace("{data}", &format!("{name}.img")),
    )
    .unwrap();
}

fn static_header(order: &str, format: &str, bytes: u32) -> String {
    STATIC
        .replace("{order}", order)
        .replace("{format}", format)
        .replace("{bytes}", &bytes.to_string())
}

#[test]
fn interfileread_int16_and_float32_in_both_byte_orders() {
    let r = refs();
    let c = &r["interfile"];
    let (mut e, dir) = in_folder();
    for (name, order, format, bytes, class, key) in [
        (
            "i16be",
            "BIGENDIAN",
            "signed integer",
            2,
            "int16",
            "int16_be",
        ),
        (
            "i16le",
            "LITTLEENDIAN",
            "signed integer",
            2,
            "int16",
            "int16_le",
        ),
        (
            "f32be",
            "BIGENDIAN",
            "short float",
            4,
            "single",
            "float32_be",
        ),
        (
            "f32le",
            "LITTLEENDIAN",
            "short float",
            4,
            "single",
            "float32_le",
        ),
    ] {
        let header = static_header(order, format, bytes);
        write_interfile(dir.path(), name, &header, &hex(c[key].as_str().unwrap()));
        exec(&mut e, &format!("X = interfileread('{name}.hdr');"));
        assert_eq!(text(&mut e, "class(X)"), class, "{name}");
        assert_eq!(values(&mut e, "size(X)"), [3., 5., 4.], "{name}");
        let want = floats(&c[if class == "int16" { "int16" } else { "float32" }]);
        same(&values(&mut e, "X"), &want, name);
    }
    // Default byte order (no key) is big-endian; CRLF line ends are accepted.
    let header = static_header("BIGENDIAN", "signed integer", 2)
        .replace("imagedata byte order := BIGENDIAN\n", "")
        .replace('\n', "\r\n");
    write_interfile(
        dir.path(),
        "default",
        &header,
        &hex(c["int16_be"].as_str().unwrap()),
    );
    same(
        &values(&mut e, "interfileread('default.hdr')"),
        &floats(&c["int16"]),
        "default order",
    );
    // Header from a string scalar and an absolute path.
    let abs = dir.path().join("i16be.hdr");
    exec(
        &mut e,
        &format!("A = interfileread(\"{}\");", abs.to_string_lossy()),
    );
    yes(&mut e, "isequal(A, interfileread('i16be.hdr'))");
}

#[test]
fn interfileread_windows_dynamic_groups_blocks_and_uint8() {
    let r = refs();
    let c = &r["interfile"];
    let raw = hex(c["int16_be"].as_str().unwrap());
    let all = floats(&c["int16"]);
    let (mut e, dir) = in_folder();
    // Two energy windows of two images each.
    let header = static_header("BIGENDIAN", "signed integer", 2).replace(
        "number of images/energy window := 4",
        "number of images/energy window := 2\nnumber of energy windows := 2",
    );
    write_interfile(dir.path(), "win", &header, &raw);
    same(
        &values(&mut e, "interfileread('win.hdr')"),
        &all[..30],
        "window 1",
    );
    same(
        &values(&mut e, "interfileread('win.hdr', 1)"),
        &all[..30],
        "window 1 explicit",
    );
    same(
        &values(&mut e, "interfileread('win.hdr', 2)"),
        &all[30..],
        "window 2",
    );
    yes(
        &mut e,
        "size(interfileread('win.hdr', uint8(2))) == [3 5 2]",
    );
    err_has(
        &mut e,
        "interfileread('win.hdr', 3)",
        "interfileread: WINDOW must be an integer energy window number from 1 to 2",
    );
    err_has(
        &mut e,
        "interfileread('win.hdr', 1.5)",
        "interfileread: WINDOW must be an integer",
    );
    // Dynamic: two frame groups, image counts summed (no total key).
    let dynamic = "!INTERFILE :=
!name of data file := {data}
!data offset in bytes := 16
!type of data := Dynamic
number of frame groups := 2
!DYNAMIC STUDY (each frame group) :=
!frame group number := 1
!matrix size [1] := 5
!matrix size [2] := 3
!number format := signed integer
!number of bytes per pixel := 2
!number of images this frame group := 3
image duration (sec) := 10
!frame group number := 2
!matrix size [1] := 5
!matrix size [2] := 3
!number format := signed integer
!number of bytes per pixel := 2
!number of images this frame group := 1
image duration (sec) := 30
!END OF INTERFILE :=
";
    write_interfile(dir.path(), "dyn", dynamic, &raw);
    same(&values(&mut e, "interfileread('dyn.hdr')"), &all, "dynamic");
    exec(&mut e, "d = interfileinfo('dyn.hdr');");
    yes(
        &mut e,
        "iscell(d.NumberOfImagesThisFrameGroup) && isequal(d.NumberOfImagesThisFrameGroup, {3, 1})",
    );
    yes(
        &mut e,
        "isequal(d.ImageDurationSec, {10, 30}) && strcmp(d.TypeOfData, 'Dynamic')",
    );
    write_interfile(
        dir.path(),
        "dynbad",
        &dynamic.replacen("!matrix size [2] := 3", "!matrix size [2] := 2", 1),
        &raw,
    );
    err_has(
        &mut e,
        "interfileread('dynbad.hdr')",
        "interfileread: images in the energy window must have the same size",
    );
    // 'data starting block' counts 2048-byte blocks; one image of unsigned bytes is 2-D.
    let header = "!INTERFILE :=\n!name of data file := blk.img\ndata starting block := 1\n!number format := unsigned integer\n!number of bytes per pixel := 1\n!matrix size [1] := 4\n!matrix size [2] := 2\n";
    let mut data = vec![0u8; 2048];
    data.extend([0, 1, 2, 3, 250, 251, 252, 255]);
    fs::write(dir.path().join("blk.img"), data).unwrap();
    fs::write(dir.path().join("blk.hdr"), header).unwrap();
    exec(&mut e, "B = interfileread('blk.hdr');");
    assert_eq!(text(&mut e, "class(B)"), "uint8");
    yes(&mut e, "isequal(B, uint8([0 1 2 3; 250 251 252 255]))");
}

#[test]
fn interfileinfo_turns_keys_into_fields() {
    let (mut e, dir) = in_folder();
    let header = static_header("BIGENDIAN", "signed integer", 2);
    write_interfile(dir.path(), "info", &header, &[0; 120]);
    exec(&mut e, "s = interfileinfo('info.hdr');");
    exec(&mut e, "f = fieldnames(s);");
    let first = [
        "Filename",
        "FileModDate",
        "FileSize",
        "ImagingModality",
        "VersionOfKeys",
    ];
    for (i, name) in first.iter().enumerate() {
        assert_eq!(text(&mut e, &format!("f{{{}}}", i + 1)), *name);
    }
    // '!INTERFILE :=' has no value: no field. Section headers are skipped too.
    yes(
        &mut e,
        "~isfield(s, 'Interfile') && ~isfield(s, 'GeneralData') && ~isfield(s, 'EndOfInterfile')",
    );
    assert_eq!(text(&mut e, "s.ImagingModality"), "nucmed");
    yes(
        &mut e,
        "s.VersionOfKeys == 3.3 && s.DataOffsetInBytes == 16",
    );
    assert_eq!(text(&mut e, "s.NameOfDataFile"), "info.img");
    assert_eq!(text(&mut e, "s.PatientName"), "Test Patient");
    assert_eq!(text(&mut e, "s.ImagedataByteOrder"), "BIGENDIAN");
    yes(
        &mut e,
        "s.MatrixSize1 == 5 && s.MatrixSize2 == 3 && s.ScalingFactorMmPixel1 == 2.5",
    );
    yes(
        &mut e,
        "s.NumberOfImagesEnergyWindow == 4 && s.NumberOfBytesPerPixel == 2",
    );
    yes(
        &mut e,
        &format!(
            "s.FileSize == {}",
            header.replace("{data}", "info.img").len()
        ),
    );
    yes(
        &mut e,
        "endsWith(s.Filename, 'info.hdr') && ischar(s.FileModDate)",
    );
}

#[test]
fn interfile_errors_name_the_problem() {
    let (mut e, dir) = in_folder();
    let base = static_header("BIGENDIAN", "signed integer", 2);
    let raw = vec![0u8; 16 + 120];
    let case = |name: &str, header: &str| {
        fs::write(dir.path().join(format!("{name}.img")), &raw).unwrap();
        fs::write(
            dir.path().join(format!("{name}.hdr")),
            header.replace("{data}", &format!("{name}.img")),
        )
        .unwrap();
    };
    case("tomo", &base.replace(":= Static", ":= Tomographic"));
    err_has(
        &mut e,
        "interfileread('tomo.hdr')",
        "interfileread: type of data 'Tomographic' is not supported; only Static and Dynamic Interfile data can be read",
    );
    case("bit", &base.replace(":= signed integer", ":= bit"));
    err_has(
        &mut e,
        "interfileread('bit.hdr')",
        "interfileread: number format 'bit' is not supported",
    );
    case("ascii", &base.replace(":= signed integer", ":= ASCII"));
    err_has(
        &mut e,
        "interfileread('ascii.hdr')",
        "interfileread: number format 'ascii' is not supported",
    );
    case("odd", &base.replace("pixel := 2", "pixel := 3"));
    err_has(
        &mut e,
        "interfileread('odd.hdr')",
        "interfileread: number format 'signed integer' with 3 bytes per pixel is not supported",
    );
    case("order", &base.replace(":= BIGENDIAN", ":= MIDDLEENDIAN"));
    err_has(
        &mut e,
        "interfileread('order.hdr')",
        "interfileread: imagedata byte order must be BIGENDIAN or LITTLEENDIAN",
    );
    case("nosize", &base.replace("!matrix size [2] := 3\n", ""));
    err_has(
        &mut e,
        "interfileread('nosize.hdr')",
        "interfileread: the header has no 'matrix size [2]' key",
    );
    case("big", &base.replace("[1] := 5", "[1] := 500"));
    err_has(
        &mut e,
        "interfileread('big.hdr')",
        "is too short: 12000 bytes needed from byte 16, file has 136",
    );
    case(
        "nodata",
        &base.replace("!name of data file := {data}\n", ""),
    );
    err_has(
        &mut e,
        "interfileread('nodata.hdr')",
        "interfileread: the header has no 'name of data file' key",
    );
    case("gone", &base.replace("{data}", "elsewhere.img"));
    err_has(
        &mut e,
        "interfileread('gone.hdr')",
        "interfileread: unable to open data file",
    );
    fs::write(dir.path().join("plain.hdr"), "hello := world\n").unwrap();
    err_has(
        &mut e,
        "interfileinfo('plain.hdr')",
        "interfileinfo: not an Interfile header; the first key must be '!INTERFILE :='",
    );
    fs::write(dir.path().join("sep.hdr"), "!INTERFILE :=\njust words\n").unwrap();
    err_has(
        &mut e,
        "interfileinfo('sep.hdr')",
        "interfileinfo: line 2 of the header has no ':=' separator",
    );
    err_has(
        &mut e,
        "interfileinfo('none.hdr')",
        "interfileinfo: file \"none.hdr\" does not exist",
    );
    err_has(
        &mut e,
        "interfileread()",
        "interfileread: expected interfileread(filename)",
    );
    err_has(
        &mut e,
        "interfileinfo(1)",
        "interfileinfo: FILENAME must be a character vector or string scalar",
    );
}

#[test]
fn imformats_lists_queries_and_edits_the_session_registry() {
    let (mut e, dir) = in_folder();
    exec(&mut e, "f = imformats;");
    yes(&mut e, "isstruct(f) && isequal(size(f), [1 13])");
    exec(&mut e, "n = fieldnames(f);");
    yes(
        &mut e,
        "isequal(n', {'ext','isa','info','read','write','alpha','description'})",
    );
    yes(
        &mut e,
        "isequal([f.ext], {'bmp','gif','jp2','j2c','j2k','jpg','jpeg','pbm','pcx','pgm','png','pnm','ppm','ras','tif','tiff','xwd'})",
    );
    yes(&mut e, "isequal([f.alpha], [0 0 0 0 0 0 0 1 0 0 0 0 0])");
    // JPEG 2000 entry: ext, handles, description and live round-trip.
    exec(&mut e, "j = imformats('jp2');");
    assert_eq!(text(&mut e, "j.description"), "JPEG 2000");
    assert_eq!(text(&mut e, "func2str(j.read)"), "imread");
    assert_eq!(text(&mut e, "func2str(j.write)"), "imwrite");
    assert_eq!(text(&mut e, "func2str(j.info)"), "imfinfo");
    yes(
        &mut e,
        "isequal(j.ext, {'jp2','j2c','j2k'}) && j.alpha == 0 && isa(j.isa, 'function_handle')",
    );
    assert_eq!(
        text(&mut e, "getfield(imformats('j2c'), 'description')"),
        "JPEG 2000"
    );
    assert_eq!(
        text(&mut e, "getfield(imformats('.J2K'), 'description')"),
        "JPEG 2000"
    );
    exec(
        &mut e,
        "imwrite(uint8([10 40; 90 200]), 'a.jp2', 'Mode', 'lossless'); J = j.read('a.jp2'); jok = j.isa('a.jp2'); ji = j.info('a.jp2');",
    );
    yes(
        &mut e,
        "isequal(J, uint8([10 40; 90 200])) && jok && ji.Width == 2",
    );
    exec(&mut e, "p = imformats('png');");
    assert_eq!(text(&mut e, "p.description"), "Portable Network Graphics");
    assert_eq!(text(&mut e, "func2str(p.read)"), "imread");
    assert_eq!(text(&mut e, "func2str(p.write)"), "imwrite");
    assert_eq!(text(&mut e, "func2str(p.info)"), "imfinfo");
    yes(&mut e, "isequal(p.ext, {'png'}) && p.alpha == 1");
    // The handles work: isa/info/read on a real PNG file.
    exec(
        &mut e,
        "imwrite(uint8([0 128; 255 7]), 'a.png'); A = p.read('a.png'); ok = p.isa('a.png'); i = p.info('a.png');",
    );
    yes(
        &mut e,
        "isequal(A, uint8([0 128; 255 7])) && ok && i.Width == 2",
    );
    // Lookup is case-insensitive, takes a leading dot and second extensions.
    assert_eq!(
        text(&mut e, "getfield(imformats('.TIFF'), 'description')"),
        "Tagged Image File Format"
    );
    assert_eq!(
        text(&mut e, "getfield(imformats(\"jpeg\"), 'description')"),
        "Joint Photographic Experts Group"
    );
    exec(&mut e, "g = imformats('gif');");
    yes(&mut e, "isempty(g.read) && isa(g.write, 'function_handle')");
    exec(&mut e, "none = imformats('xyz');");
    yes(
        &mut e,
        "isstruct(none) && isempty(none) && isfield(none, 'description')",
    );
    // Doc example: add a format whose functions do not exist.
    exec(
        &mut e,
        "s = struct('ext','abc','isa',@isabc,'info',@abcinfo,'read',@readabc,'write','','alpha',0,'description','My ABC Format'); r = imformats('add', s);",
    );
    yes(&mut e, "numel(r) == 14 && numel(imformats) == 14");
    exec(&mut e, "q = imformats('abc');");
    assert_eq!(text(&mut e, "q.description"), "My ABC Format");
    assert_eq!(text(&mut e, "func2str(q.read)"), "readabc");
    yes(
        &mut e,
        "isequal(q.ext, {'abc'}) && isempty(q.write) && ischar(q.write)",
    );
    err_has(
        &mut e,
        "imformats('add', s)",
        "imformats: format 'abc' is already in the registry",
    );
    // update replaces the entry in place.
    exec(
        &mut e,
        "s.description = \"Changed\"; s.ext = {'abc', 'abd'}; r = imformats('update', 'abc', s);",
    );
    assert_eq!(
        text(&mut e, "getfield(imformats('abd'), 'description')"),
        "Changed"
    );
    yes(&mut e, "numel(r) == 14");
    // remove, then factory restores the list.
    exec(
        &mut e,
        "r = imformats('remove', 'png'); r = imformats('remove', 'abd');",
    );
    yes(&mut e, "numel(r) == 12 && isempty(imformats('png'))");
    err_has(
        &mut e,
        "imformats('remove', 'png')",
        "imformats: format 'png' is not in the format registry",
    );
    err_has(
        &mut e,
        "imformats('update', 'png', s)",
        "imformats: format 'png' is not in the format registry",
    );
    exec(&mut e, "r = imformats('factory');");
    yes(
        &mut e,
        "numel(r) == 13 && ~isempty(imformats('png')) && isempty(imformats('abc'))",
    );
    // A struct replaces the whole registry.
    exec(&mut e, "r = imformats(s);");
    yes(&mut e, "numel(r) == 1 && numel(imformats) == 1");
    // Registries are per session.
    let mut other = Engine::default();
    yes(&mut other, "numel(imformats) == 13");
    exec(&mut e, "imformats('factory');");
    // imread/imwrite never consult added entries.
    exec(
        &mut e,
        "imformats('add', setfield(s, 'ext', 'zzz')); B = imread('a.png');",
    );
    yes(&mut e, "isequal(B, A)");
    drop(dir);
}

#[test]
fn imformats_prints_its_table_and_rejects_bad_structs() {
    let mut e = Engine::default();
    let out = e.execute("imformats").unwrap().output.join("\n");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("EXT"), "{out}");
    for word in ["ISA", "INFO", "READ", "WRITE", "ALPHA", "DESCRIPTION"] {
        assert!(lines[0].contains(word), "{out}");
    }
    assert!(lines[1].chars().all(|c| c == '-'), "{out}");
    assert_eq!(lines.len(), 15, "{out}");
    let png = lines.iter().find(|l| l.starts_with("png ")).unwrap();
    assert!(
        png.contains("imread") && png.contains("Portable Network Graphics"),
        "{png}"
    );
    assert!(lines.iter().any(|l| l.starts_with("jpg jpeg")), "{out}");
    // `imformats;` prints too (no output argument), `imformats();` as well.
    assert_eq!(e.execute("imformats;").unwrap().output.join("\n"), out);
    assert_eq!(e.execute("imformats();").unwrap().output.join("\n"), out);
    assert!(e.execute("r = imformats;").unwrap().output.is_empty());
    let good = "struct('ext','abc','isa',[],'info',[],'read',@imread,'write',[],'alpha',0,'description','d')";
    err_has(
        &mut e,
        "imformats('add', struct('ext','abc'))",
        "imformats: FORMATSTRUCT must be a struct with the fields ext, isa, info, read, write, alpha and description",
    );
    err_has(
        &mut e,
        "imformats('add', 3)",
        "imformats: FORMATSTRUCT must be a struct",
    );
    err_has(
        &mut e,
        &format!("imformats('add', setfield({good}, 'alpha', 2))"),
        "imformats: the alpha field must be 0 or 1",
    );
    err_has(
        &mut e,
        &format!("imformats('add', setfield({good}, 'read', 5))"),
        "imformats: the read field must be a function handle, a function name or empty",
    );
    err_has(
        &mut e,
        &format!("imformats('add', setfield({good}, 'ext', ''))"),
        "imformats: the ext field must be a nonempty",
    );
    err_has(
        &mut e,
        &format!("imformats('add', setfield({good}, 'description', 1))"),
        "imformats: the description field must be a character vector",
    );
    err_has(
        &mut e,
        "imformats('add')",
        "imformats: 'add' needs more input arguments",
    );
    err_has(
        &mut e,
        "imformats('remove', 'png', 1, 2)",
        "imformats: expected imformats, imformats(fmt)",
    );
    err_has(
        &mut e,
        "imformats(5)",
        "imformats: FMT must be a nonempty character vector or string scalar",
    );
    err_has(
        &mut e,
        "[a, b] = imformats()",
        "imformats: too many output arguments",
    );
    yes(&mut e, "numel(imformats) == 13");
}

#[test]
fn hdr_multi_strip_and_power_of_two_width_round_trip() {
    let (mut e, _dir) = in_folder();
    // 32x64 (width divisible by 64: exercises stride padding and two full 16-row strips)
    // and 40x70 (non-multiple-of-16 height: exercises partial last strip of 8 rows),
    // tested with both double and single inputs.
    for (rows, cols, tag) in [(32usize, 64usize, "pow2"), (40usize, 70usize, "rect")] {
        exec(
            &mut e,
            &format!(
                "[cc, rr] = meshgrid(0:{}, 0:{}); \
                 r = (rr + 1) / 32; \
                 g = (cc + 0.5) / 16; \
                 b = mod(rr + cc, 7) * 0.25; \
                 img_d = cat(3, r, g, b); \
                 hdrwrite(img_d, '{tag}_d.hdr'); \
                 out_d = hdrread('{tag}_d.hdr'); \
                 hdrwrite(out_d, '{tag}_s.hdr'); \
                 out_s = hdrread('{tag}_s.hdr');",
                cols - 1,
                rows - 1
            ),
        );
        assert_eq!(text(&mut e, "class(out_d)"), "single", "{tag}");
        assert_eq!(
            values(&mut e, "size(out_d)"),
            [rows as f64, cols as f64, 3.],
            "{tag}"
        );
        // RGBE quantization preserves each pixel to ~1/128 of its max channel,
        // and re-encoding the decoded single image is an exact fixed point.
        yes(
            &mut e,
            "max(abs(double(out_d(:)) - img_d(:))) <= 0.05 && isequal(out_s, out_d)",
        );
    }
}
