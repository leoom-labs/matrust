//! dicomwrite indexed form, 'Dictionary' option and status output; dicomupdate
//! edge cases; dicomdict MAT rejection.
//! References: pydicom 3 (tool/refs/image/b03_dicom_p10.py ->
//! tests/fixtures/dicom/b03_p10_expected.json, b03_update_nested.dcm); palette
//! encoding per DICOM PS3.3 C.7.6.3.1.5-6. Set MATRUST_P10_KEEP=DIR to keep the
//! written files for `b03_dicom_p10.py --verify DIR` (pydicom reads them back).
use matrust::Engine;
use std::path::{Path, PathBuf};

fn expected() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/dicom/b03_p10_expected.json")).unwrap()
}
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/dicom")
        .join(name)
}
fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}
fn folder() -> (tempfile::TempDir, PathBuf, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let out = std::env::var_os("MATRUST_P10_KEEP")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.path().to_path_buf());
    std::fs::create_dir_all(&out).unwrap();
    let mut e = Engine::default();
    e.set_file_directory(&out).unwrap();
    (dir, out, e)
}
fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expr});")).unwrap();
    e.variables["zz__"].data().to_vec()
}
fn numbers(v: &serde_json::Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn literal(v: &[f64]) -> String {
    v.iter()
        .map(|x| format!("{x:?}"))
        .collect::<Vec<_>>()
        .join(" ")
}
fn truthy(e: &mut Engine, expr: &str) {
    assert_eq!(values(e, expr), [1.], "{expr}");
}

#[test]
fn dicomwrite_indexed_palette_matches_pydicom_lut() {
    let reference = expected();
    let (_dir, _out, mut e) = folder();
    for (name, class) in [("u8", "uint8"), ("u16", "uint16")] {
        let case = &reference["palette"][name];
        let (rows, cols) = (
            case["rows"].as_u64().unwrap(),
            case["cols"].as_u64().unwrap(),
        );
        e.execute(&format!(
            "X = {class}(reshape([{}], {rows}, {cols})); cmap = reshape([{}], [], 3); \
             dicomwrite(X, cmap, 'indexed_{name}.dcm'); I = dicominfo('indexed_{name}.dcm'); \
             Y = dicomread('indexed_{name}.dcm');",
            literal(&numbers(&case["x"])),
            literal(&numbers(&case["cmap"]))
        ))
        .unwrap();
        truthy(
            &mut e,
            "strcmp(I.PhotometricInterpretation, 'PALETTE COLOR')",
        );
        truthy(&mut e, "isequal(Y, X)");
        let n = case["entries"].as_u64().unwrap() as usize;
        let lut = numbers(&case["lut"]);
        for (k, colour) in ["Red", "Green", "Blue"].iter().enumerate() {
            assert_eq!(
                values(
                    &mut e,
                    &format!("I.{colour}PaletteColorLookupTableDescriptor(:)'")
                ),
                numbers(&case["descriptor"]),
                "{name} {colour}"
            );
            e.execute(&format!(
                "D = I.{colour}PaletteColorLookupTableData; if isa(D, 'uint8'), D = typecast(D(:), 'uint16'); end"
            ))
            .unwrap();
            assert_eq!(
                values(&mut e, "D(:)'"),
                lut[k * n..(k + 1) * n],
                "{name} {colour}"
            );
        }
        // pydicom apply_color_lut(X) == the written LUT indexed by X.
        let rgb = numbers(&case["rgb"]);
        e.execute(
            "L = [I.RedPaletteColorLookupTableData(:), I.GreenPaletteColorLookupTableData(:), I.BluePaletteColorLookupTableData(:)];",
        )
        .unwrap();
        e.execute("if isa(L, 'uint8'), L = reshape(typecast(L(:), 'uint16'), [], 3); end; RGB = zeros(size(X,1), size(X,2), 3); for c = 1:3, Lc = double(L(:, c)); RGB(:, :, c) = reshape(Lc(double(X(:)) + 1), size(X)); end").unwrap();
        assert_eq!(values(&mut e, "RGB(:)'"), rgb, "{name}");
    }
}

#[test]
fn dicomwrite_indexed_descriptor_65536_signed_and_errors() {
    let (_dir, out, mut e) = folder();
    // PS3.3 C.7.6.3.1.5: 2^16 entries are written as 0.
    e.execute("X = uint16([0 65535; 300 7]); cmap = repmat(linspace(0, 1, 65536)', 1, 3); dicomwrite(X, cmap, 'big.dcm'); I = dicominfo('big.dcm'); Y = dicomread('big.dcm');").unwrap();
    assert_eq!(
        values(&mut e, "I.RedPaletteColorLookupTableDescriptor(:)'"),
        [0., 0., 16.]
    );
    truthy(&mut e, "isequal(Y, X)");
    // Signed indices and RLE stay lossless; metadata keeps the palette module.
    e.execute("dicomwrite(int16([0 1; 2 1]), [0 0 0; 1 0 0; 0 1 0], 'signed.dcm', 'CompressionMode', 'RLE'); J = dicominfo('signed.dcm'); Z = dicomread('signed.dcm');").unwrap();
    truthy(&mut e, "isequal(Z, int16([0 1; 2 1]))");
    truthy(
        &mut e,
        "strcmp(J.PhotometricInterpretation, 'PALETTE COLOR')",
    );
    assert_eq!(
        values(&mut e, "J.GreenPaletteColorLookupTableDescriptor(:)'"),
        [3., 0., 16.]
    );
    let before = std::fs::read_dir(&out).unwrap().count();
    for (code, needle) in [
        (
            "dicomwrite(uint8([0 3]), [0 0 0; 1 1 1], 'bad.dcm')",
            "zero-based rows",
        ),
        (
            "dicomwrite(int8([-1 0]), [0 0 0; 1 1 1], 'bad.dcm')",
            "zero-based rows",
        ),
        (
            "dicomwrite(uint8([0 1]), [0 0 2; 1 1 1], 'bad.dcm')",
            "c-by-3",
        ),
        ("dicomwrite(uint8([0 1]), [0 0; 1 1], 'bad.dcm')", "c-by-3"),
        (
            "dicomwrite(uint8(zeros(2,2,3)), [0 0 0; 1 1 1], 'bad.dcm')",
            "truecolor",
        ),
        (
            "dicomwrite(uint8([0 1]), [0 0 0; 1 1 1], 'bad.dcm', 'CompressionMode', 'JPEG lossy')",
            if cfg!(feature = "plot-export") {
                "RLE Lossless"
            } else {
                "encoding requires the plot-export feature"
            },
        ),
        (
            "dicomwrite(uint8([0 1]), [0 0 0; 1 1 1], 'bad.dcm', 'ObjectType', 'CT Image Storage')",
            "MONOCHROME",
        ),
        (
            "dicomwrite([0 1], [0 0 0; 1 1 1], 'bad.dcm')",
            "class double",
        ),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(needle), "{code}: {err}");
    }
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), before);
}

#[test]
fn dicomwrite_dictionary_option_names_standard_and_private_tags() {
    let (_dir, _out, mut e) = folder();
    let dict = quoted(&fixture("b03_write_dict.txt"));
    // Create mode: the option dictionary's names map to standard tags.
    e.execute(&format!(
        "dicomwrite(uint8([1 2; 3 4]), 'dictionary_create.dcm', struct('PatientsName', 'Doe^Jane', 'PatientIdentifier', 'ID7'), 'Dictionary', '{dict}'); \
         I = dicominfo('dictionary_create.dcm');"
    ))
    .unwrap();
    truthy(
        &mut e,
        "strcmp(I.PatientName.FamilyName, 'Doe') && strcmp(I.PatientName.GivenName, 'Jane')",
    );
    truthy(&mut e, "strcmp(I.PatientID, 'ID7')");
    // Copy mode with WritePrivate: private names and VRs from the dictionary.
    e.execute(&format!(
        "S = struct('SOPClassUID', '1.2.840.10008.5.1.4.1.1.7', 'SOPInstanceUID', '2.25.77', 'PatientsName', 'Roe^Rick', 'PrivateCreatorP10', 'P10CREATOR', 'PrivateCount', uint16(9)); \
         dicomwrite(uint8([1 2; 3 4]), 'dictionary_copy.dcm', S, 'CreateMode', 'copy', 'WritePrivate', true, 'Dictionary', '{dict}'); \
         J = dicominfo('dictionary_copy.dcm', 'Dictionary', '{dict}');"
    ))
    .unwrap();
    truthy(
        &mut e,
        "strcmp(J.PrivateCreatorP10, 'P10CREATOR') && isequal(double(J.PrivateCount), 9)",
    );
    truthy(&mut e, "strcmp(J.PatientsName.FamilyName, 'Roe')");
    // Without the option the factory dictionary does not know these names, and
    // the session dictionary stays factory.
    let err = e
        .execute("dicomwrite(uint8(1), 'x.dcm', struct('PatientsName', 'A'));")
        .unwrap_err();
    assert!(err.contains("PatientsName"), "{err}");
    e.execute("d = dicomdict('get');").unwrap();
    truthy(&mut e, "~contains(d, 'b03_write_dict')");
    // A MAT dictionary is refused with the supported format named.
    let mat = _out.join("dictionary.mat");
    std::fs::write(&mat, b"MATLAB 5.0 MAT-file").unwrap();
    let err = e
        .execute(&format!(
            "dicomwrite(uint8(1), 'y.dcm', 'Dictionary', '{}');",
            quoted(&mat)
        ))
        .unwrap_err();
    assert!(
        err.contains("MAT") && err.contains("text dictionary"),
        "{err}"
    );
}

#[test]
fn dicomwrite_status_output_fields() {
    let (_dir, _out, mut e) = folder();
    // No metadata: status is [].
    e.execute("s0 = dicomwrite(uint8([1 2]), 'plain.dcm');")
        .unwrap();
    truthy(&mut e, "isempty(s0) && isnumeric(s0)");
    e.execute(
        "s = dicomwrite(uint8([1 2]), 'meta.dcm', struct('PatientID', 'x', 'PatientSex', 'Q'));",
    )
    .unwrap();
    truthy(
        &mut e,
        "isstruct(s) && isequal(fieldnames(s), {'BadAttribute'; 'MissingCondition'; 'MissingData'; 'SuspectAttribute'})",
    );
    truthy(
        &mut e,
        "iscell(s.BadAttribute) && isempty(s.BadAttribute) && iscell(s.MissingCondition) && isempty(s.MissingCondition)",
    );
    // Secondary Capture Type 2 attributes without data (PS3.3 C.7.1.1, C.7.2.1, ...).
    truthy(
        &mut e,
        "iscellstr(s.MissingData) && any(strcmp(s.MissingData, 'PatientName')) && any(strcmp(s.MissingData, 'StudyDate')) && ~any(strcmp(s.MissingData, 'PatientID'))",
    );
    truthy(
        &mut e,
        "iscell(s.SuspectAttribute) && isempty(s.SuspectAttribute)",
    );
    // PatientSex enumerated values are M, F, O (PS3.3 C.7.1.1); the CT IOD
    // admits PatientSex (Secondary Capture create mode drops it).
    e.execute("t = dicomwrite(int16([1 2]), 'ct.dcm', struct('PatientID', 'x', 'PatientSex', 'Q'), 'ObjectType', 'CT Image Storage');")
        .unwrap();
    truthy(
        &mut e,
        "isequal(t.SuspectAttribute, {'PatientSex'}) && ~any(strcmp(t.MissingData, 'PatientSex')) && any(strcmp(t.MissingData, 'KVP'))",
    );
    // Copy mode verifies nothing.
    e.execute("I = dicominfo('meta.dcm'); c = dicomwrite(uint8([1 2]), 'copy.dcm', I, 'CreateMode', 'copy');")
        .unwrap();
    truthy(
        &mut e,
        "isstruct(c) && isempty(c.MissingData) && isempty(c.SuspectAttribute)",
    );
    let err = e
        .execute("[a, b] = dicomwrite(uint8([1 2]), 'two.dcm');")
        .unwrap_err();
    assert!(err.contains("output"), "{err}");
}

#[test]
fn dicomupdate_edge_cases_match_pydicom() {
    let reference = expected();
    let update = &reference["update"];
    let file = quoted(&fixture("b03_update_nested.dcm"));
    let mut e = Engine::default();
    e.execute(&format!("info = dicominfo('{file}');")).unwrap();
    let check = |e: &mut Engine, var: &str, want: &serde_json::Value| {
        e.execute(&format!(
            "r = {var}.StructureSetROISequence; n = [r.Item_1.ROINumber r.Item_2.ROINumber r.Item_3.ROINumber]; \
             f = {var}.ReferencedFrameOfReferenceSequence.Item_1.RTReferencedStudySequence.Item_1.ReferencedSOPInstanceUID;"
        ))
        .unwrap();
        assert_eq!(values(e, "n"), numbers(&want["ROINumber"]), "{var}");
        for (k, name) in want["ROIName"].as_array().unwrap().iter().enumerate() {
            let item = k + 1;
            truthy(
                e,
                &format!(
                    "strcmp(r.Item_{item}.ROIName, '{}')",
                    name.as_str().unwrap()
                ),
            );
        }
        truthy(
            e,
            &format!(
                "strcmp({var}.PatientID, '{}')",
                want["PatientID"].as_str().unwrap()
            ),
        );
        truthy(
            e,
            &format!("strcmp(f, '{}')", want["NestedUID"].as_str().unwrap()),
        );
        assert_eq!(
            values(
                e,
                &format!("{var}.ROIContourSequence.Item_1.ReferencedROINumber")
            ),
            [want["ReferencedROINumber"].as_f64().unwrap()]
        );
        match want["PatientWeight"].as_f64() {
            Some(w) => assert_eq!(values(e, &format!("{var}.PatientWeight")), [w]),
            None => truthy(e, &format!("~isfield({var}, 'PatientWeight')")),
        }
        match want["ROIDescription3"].as_str() {
            Some(t) => truthy(e, &format!("strcmp(r.Item_3.ROIDescription, '{t}')")),
            None => truthy(e, "~isfield(r.Item_3, 'ROIDescription')"),
        }
    };
    check(&mut e, "info", &update["original"]);
    e.execute("a = dicomupdate(info, 'ROINumber', 7);").unwrap();
    check(&mut e, "a", &update["named_all"]);
    e.execute("b = dicomupdate(info, 'PatientWeight', 70.5);")
        .unwrap();
    check(&mut e, "b", &update["named_absent"]);
    let rows = update["table"].as_array().unwrap();
    let column = |i: usize| {
        rows.iter()
            .map(|r| format!("'{}'", r[i].as_str().unwrap()))
            .collect::<Vec<_>>()
            .join("; ")
    };
    e.execute(&format!(
        "t = table({{{}}}, {{{}}}, 'VariableNames', {{'Location', 'Value'}}); c = dicomupdate(info, t); \
         ts = table(string({{{}}}), {{{}}}, 'VariableNames', {{'Location', 'Value'}}); d = dicomupdate(info, ts);",
        column(0),
        column(1),
        column(0),
        column(1)
    ))
    .unwrap();
    check(&mut e, "c", &update["table_rows"]);
    check(&mut e, "d", &update["table_rows"]);
    // dicomfind locations round-trip into the table form.
    e.execute("t2 = dicomfind(info, 'ROIName'); t2.Value{3} = 'Z'; g = dicomupdate(info, t2);")
        .unwrap();
    truthy(
        &mut e,
        "strcmp(g.StructureSetROISequence.Item_3.ROIName, 'Z') && strcmp(g.StructureSetROISequence.Item_1.ROIName, 'A')",
    );
    for (code, needle) in [
        (
            "x = dicomupdate(info, 'NotADicomKeyword', 1);",
            "not a DICOM attribute",
        ),
        (
            "x = dicomupdate(info, table({'StructureSetROISequence.Item_9.ROIName'}, {'Q'}, 'VariableNames', {'Location', 'Value'}));",
            "does not exist",
        ),
        (
            "x = dicomupdate(info, table({'StructureSetROISequence.Item_1.NotAKeyword'}, {'Q'}, 'VariableNames', {'Location', 'Value'}));",
            "does not exist",
        ),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(needle), "{code}: {err}");
    }
}
