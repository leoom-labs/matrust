//! analyze75info/analyze75read and dpxinfo/dpxread against fixtures written by
//! tool/refs/image/b03_files.py: Analyze 7.5 files and header fields from nibabel 5.5,
//! DPX files from a SMPTE 268M header writer, pixel values from NumPy.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/image/b03_files")
}
fn expected() -> Json {
    serde_json::from_slice(&std::fs::read(dir().join("expected.json")).unwrap()).unwrap()
}
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}
fn run(engine: &mut Engine, code: &str) {
    engine
        .execute(code)
        .unwrap_or_else(|e| panic!("{code}\n{e}"));
}
fn error(code: &str) -> String {
    match Engine::default().execute(code) {
        Ok(_) => panic!("expected an error from {code}"),
        Err(e) => e.to_string(),
    }
}
fn numbers(engine: &Engine, name: &str) -> Vec<f64> {
    match engine.array(name).unwrap() {
        Array::Numeric(m) => m.data().to_vec(),
        other => panic!("{name}: expected double, got {}", other.class()),
    }
}
fn text(engine: &Engine, name: &str) -> String {
    match engine.array(name).unwrap() {
        Array::Character(c) => c.to_utf8(&AtomicBool::new(false)).unwrap(),
        Array::Numeric(m) if m.data().is_empty() => String::new(),
        other => panic!("{name}: expected text, got {}", other.class()),
    }
}
fn json_numbers(v: &Json) -> Vec<f64> {
    match v {
        Json::Array(a) => a.iter().map(|x| x.as_f64().unwrap()).collect(),
        x => vec![x.as_f64().unwrap()],
    }
}
/// Compare `expr` (evaluated into t__) with a JSON string, number or number list.
fn check_field(engine: &mut Engine, expr: &str, want: &Json, case: &str) {
    run(engine, &format!("t__ = {expr};"));
    match want {
        Json::String(s) => assert_eq!(&text(engine, "t__"), s, "{case}: {expr}"),
        other => assert_eq!(
            numbers(engine, "t__"),
            json_numbers(other),
            "{case}: {expr}"
        ),
    }
}
/// class, size and column-major values of X.
fn check_image(engine: &mut Engine, want: &Json, case: &str) {
    run(
        engine,
        "c__ = class(X); s__ = size(X); v__ = double(X(:))';",
    );
    assert_eq!(
        text(engine, "c__"),
        want["class"].as_str().unwrap(),
        "{case}"
    );
    assert_eq!(
        numbers(engine, "s__"),
        json_numbers(&want["size"]),
        "{case}"
    );
    assert_eq!(
        numbers(engine, "v__"),
        json_numbers(&want["data"]),
        "{case}"
    );
}

#[test]
fn analyze75info_fields_vs_nibabel_headers() {
    // Reference: nibabel 5.5 AnalyzeHeader fields of the files it wrote (b03_files.py).
    let exp = expected();
    for (case, want) in exp["analyze"].as_object().unwrap() {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "info = analyze75info({});",
                quoted(&dir().join(format!("{case}.hdr")))
            ),
        );
        for (key, value) in want.as_object().unwrap() {
            if matches!(key.as_str(), "data" | "size" | "class") {
                continue;
            }
            check_field(&mut e, &format!("info.{key}"), value, case);
        }
        for (key, value) in [
            ("Format", "Analyze"),
            ("FormatVersion", "7.5"),
            ("ColorType", "grayscale"),
        ] {
            check_field(
                &mut e,
                &format!("info.{key}"),
                &Json::String(value.into()),
                case,
            );
        }
        run(
            &mut e,
            "d__ = double(ischar(info.FileModDate) && ~isempty(info.FileModDate)); f__ = info.Filename;",
        );
        assert_eq!(numbers(&e, "d__"), [1.]);
        assert!(text(&e, "f__").ends_with(&format!("{case}.hdr")));
    }
}

#[test]
fn analyze75read_volumes_vs_nibabel_int16_uint8_float32_4d() {
    // Reference: nibabel array (x, y, z[, t]) with x and y swapped, column-major
    // (b03_files.py): int16 big endian, uint8 little endian, float32 big endian, 4-D int16.
    let exp = expected();
    for (case, want) in exp["analyze"].as_object().unwrap() {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "X = analyze75read({});",
                quoted(&dir().join(format!("{case}.hdr")))
            ),
        );
        check_image(&mut e, want, case);
    }
}

#[test]
fn analyze_call_forms_and_byte_order_option() {
    // Reference: nibabel volume of a_int16_be / a_uint8_le (b03_files.py).
    let exp = expected();
    let stem = dir().join("a_int16_be");
    let stem_text = stem.to_string_lossy().replace('\'', "''");
    for code in [
        format!("X = analyze75read('{stem_text}');"),
        format!("X = analyze75read('{stem_text}.img');"),
        format!("X = analyze75read(analyze75info('{stem_text}.img'));"),
        format!("X = analyze75read(analyze75info('{stem_text}', 'ByteOrder', 'ieee-be'));"),
        format!("X = analyze75read(\"{stem_text}.hdr\");"),
    ] {
        let mut e = Engine::default();
        run(&mut e, &code);
        check_image(&mut e, &exp["analyze"]["a_int16_be"], &code);
    }
    let mut e = Engine::default();
    let le = dir().join("a_uint8_le.hdr");
    run(
        &mut e,
        &format!(
            "info = analyze75info({}, 'byteorder', 'ieee-le'); b = info.ByteOrder;",
            quoted(&le)
        ),
    );
    assert_eq!(text(&e, "b"), "ieee-le");
    // Forcing the wrong order reads dim[0] = 3 as 768.
    let err = error(&format!(
        "analyze75info('{stem_text}', 'ByteOrder', 'ieee-le')"
    ));
    assert!(
        err.contains("analyze75info: invalid number of dimensions 768"),
        "{err}"
    );
}

#[test]
fn dpxinfo_fields_vs_smpte_reference_writer() {
    // Reference: header values written by the SMPTE 268M writer in b03_files.py.
    let exp = expected();
    for (case, want) in exp["dpx"].as_object().unwrap() {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "info = dpxinfo({});",
                quoted(&dir().join(format!("{case}.dpx")))
            ),
        );
        for (key, value) in want.as_object().unwrap() {
            if matches!(key.as_str(), "data" | "size" | "class") {
                continue;
            }
            let expr = if key == "Descriptor" {
                "info.Descriptor{1}".to_owned()
            } else {
                format!("info.{key}")
            };
            check_field(&mut e, &expr, value, case);
        }
        check_field(&mut e, "info.Format", &Json::String("DPX".into()), case);
        check_field(
            &mut e,
            "info.DataSign{1}",
            &Json::String("Unsigned".into()),
            case,
        );
        check_field(
            &mut e,
            "info.ImageElementDescription{1}",
            &Json::String("element 1".into()),
            case,
        );
        check_field(
            &mut e,
            "info.SourceImageFilename",
            &Json::String("source.dpx".into()),
            case,
        );
        check_field(
            &mut e,
            "info.PixelAspectRatio",
            &serde_json::json!([1, 1]),
            case,
        );
    }
}

#[test]
fn dpxread_pixels_8_10_12_16_bit_rgb_luma_vs_reference() {
    // Reference: NumPy values the b03_files.py writer packed: 8-bit RGB/RGBA, 10-bit
    // filled methods A and B (RGB and luma), 12-bit methods A and B, 16-bit RGB and luma,
    // big and little endian.
    let exp = expected();
    for (case, want) in exp["dpx"].as_object().unwrap() {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "X = dpxread({});",
                quoted(&dir().join(format!("{case}.dpx")))
            ),
        );
        check_image(&mut e, want, case);
    }
}

#[test]
fn analyze_dpx_validation_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let copy = |from: &str, to: &str, edit: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = std::fs::read(dir().join(from)).unwrap();
        edit(&mut bytes);
        let path = tmp.path().join(to);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    // Packed 10-bit (packing 0) is left out; element 1 packing is at byte 780 + 24.
    let packed = copy("dpx_rgb10a_be.dpx", "packed.dpx", &|b| {
        b[804..806].copy_from_slice(&[0, 0])
    });
    let err = error(&format!("dpxread({})", quoted(&packed)));
    assert!(
        err.contains("dpxread: 10-bit packed DPX data (packing 0) is not supported yet"),
        "{err}"
    );
    let bad = copy("dpx_rgb8_be.dpx", "bad.dpx", &|b| {
        b[..4].copy_from_slice(b"ABCD")
    });
    let err = error(&format!("dpxinfo({})", quoted(&bad)));
    assert!(err.contains("dpxinfo: not a DPX file"), "{err}");
    let short = copy("dpx_rgb16_be.dpx", "short.dpx", &|b| b.truncate(2060));
    let err = error(&format!("dpxread({})", quoted(&short)));
    assert!(
        err.contains("dpxread: file has 2060 bytes; the image needs 2084"),
        "{err}"
    );
    let err = error("dpxinfo()");
    assert!(
        err.contains("dpxinfo: Not enough input arguments."),
        "{err}"
    );
    let err = error("dpxread(1, 2)");
    assert!(err.contains("dpxread: Too many input arguments."), "{err}");

    // Analyze: RGB data type (128, at byte 70 big endian) is not read; truncated image.
    copy("a_int16_be.img", "rgb.img", &|_| {});
    copy("a_int16_be.hdr", "rgb.hdr", &|b| {
        b[70..72].copy_from_slice(&[0, 128])
    });
    let err = error(&format!(
        "analyze75read({})",
        quoted(&tmp.path().join("rgb"))
    ));
    assert!(
        err.contains("analyze75read: data type DT_RGB is not supported yet"),
        "{err}"
    );
    copy("a_int16_be.hdr", "cut.hdr", &|_| {});
    copy("a_int16_be.img", "cut.img", &|b| b.truncate(40));
    let err = error(&format!(
        "analyze75read({})",
        quoted(&tmp.path().join("cut.hdr"))
    ));
    assert!(
        err.contains("analyze75read: image file has 40 bytes; the header needs 48"),
        "{err}"
    );
    let err = error(&format!(
        "analyze75info({}, 'ByteOrder', 'middle')",
        quoted(&tmp.path().join("cut"))
    ));
    assert!(
        err.contains("analyze75info: ByteOrder must be 'ieee-le' or 'ieee-be'"),
        "{err}"
    );
    let err = error(&format!(
        "analyze75info({}, 'Endian', 'ieee-le')",
        quoted(&tmp.path().join("cut"))
    ));
    assert!(
        err.contains("analyze75info: unknown option 'Endian'"),
        "{err}"
    );
    let err = error("analyze75read(struct('Filename', 'x.hdr'))");
    assert!(
        err.contains("analyze75read: info struct has no ByteOrder field"),
        "{err}"
    );
    let err = error(&format!(
        "analyze75info({})",
        quoted(&tmp.path().join("missing"))
    ));
    assert!(err.contains("analyze75info: unable to open"), "{err}");
}
