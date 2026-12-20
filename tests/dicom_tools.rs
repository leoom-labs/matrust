//! dicomuid, dicomdisp and dicomfind. Expected rows and values: pydicom 3.0 walk of
//! the existing tests/fixtures/dicom files (tool/refs/image/b03_files.py writes
//! tests/fixtures/image/b03_files/expected.json); nothing external runs here.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn dicom(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/dicom")
        .join(name)
}
fn expected() -> Json {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/image/b03_files/expected.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}
fn run(engine: &mut Engine, code: &str) -> Vec<String> {
    engine
        .execute(code)
        .unwrap_or_else(|e| panic!("{code}\n{e}"))
        .output
}
fn error(code: &str) -> String {
    match Engine::default().execute(code) {
        Ok(_) => panic!("expected an error from {code}"),
        Err(e) => e.to_string(),
    }
}
fn text(engine: &Engine, name: &str) -> String {
    match engine.array(name).unwrap() {
        Array::Character(c) => c.to_utf8(&AtomicBool::new(false)).unwrap(),
        other => panic!("{name}: expected text, got {}", other.class()),
    }
}
fn numbers(engine: &Engine, name: &str) -> Vec<f64> {
    match engine.array(name).unwrap() {
        Array::Numeric(m) => m.data().to_vec(),
        other => panic!("{name}: expected double, got {}", other.class()),
    }
}
/// Element rows: the lines that start with the 7-digit byte location.
fn rows(output: &[String]) -> Vec<String> {
    output
        .iter()
        .flat_map(|l| l.lines())
        .filter(|l| l.len() > 8 && l[..7].bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

#[test]
fn dicomuid_1000_unique_and_format() {
    // Reference: PS3.5 9.1 UID rules (digits and dots, components without leading zeros,
    // at most 64 characters) and the ISO/IEC 9834-8 "2.25" UUID root.
    let mut e = Engine::default();
    let mut seen = HashSet::new();
    for _ in 0..1000 {
        run(&mut e, "u = dicomuid();");
        let uid = text(&e, "u");
        assert!(uid.len() <= 64 && uid.starts_with("2.25."), "{uid}");
        for part in uid.split('.') {
            assert!(
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()),
                "{uid}"
            );
            assert!(part == "0" || !part.starts_with('0'), "{uid}");
        }
        assert!(seen.insert(uid));
    }
    run(&mut e, "c = class(dicomuid); s = size(dicomuid, 1);");
    assert_eq!(text(&e, "c"), "char");
    assert_eq!(numbers(&e, "s"), [1.]);
}

#[test]
fn dicomdisp_rows_match_pydicom_walk() {
    // Reference: pydicom 3.0 offsets (value_tell/file_tell/seq_item_tell), tags, VRs,
    // lengths and values of a plain file, nested undefined-length sequences, defined-length
    // implicit VR sequences and explicit VR big endian (b03_files.py).
    let exp = expected();
    for (case, want) in exp["dicomdisp"].as_object().unwrap() {
        let mut e = Engine::default();
        let output = run(
            &mut e,
            &format!("dicomdisp({})", quoted(&dicom(&format!("{case}.dcm")))),
        );
        let want: Vec<String> = want
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let got = rows(&output);
        assert_eq!(got.len(), want.len(), "{case}:\n{}", got.join("\n"));
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g, w, "{case}");
        }
        assert!(
            output
                .iter()
                .any(|l| l.starts_with("Transfer syntax: 1.2.840.10008.1.2"))
        );
        assert!(output.iter().any(|l| l.starts_with("Location Level Tag")));
    }
}

#[test]
fn dicomdisp_options_and_errors() {
    let exp = expected();
    let file = dicom("explicit_le_undefined.dcm");
    let want = exp["dicomdisp"]["explicit_le_undefined"]
        .as_array()
        .unwrap()
        .len();
    let mut e = Engine::default();
    for code in [
        format!("dicomdisp({}, 'UseVRHeuristic', false)", quoted(&file)),
        format!("dicomdisp({}, 'usevrheuristic', true)", quoted(&file)),
        format!("dicomdisp(\"{}\")", file.to_string_lossy()),
    ] {
        assert_eq!(rows(&run(&mut e, &code)).len(), want, "{code}");
    }
    let dict = dicom("custom-dict.txt");
    let output = run(
        &mut e,
        &format!(
            "dicomdisp({}, 'dictionary', {})",
            quoted(&file),
            quoted(&dict)
        ),
    );
    assert_eq!(rows(&output).len(), want);
    let err = error(&format!("dicomdisp({}, 'Bogus', 1)", quoted(&file)));
    assert!(err.contains("dicomdisp: unknown option 'Bogus'"), "{err}");
    let err = error(&format!("dicomdisp({}, 'UseVRHeuristic')", quoted(&file)));
    assert!(
        err.contains("dicomdisp: options must be name/value pairs"),
        "{err}"
    );
    let err = error(&format!("x = dicomdisp({});", quoted(&file)));
    assert!(err.contains("Too many output arguments."), "{err}");
    let err = error(&format!("dicomdisp({})", quoted(&dicom("custom-dict.txt"))));
    assert!(err.contains("dicomdisp: not a DICOM Part 10 file"), "{err}");
    let err = error("dicomdisp()");
    assert!(
        err.contains("dicomdisp: Not enough input arguments."),
        "{err}"
    );
    let err = error("dicomuid(1)");
    assert!(err.contains("dicomuid: Too many input arguments."), "{err}");
}

#[test]
fn dicomfind_locations_values_vs_pydicom() {
    // Reference: pydicom 3.0 depth-first keyword walk (meta, then dataset, items in order)
    // with dicominfo's Item_n naming (b03_files.py).
    let exp = expected();
    for (case, searches) in exp["dicomfind"].as_object().unwrap() {
        let file = quoted(&dicom(&format!("{case}.dcm")));
        for (name, want) in searches.as_object().unwrap() {
            for source in [file.clone(), format!("dicominfo({file})")] {
                let mut e = Engine::default();
                run(
                    &mut e,
                    &format!(
                        "t = dicomfind({source}, '{name}'); n = height(t); w = width(t); L = t.Location; V = t.Value;"
                    ),
                );
                let want = want.as_array().unwrap();
                assert_eq!(numbers(&e, "n"), [want.len() as f64], "{case} {name}");
                assert_eq!(numbers(&e, "w"), [2.]);
                for (k, row) in want.iter().enumerate() {
                    run(&mut e, &format!("l = L{{{}}}; v = V{{{}}};", k + 1, k + 1));
                    assert_eq!(
                        text(&e, "l"),
                        row["Location"].as_str().unwrap(),
                        "{case} {name}"
                    );
                    match &row["Value"] {
                        Json::String(s) => assert_eq!(&text(&e, "v"), s, "{case} {name}"),
                        Json::Null => {
                            run(&mut e, "s = double(isstruct(v) && isfield(v, 'Item_1'));");
                            assert_eq!(numbers(&e, "s"), [1.], "{case} {name}");
                        }
                        Json::Array(values) => {
                            run(&mut e, "d = double(v(:))';");
                            let values: Vec<f64> =
                                values.iter().map(|x| x.as_f64().unwrap()).collect();
                            assert_eq!(numbers(&e, "d"), values, "{case} {name}");
                        }
                        other => panic!("unexpected {other}"),
                    }
                }
            }
        }
    }
}

#[test]
fn dicomfind_struct_input_empty_and_errors() {
    let file = quoted(&dicom("explicit_le_undefined.dcm"));
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "t = dicomfind({file}, 'NoSuchAttribute'); n = height(t); w = width(t); names = strjoin(t.Properties.VariableNames, ',');"
        ),
    );
    assert_eq!(numbers(&e, "n"), [0.]);
    assert_eq!(numbers(&e, "w"), [2.]);
    assert_eq!(text(&e, "names"), "Location,Value");
    // Nested component structs are searched too (dicominfo PN struct).
    run(
        &mut e,
        &format!(
            "t = dicomfind({file}, \"FamilyName\"); n = height(t); L = t.Location; l = L{{1}};"
        ),
    );
    assert_eq!(numbers(&e, "n"), [2.]);
    assert_eq!(
        text(&e, "l"),
        "ReferencedStudySequence.Item_1.ReferencedImageSequence.Item_1.PatientName.FamilyName"
    );
    let err = error(&format!("dicomfind({file})"));
    assert!(
        err.contains("dicomfind: expected a filename or a dicominfo struct, and an attribute name"),
        "{err}"
    );
    let err = error(&format!("dicomfind({file}, '')"));
    assert!(
        err.contains("dicomfind: attribute name must not be empty"),
        "{err}"
    );
    let err = error("dicomfind(42, 'Rows')");
    assert!(
        err.contains("dicomfind: first input must be a filename or a dicominfo struct"),
        "{err}"
    );
}
