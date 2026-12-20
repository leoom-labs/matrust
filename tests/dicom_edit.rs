//! dicomupdate metadata reference: pydicom 3.0, tool/refs/image/b03_dicom_edit.py.
use matrust::Engine;

#[test]
fn pydicom_update_top_level_and_nested() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/dicom/b03_dicom_update.json")).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/dicom/explicit_le.dcm");
    let mut e = Engine::default();
    e.execute(&format!("i=dicominfo('{}'); j=dicomupdate(i,'PatientID','UPDATED-ID'); a=i.PatientID; b=j.PatientID;", path.display().to_string().replace('\'', "''"))).unwrap();
    for (name, key) in [("a", "original"), ("b", "updated")] {
        let matrust::Array::Character(v) = e.array(name).unwrap() else {
            panic!("expected text")
        };
        assert_eq!(
            v.to_utf8(&std::sync::atomic::AtomicBool::new(false))
                .unwrap(),
            expected[key].as_str().unwrap()
        );
    }
    e.execute("i=struct('PatientID','one','Seq',struct('Item_1',struct('PatientID','two'),'Item_2',struct('PatientID','three'))); j=dicomupdate(i,'PatientID','new'); a=strcmp(j.Seq.Item_1.PatientID,'new'); b=strcmp(j.Seq.Item_2.PatientID,'new'); t=table({'Seq.Item_2.PatientID'}, {'only'}, 'VariableNames', {'Location','Value'}); k=dicomupdate(i,t); c=strcmp(k.Seq.Item_2.PatientID,'only'); d=strcmp(k.Seq.Item_1.PatientID,'two');").unwrap();
    for name in ["a", "b", "c", "d"] {
        assert_eq!(
            e.array(name)
                .unwrap()
                .scalar(0, 0)
                .unwrap()
                .into_real()
                .unwrap(),
            1.
        );
    }
}

#[test]
fn update_validation_errors() {
    let mut e = Engine::default();
    for (code, expected) in [
        ("x=dicomupdate(1,'PatientID',1);", "scalar struct"),
        ("x=dicomupdate(struct(),2,1);", "attribute"),
        ("x=dicomupdate(struct(),1);", "attributeInfo"),
    ] {
        let error = e.execute(code).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}
fn dicom_fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/dicom")
        .join(name)
}
fn quoted(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Small explicit-VR fixture reader, independent of the production parser.
// Values are compared to pydicom's stored readback bytes, not reconstructed by
// calling an external program at test time.
fn raw_fields(bytes: &[u8]) -> Vec<serde_json::Value> {
    fn u16_at(b: &[u8], p: usize, little: bool) -> u16 {
        if little {
            u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
        } else {
            u16::from_be_bytes(b[p..p + 2].try_into().unwrap())
        }
    }
    fn u32_at(b: &[u8], p: usize, little: bool) -> u32 {
        if little {
            u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
        } else {
            u32::from_be_bytes(b[p..p + 4].try_into().unwrap())
        }
    }
    fn header(b: &[u8], p: &mut usize, little: bool) -> (u32, String, u32) {
        let tag = ((u16_at(b, *p, little) as u32) << 16) | u16_at(b, *p + 2, little) as u32;
        if tag >> 16 == 0xFFFE {
            let length = u32_at(b, *p + 4, little);
            *p += 8;
            return (tag, "UN".into(), length);
        }
        let vr = std::str::from_utf8(&b[*p + 4..*p + 6]).unwrap().to_owned();
        let long = matches!(
            vr.as_str(),
            "OB" | "OD"
                | "OF"
                | "OL"
                | "OV"
                | "OW"
                | "SQ"
                | "SV"
                | "UC"
                | "UN"
                | "UR"
                | "UT"
                | "UV"
        );
        let n = if long {
            u32_at(b, *p + 8, little)
        } else {
            u16_at(b, *p + 6, little) as u32
        };
        *p += if long { 12 } else { 8 };
        (tag, vr, n)
    }
    fn walk(
        b: &[u8],
        p: &mut usize,
        end: usize,
        little: bool,
        path: Vec<String>,
        out: &mut Vec<serde_json::Value>,
    ) {
        while *p < end {
            let (tag, vr, length) = header(b, p, little);
            if tag == 0xFFFE_E00D {
                assert_eq!(length, 0);
                return;
            }
            let mut here = path.clone();
            here.push(format!("{tag:08X}"));
            if vr == "SQ" {
                let n = out.len();
                out.push(serde_json::json!({"path":here,"vr":vr,"items":0}));
                let seq_end = if length == u32::MAX {
                    end
                } else {
                    *p + length as usize
                };
                let mut count = 0;
                while *p < seq_end {
                    let (item, _, size) = header(b, p, little);
                    if item == 0xFFFE_E0DD {
                        assert_eq!(length, u32::MAX);
                        assert_eq!(size, 0);
                        break;
                    }
                    assert_eq!(item, 0xFFFE_E000);
                    count += 1;
                    let mut item_path = here.clone();
                    item_path.push(format!("Item_{count}"));
                    let item_end = if size == u32::MAX {
                        seq_end
                    } else {
                        *p + size as usize
                    };
                    walk(b, p, item_end, little, item_path, out);
                    if size != u32::MAX {
                        assert_eq!(*p, item_end);
                    }
                }
                out[n]["items"] = count.into();
            } else if length == u32::MAX {
                assert_eq!(tag, 0x7FE0_0010);
                let start = *p;
                let stop = loop {
                    let fragment = *p;
                    let (tag, _, size) = header(b, p, little);
                    if tag == 0xFFFE_E0DD {
                        assert_eq!(size, 0);
                        break fragment;
                    }
                    assert_eq!(tag, 0xFFFE_E000);
                    *p += size as usize;
                };
                out.push(serde_json::json!({"path":here,"vr":vr,"hex":hex(&b[start..stop])}));
            } else {
                let end = *p + length as usize;
                out.push(serde_json::json!({"path":here,"vr":vr,"hex":hex(&b[*p..end])}));
                *p = end;
            }
        }
    }
    assert_eq!(&bytes[128..132], b"DICM");
    let end = 144 + u32::from_le_bytes(bytes[140..144].try_into().unwrap()) as usize;
    let mut p = 132;
    let mut transfer = String::new();
    while p < end {
        let (tag, _, length) = header(bytes, &mut p, true);
        if tag == 0x0002_0010 {
            transfer = String::from_utf8(bytes[p..p + length as usize].to_vec()).unwrap();
        }
        p += length as usize;
    }
    assert!(
        !transfer.starts_with("1.2.840.10008.1.2\0"),
        "output uses explicit VR"
    );
    let little = transfer.trim_end_matches('\0') != "1.2.840.10008.1.2.2";
    let mut fields = Vec::new();
    walk(bytes, &mut p, bytes.len(), little, Vec::new(), &mut fields);
    assert_eq!(p, bytes.len());
    fields
}

#[test]
fn pydicom_basic_profile_default_keep_update_and_private() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/dicom/b03_anon_expected.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for case in expected["cases"].as_array().unwrap() {
        let source = dicom_fixture(&format!("b03_anon_{}.dcm", case["source"]));
        let output = dir.path().join("anonymous.dcm");
        let options = match case["case"].as_str().unwrap() {
            "default" => "",
            "keep" => ", 'keep', [\"PatientAge\",\"PatientSex\",\"StudyDescription\"]",
            "update" => {
                ", 'update', struct('PatientID','REPLACED','StudyInstanceUID','2.25.9999','PatientAge','050Y')"
            }
            "private" => ", 'WritePrivate', true",
            other => panic!("unknown case {other}"),
        };
        let mut e = Engine::default();
        e.execute(&format!(
            "dicomanon('{}','{}'{});",
            quoted(&source),
            quoted(&output),
            options
        ))
        .unwrap();
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(&bytes[..128], &[0; 128]);
        assert!(
            !bytes
                .windows(b"HOSPITAL_AE".len())
                .any(|v| v == b"HOSPITAL_AE")
        );
        let actual = raw_fields(&bytes);
        let fields = case["fields"].as_array().unwrap();
        assert_eq!(actual.len(), fields.len(), "case {case}");
        let mut uid_values = std::collections::BTreeMap::new();
        let mut reverse = std::collections::BTreeMap::new();
        for (actual, expected) in actual.iter().zip(fields) {
            assert_eq!(actual["path"], expected["path"], "{actual} vs {expected}");
            assert_eq!(actual["vr"], expected["vr"], "{actual} vs {expected}");
            if let Some(id) = expected["uid"].as_str() {
                let value = actual["hex"].as_str().unwrap();
                if let Some(old) = uid_values.insert(id, value) {
                    assert_eq!(old, value, "same original UID must map consistently");
                }
                if let Some(old) = reverse.insert(value, id) {
                    assert_eq!(old, id, "distinct UIDs must remain distinct");
                }
                assert!(value.starts_with("322e32352e"), "UUID-derived 2.25 UID");
            } else {
                assert_eq!(
                    actual, expected,
                    "case {} source {}",
                    case["case"], case["source"]
                );
            }
        }
        e.execute(&format!("i=dicominfo('{}'); x=dicomread('{}'); a=strcmp(i.PatientIdentityRemoved,'YES'); b=strcmp(i.MediaStorageSOPInstanceUID,i.SOPInstanceUID);",quoted(&output),quoted(&output))).unwrap();
        for name in ["a", "b"] {
            assert_eq!(
                e.array(name)
                    .unwrap()
                    .scalar(0, 0)
                    .unwrap()
                    .into_real()
                    .unwrap(),
                1.
            );
        }
    }
}

#[test]
fn pydicom_nested_update_replaces_subtree_and_uid_overrides_stay_consistent() {
    let source = dicom_fixture("b03_anon_1.dcm");
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("anonymous.dcm");
    let mut e = Engine::default();
    e.execute(&format!("u=struct('ReferencedImageSequence',struct('Item_1',struct('ReferencedSOPInstanceUID','2.25.8888')),'SOPInstanceUID','2.25.7777'); dicomanon('{}','{}','keep',{{'PatientSex'}},'update',u); i=dicominfo('{}'); a=strcmp(i.SOPInstanceUID,'2.25.7777'); b=strcmp(i.ReferencedImageSequence.Item_1.ReferencedSOPInstanceUID,'2.25.8888'); c=~isfield(i.ReferencedImageSequence.Item_1,'PatientID'); d=~isfield(i.ReferencedImageSequence.Item_1,'ReferencedSOPClassUID'); f=strcmp(i.SharedFunctionalGroupsSequence.Item_1.ReferencedImageSequence.Item_1.ReferencedSOPInstanceUID,i.SOPInstanceUID);",quoted(&source),quoted(&output),quoted(&output))).unwrap();
    for name in ["a", "b", "c", "d", "f"] {
        assert_eq!(
            e.array(name)
                .unwrap()
                .scalar(0, 0)
                .unwrap()
                .into_real()
                .unwrap(),
            1.
        );
    }
    let first = std::fs::read(&output).unwrap();
    e.execute(&format!(
        "dicomanon('{}','{}');",
        quoted(&source),
        quoted(&output)
    ))
    .unwrap();
    assert_ne!(first, std::fs::read(&output).unwrap());
    // Input == output is safe: the source handle is closed before publication.
    e.execute(&format!(
        "dicomanon('{}','{}');",
        quoted(&output),
        quoted(&output)
    ))
    .unwrap();
}

#[test]
fn pydicom_compressed_and_deflated_pixel_bytes_are_preserved() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/dicom/b03_anon_pixels.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for fixture in expected.as_array().unwrap() {
        let source = dicom_fixture(fixture["file"].as_str().unwrap());
        let output = dir.path().join("anonymous.dcm");
        let mut e = Engine::default();
        e.execute(&format!(
            "dicomanon('{}','{}','UseVRHeuristic',false);",
            quoted(&source),
            quoted(&output)
        ))
        .unwrap();
        let fields = raw_fields(&std::fs::read(output).unwrap());
        let pixels = fields
            .iter()
            .find(|f| f["path"] == serde_json::json!(["7FE00010"]))
            .unwrap();
        assert_eq!(pixels["hex"], fixture["hex"], "{fixture}");
    }
}

#[test]
fn vr_heuristic_dictionary_and_error_atomicity() {
    let dir = tempfile::tempdir().unwrap();
    let source = dicom_fixture("b03_anon_1.dcm");
    let mixed = dir.path().join("mixed.dcm");
    let output = dir.path().join("anonymous.dcm");
    let mut bytes = std::fs::read(&source).unwrap();
    let patient_id = bytes
        .windows(6)
        .position(|b| b == [0x10, 0, 0x20, 0, b'L', b'O'])
        .unwrap();
    let n = u16::from_le_bytes(bytes[patient_id + 6..patient_id + 8].try_into().unwrap()) as u32;
    bytes[patient_id + 4..patient_id + 8].copy_from_slice(&n.to_le_bytes());
    std::fs::write(&mixed, bytes).unwrap();
    let mut e = Engine::default();
    let err = e
        .execute(&format!(
            "dicomanon('{}','{}','UseVRHeuristic',false);",
            quoted(&mixed),
            quoted(&output)
        ))
        .unwrap_err();
    assert!(err.contains("VR"), "{err}");
    assert!(!output.exists());
    e.execute(&format!(
        "lastwarn(''); dicomanon('{}','{}'); [msg,id]=lastwarn;",
        quoted(&mixed),
        quoted(&output)
    ))
    .unwrap();
    let matrust::Array::Character(id) = e.array("id").unwrap() else {
        panic!()
    };
    assert_eq!(
        id.to_utf8(&std::sync::atomic::AtomicBool::new(false))
            .unwrap(),
        "dicomanon:VRHeuristic"
    );
    let dictionary = dir.path().join("dict.txt");
    std::fs::write(
        &dictionary,
        "(0011,0010) LO PrivateCreator 1\n(0011,1010) LO PrivateSecret 1\n",
    )
    .unwrap();
    e.execute(&format!("dicomanon('{}','{}','Dictionary','{}','WritePrivate',true,'keep',{{'PrivateSecret'}}); i=dicominfo('{}','Dictionary','{}'); a=strcmp(i.PrivateSecret,'SECRET PRIVATE');",quoted(&dicom_fixture("b03_anon_2.dcm")),quoted(&output),quoted(&dictionary),quoted(&output),quoted(&dictionary))).unwrap();
    assert_eq!(
        e.array("a")
            .unwrap()
            .scalar(0, 0)
            .unwrap()
            .into_real()
            .unwrap(),
        1.
    );
    let custom_bytes = std::fs::read(&output).unwrap();
    assert!(
        !custom_bytes
            .windows(b"NESTED-ID".len())
            .any(|b| b == b"NESTED-ID")
    );
    assert!(
        !custom_bytes
            .windows(b"DEEP-ID".len())
            .any(|b| b == b"DEEP-ID")
    );
    for (option, expected) in [
        (",'keep','PatientSex'", "keep"),
        (",'keep',{'NoSuchDICOMAttribute'}", "unknown DICOM"),
        (",'update',1", "scalar struct"),
        (",'WritePrivate',2", "logical scalar"),
        (",'UseVRHeuristic',[1 0]", "logical scalar"),
        (",'BadOption',1", "unsupported option"),
        (",'WritePrivate',true,'WritePrivate',false", "duplicate"),
        (",'update',struct('PixelData',uint8(1))", "pixel"),
        (",'update',struct('Rows',3)", "pixel"),
        (",'update',struct('StudyInstanceUID','invalid')", "UID"),
        (",'Dictionary','missing-dictionary.txt'", "Dictionary"),
    ] {
        std::fs::write(&output, b"unchanged").unwrap();
        let err = e
            .execute(&format!(
                "dicomanon('{}','{}'{});",
                quoted(&source),
                quoted(&output),
                option
            ))
            .unwrap_err();
        assert!(err.contains(expected), "{option}: {err}");
        assert_eq!(std::fs::read(&output).unwrap(), b"unchanged");
    }
    e.execute(&format!(
        "dicomanon('{}','{}','keep',\"PatientSex\");",
        quoted(&source),
        quoted(&output)
    ))
    .unwrap();
    assert!(
        e.execute(&format!(
            "x=dicomanon('{}','{}');",
            quoted(&source),
            quoted(&output)
        ))
        .is_err()
    );
    let limits = matrust::engine::Limits {
        memory_bytes: 1024 * 1024,
        ..Default::default()
    };
    let mut limited = Engine::with_limits(limits);
    assert!(
        limited
            .execute(&format!(
                "dicomanon('{}','{}');",
                quoted(&source),
                quoted(&output)
            ))
            .unwrap_err()
            .contains("budget")
    );
    let cancellation = e.cancellation();
    cancellation.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        e.execute(&format!(
            "dicomanon('{}','{}');",
            quoted(&source),
            quoted(&output)
        ))
        .is_err()
    );
    cancellation.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        3,
        "no temporary outputs remain"
    );
}
