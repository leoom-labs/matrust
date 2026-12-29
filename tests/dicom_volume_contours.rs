//! Correctness and validation tests for B03 `dicomreadVolume` and `dicomContours`.
//! Expected values generated from pydicom 3.0.2 + NumPy 2.5.4 via
//! `tool/refs/image/b03_dicom_volume.py` and stored in
//! `tests/fixtures/dicom/b03_volume_contours_ref.json`.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::path::PathBuf;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("dicom")
}

fn load_ref() -> Json {
    let text = std::fs::read_to_string(fixture_dir().join("b03_volume_contours_ref.json"))
        .expect("read b03_volume_contours_ref.json");
    serde_json::from_str(&text).expect("parse b03_volume_contours_ref.json")
}

fn matlab_str(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

fn get_f64_vec(e: &Engine, name: &str) -> Vec<f64> {
    match e.array(name).expect(name) {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Typed(t) => t.to_f64_vec().unwrap(),
        other => panic!("{name} is not numeric: {}", other.class()),
    }
}

fn assert_close_slice(actual: &[f64], expected: &[f64], tol: f64, label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: length mismatch");
    for (i, (&a, &b)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{label}[{i}]: actual={a}, expected={b}, tol={tol}"
        );
    }
}

#[test]
fn axial_shuffled_volume_and_spatial_vs_pydicom() {
    // Reference: pydicom 3.0.2 + NumPy 2.5.4 (vol_axial in b03_volume_contours_ref.json).
    let ref_json = load_ref();
    let expected = &ref_json["vol_axial"];
    let dir = fixture_dir().join("vol_axial");

    let mut e = Engine::default();
    let folder = matlab_str(&dir);
    e.execute(&format!(
        "[V, spatial, dim] = dicomreadVolume('{folder}');\n\
         sz = size(V);\n\
         cls = class(V);\n\
         Vflat = double(V(:));\n\
         pos = spatial.PatientPositions;\n\
         sp = spatial.PixelSpacings;\n\
         ori = spatial.PatientOrientations(:);\n"
    ))
    .unwrap();

    let exp_size: Vec<f64> = expected["size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(get_f64_vec(&e, "sz"), exp_size);
    assert!(e.execute("double(strcmp(cls, 'int16'))").unwrap().output[0].contains('1'));
    assert_eq!(
        get_f64_vec(&e, "dim"),
        vec![expected["dim"].as_f64().unwrap()]
    );

    let exp_vol: Vec<f64> = expected["volume_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(get_f64_vec(&e, "Vflat"), exp_vol);

    let exp_pos_rows = expected["patient_positions"].as_array().unwrap();
    let mut exp_pos_col = Vec::new();
    for col in 0..3 {
        for row in exp_pos_rows {
            exp_pos_col.push(row[col].as_f64().unwrap());
        }
    }
    assert_close_slice(
        &get_f64_vec(&e, "pos"),
        &exp_pos_col,
        1e-6,
        "PatientPositions",
    );

    let exp_sp_rows = expected["pixel_spacings"].as_array().unwrap();
    let mut exp_sp_col = Vec::new();
    for col in 0..2 {
        for row in exp_sp_rows {
            exp_sp_col.push(row[col].as_f64().unwrap());
        }
    }
    assert_close_slice(&get_f64_vec(&e, "sp"), &exp_sp_col, 1e-6, "PixelSpacings");

    let exp_ori: Vec<f64> = expected["patient_orientations_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_close_slice(
        &get_f64_vec(&e, "ori"),
        &exp_ori,
        1e-6,
        "PatientOrientations",
    );

    // Also verify shuffled cell-array file list gives the exact same sorted volume.
    let files: Vec<String> = [
        "slice_e.dcm",
        "slice_b.dcm",
        "slice_d.dcm",
        "slice_a.dcm",
        "slice_c.dcm",
    ]
    .iter()
    .map(|f| format!("'{}'", matlab_str(&dir.join(f))))
    .collect();
    e.execute(&format!(
        "Vcell = dicomreadVolume({{{}}});\n\
         same_cell = isequal(V, Vcell);\n",
        files.join(", ")
    ))
    .unwrap();
    assert!(e.execute("double(same_cell)").unwrap().output[0].contains('1'));
}

#[test]
fn tilted_orientation_ordering_vs_pydicom() {
    // Reference: pydicom 3.0.2 + NumPy 2.5.4 (vol_tilted, rotated 60 deg around X -> dim=2).
    let ref_json = load_ref();
    let expected = &ref_json["vol_tilted"];
    let dir = fixture_dir().join("vol_tilted");

    let mut e = Engine::default();
    e.execute(&format!(
        "[V, spatial, dim] = dicomreadVolume('{}');\n\
         sz = size(V);\n\
         Vflat = double(V(:));\n\
         ori = spatial.PatientOrientations(:);\n",
        matlab_str(&dir)
    ))
    .unwrap();

    let exp_size: Vec<f64> = expected["size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(get_f64_vec(&e, "sz"), exp_size);
    assert_eq!(get_f64_vec(&e, "dim"), vec![2.0]);

    let exp_vol: Vec<f64> = expected["volume_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(get_f64_vec(&e, "Vflat"), exp_vol);

    let exp_ori: Vec<f64> = expected["patient_orientations_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_close_slice(
        &get_f64_vec(&e, "ori"),
        &exp_ori,
        1e-5,
        "Tilted Orientations",
    );
}

#[test]
fn make_isotropic_resampling_and_spatial() {
    // Reference: DICOM PS3.3 Image Plane geometry (0.5 mm in-plane, 2.0 mm slice spacing,
    // 5 slices spanning 8.0 mm -> 17 isotropic slices at 0.5 mm).
    let dir = fixture_dir().join("vol_axial");
    let mut e = Engine::default();
    e.execute(&format!(
        "[V, ~, ~] = dicomreadVolume('{f}');\n\
         [Viso, spIso, dimIso] = dicomreadVolume('{f}', 'MakeIsotropic', true);\n\
         szIso = size(Viso);\n\
         firstMatch = isequal(V(:,:,:,1), Viso(:,:,:,1));\n\
         lastMatch = isequal(V(:,:,:,5), Viso(:,:,:,17));\n\
         spVals = spIso.PixelSpacings;\n\
         zFirst = spIso.PatientPositions(1, 3);\n\
         zLast = spIso.PatientPositions(17, 3);\n",
        f = matlab_str(&dir)
    ))
    .unwrap();

    assert_eq!(get_f64_vec(&e, "szIso"), vec![12.0, 10.0, 1.0, 17.0]);
    assert_eq!(get_f64_vec(&e, "dimIso"), vec![3.0]);
    assert!(e.execute("double(firstMatch)").unwrap().output[0].contains('1'));
    assert!(e.execute("double(lastMatch)").unwrap().output[0].contains('1'));
    let sp_vals = get_f64_vec(&e, "spVals");
    assert_eq!(sp_vals.len(), 34);
    assert!(sp_vals.iter().all(|&v| (v - 0.5).abs() < 1e-9));
    assert_close_slice(&get_f64_vec(&e, "zFirst"), &[-4.0], 1e-6, "zFirst");
    assert_close_slice(&get_f64_vec(&e, "zLast"), &[4.0], 1e-6, "zLast");
}

#[test]
fn make_isotropic_uses_projected_distances_for_tilted_slices() {
    // Skip t_2 and supply the remaining pydicom fixtures in reverse order.
    // The normal points toward decreasing patient Y. NumPy reference:
    // np.interp(np.arange(10), [0, 3, 9], [1, 501, 1501]).round()
    let dir = matlab_str(&fixture_dir().join("vol_tilted"));
    let mut e = Engine::default();
    e.execute(&format!(
        "files = {{'{dir}/t_3.dcm', '{dir}/t_1.dcm', '{dir}/t_0.dcm'}};
         [V, s, d] = dicomreadVolume(files, 'MakeIsotropic', true);
         vals = double(V(1,1,1,:));
         pos = s.PatientPositions;"
    ))
    .unwrap();
    assert_eq!(get_f64_vec(&e, "d"), [2.0]);
    assert_eq!(
        get_f64_vec(&e, "vals"),
        [1., 168., 334., 501., 668., 834., 1001., 1168., 1334., 1501.]
    );
    let pos = get_f64_vec(&e, "pos");
    for i in 0..10 {
        let t = i as f64;
        assert!((pos[10 + i] - (10.0 - t * 3.0_f64.sqrt() / 2.0)).abs() < 1e-6);
        assert!((pos[20 + i] - (-3.0 + t / 2.0)).abs() < 1e-6);
    }
}

#[test]
fn make_isotropic_interpolates_across_uneven_gaps_and_columns() {
    // The 1 mm and 3 mm gaps from check_medical_gaps.py, with a 2 mm column
    // spacing. The linear field 100*z + 10*x + y is exact on the 1 mm grid.
    let tmp = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(tmp.path()).unwrap();
    for z in [0, 1, 4] {
        e.execute(&format!(
            "M = struct('PixelSpacing', [1 2], 'ImagePositionPatient', [0 0 {z}], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '2.25.12346');
             dicomwrite(uint16({z} * 100 + [0 20; 1 21]), 's{z}.dcm', M, 'ObjectType', 'CT Image Storage');"
        ))
        .unwrap();
    }
    e.execute(
        "[V, s] = dicomreadVolume({'s0.dcm','s1.dcm','s4.dcm'}, 'MakeIsotropic', true);
         sz = size(V);
         vals = double(V(:));
         zpos = s.PatientPositions(:,3);",
    )
    .unwrap();
    assert_eq!(get_f64_vec(&e, "sz"), [2., 3., 1., 5.]);
    let expected: Vec<_> = (0..5)
        .flat_map(|z| [0, 1, 10, 11, 20, 21].map(|v| (100 * z + v) as f64))
        .collect();
    assert_eq!(get_f64_vec(&e, "vals"), expected);
    assert_close_slice(
        &get_f64_vec(&e, "zpos"),
        &[0., 1., 2., 3., 4.],
        1e-12,
        "zpos",
    );
}

#[test]
fn make_isotropic_regularizes_uneven_slices_even_when_median_matches_target() {
    // DICOM PS3.3 C.7.6.2, axial planes with one shifted origin.
    // np.interp(np.arange(end+1), [0, .5, 1.5, end], [0, 60, 120, 300])
    let tmp = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(tmp.path()).unwrap();
    for (file, x, z, value) in [
        ("a", 0, 0.0, 0),
        ("b", 3, 0.5, 60),
        ("c", 0, 1.5, 120),
        ("d", 0, 3.0, 300),
        ("e", 0, 4.0, 300),
    ] {
        e.execute(&format!(
            "M = struct('PixelSpacing', [1 1], 'ImagePositionPatient', [{x} 0 {z}], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '2.25.12345');
             dicomwrite(uint16({value} * ones(2)), '{file}.dcm', M, 'ObjectType', 'CT Image Storage');"
        ))
        .unwrap();
    }
    e.execute(
        "[V, s] = dicomreadVolume({'a.dcm','b.dcm','c.dcm','d.dcm'}, 'MakeIsotropic', true);
         vals = double(V(1,1,1,:));
         x = s.PatientPositions(:,1);
         z = s.PatientPositions(:,3);
         [W, t] = dicomreadVolume({'a.dcm','b.dcm','c.dcm','e.dcm'}, 'MakeIsotropic', true);
         more = double(W(1,1,1,:));
         zmore = t.PatientPositions(:,3);",
    )
    .unwrap();
    assert_eq!(get_f64_vec(&e, "vals"), [0., 90., 180., 300.]);
    assert_eq!(get_f64_vec(&e, "x"), [0., 1.5, 0., 0.]);
    assert_close_slice(&get_f64_vec(&e, "z"), &[0., 1., 2., 3.], 1e-12, "z");
    assert_eq!(get_f64_vec(&e, "more"), [0., 90., 156., 228., 300.]);
    assert_close_slice(
        &get_f64_vec(&e, "zmore"),
        &[0., 1., 2., 3., 4.],
        1e-12,
        "zmore",
    );

    let err = e
        .execute("dicomreadVolume({'a.dcm','a.dcm','b.dcm'}, 'MakeIsotropic', true)")
        .unwrap_err();
    assert!(err.contains("distinct slice positions"), "{err}");
}

#[test]
fn dicom_collection_row_and_series_name_input() {
    // Reference: pydicom 3.0.2 + NumPy 2.5.4 (vol_collection_s1, vol_collection_s2).
    let ref_json = load_ref();
    let exp_s1: Vec<f64> = ref_json["vol_collection_s1"]["volume_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let exp_s2: Vec<f64> = ref_json["vol_collection_s2"]["volume_col_major"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();

    let dir = fixture_dir().join("vol_collection");
    let mut e = Engine::default();
    e.execute(&format!(
        "T = dicomCollection('{}');\n\
         V1 = dicomreadVolume(T(1,:));\n\
         V2 = dicomreadVolume(T, 's2');\n\
         V2idx = dicomreadVolume(T, 2);\n\
         v1f = double(V1(:));\n\
         v2f = double(V2(:));\n\
         sameIdx = isequal(V2, V2idx);\n",
        matlab_str(&dir)
    ))
    .unwrap();

    assert_eq!(get_f64_vec(&e, "v1f"), exp_s1);
    assert_eq!(get_f64_vec(&e, "v2f"), exp_s2);
    assert!(e.execute("double(sameIdx)").unwrap().output[0].contains('1'));
}

#[test]
fn volume_validation_errors() {
    let mut e = Engine::default();

    // Mixed image sizes
    let mixed_size = matlab_str(&fixture_dir().join("vol_mixed_size"));
    let err = e
        .execute(&format!("dicomreadVolume('{mixed_size}')"))
        .unwrap_err();
    assert!(
        err.contains("inconsistent image sizes"),
        "unexpected mixed-size error: {err}"
    );

    // Mixed SeriesInstanceUIDs in a folder
    let mixed_series = matlab_str(&fixture_dir().join("vol_collection"));
    let err = e
        .execute(&format!("dicomreadVolume('{mixed_series}')"))
        .unwrap_err();
    assert!(
        err.contains("multiple DICOM series"),
        "unexpected mixed-series error: {err}"
    );

    // Multi-row dicomCollection table without seriesName
    e.execute(&format!("T = dicomCollection('{mixed_series}');"))
        .unwrap();
    let err = e.execute("dicomreadVolume(T)").unwrap_err();
    assert!(
        err.contains("single row"),
        "unexpected multi-row table error: {err}"
    );

    // Invalid option
    let axial = matlab_str(&fixture_dir().join("vol_axial"));
    let err = e
        .execute(&format!("dicomreadVolume('{axial}', 'BadOpt', true)"))
        .unwrap_err();
    assert!(
        err.contains("unknown option"),
        "unexpected opt error: {err}"
    );

    let err = e
        .execute(&format!(
            "dicomreadVolume('{axial}', 'MakeIsotropic', 'yes')"
        ))
        .unwrap_err();
    assert!(
        err.contains("logical scalar"),
        "unexpected MakeIsotropic error: {err}"
    );
}

#[test]
fn rtstruct_rois_table_vs_pydicom() {
    // Reference: pydicom 3.0.2 + NumPy 2.5.4 (rtstruct in b03_volume_contours_ref.json).
    let ref_json = load_ref();
    let expected_rois = ref_json["rtstruct"]["rois"].as_array().unwrap();
    let rt_path = matlab_str(&fixture_dir().join("rtstruct_sample.dcm"));

    let mut e = Engine::default();
    e.execute(&format!(
        "info = dicominfo('{rt_path}');\n\
         rt = dicomContours(info);\n\
         cls = class(rt);\n\
         isRt = isa(rt, 'dicomContours');\n\
         props = properties(rt);\n\
         meths = methods(rt);\n\
         hasProp = any(strcmp(props, 'ROIs'));\n\
         hasAdd = any(strcmp(meths, 'addContour'));\n\
         T = rt.ROIs;\n\
         h = height(T);\n\
         nums = T.Number;\n\
         cols = T.Color;\n\
         c11 = T.ContourData{{1}}{{1}};\n\
         c12 = T.ContourData{{1}}{{2}};\n\
         c21 = T.ContourData{{2}}{{1}};\n\
         c31 = T.ContourData{{3}}{{1}};\n"
    ))
    .unwrap();

    assert!(e.execute("cls").unwrap().output[0].contains("dicomContours"));
    assert!(e.execute("double(isRt)").unwrap().output[0].contains('1'));
    assert!(e.execute("double(hasProp)").unwrap().output[0].contains('1'));
    assert!(e.execute("double(hasAdd)").unwrap().output[0].contains('1'));
    assert_eq!(get_f64_vec(&e, "h"), vec![expected_rois.len() as f64]);

    let exp_nums: Vec<f64> = expected_rois
        .iter()
        .map(|r| r["number"].as_f64().unwrap())
        .collect();
    assert_eq!(get_f64_vec(&e, "nums"), exp_nums);

    let mut exp_colors = Vec::new();
    for ch in 0..3 {
        for r in expected_rois {
            exp_colors.push(r["color"][ch].as_f64().unwrap());
        }
    }
    assert_eq!(get_f64_vec(&e, "cols"), exp_colors);

    // Check ROI names and geometric types
    for (i, r) in expected_rois.iter().enumerate() {
        let idx = i + 1;
        let exp_name = r["name"].as_str().unwrap();
        let ok = e
            .execute(&format!("double(T.Name({idx}) == \"{exp_name}\")"))
            .unwrap()
            .output[0]
            .contains('1');
        assert!(ok, "ROI {idx} name mismatch");

        for (j, gt) in r["geometric_types"].as_array().unwrap().iter().enumerate() {
            let jdx = j + 1;
            let exp_gt = gt.as_str().unwrap();
            let ok = e
                .execute(&format!(
                    "double(T.GeometricType{{{idx}}}({jdx}) == \"{exp_gt}\")"
                ))
                .unwrap()
                .output[0]
                .contains('1');
            assert!(ok, "ROI {idx} contour {jdx} geometric type mismatch");
        }
    }

    // Check contour point matrices (column-major)
    for (var_name, roi_idx, c_idx) in [("c11", 0, 0), ("c12", 0, 1), ("c21", 1, 0), ("c31", 2, 0)] {
        let pts = expected_rois[roi_idx]["contours"][c_idx]
            .as_array()
            .unwrap();
        let mut exp_col = Vec::new();
        for axis in 0..3 {
            for pt in pts {
                exp_col.push(pt[axis].as_f64().unwrap());
            }
        }
        assert_close_slice(&get_f64_vec(&e, var_name), &exp_col, 1e-6, var_name);
    }
}

#[test]
fn add_delete_contour_and_convert_to_info_round_trip() {
    // Reference: DICOM PS3.3 C.8.8.5 / C.8.8.6 round-trip through dicomwrite + dicominfo.
    let rt_path = matlab_str(&fixture_dir().join("rtstruct_sample.dcm"));
    let tmp = tempfile::tempdir().unwrap();
    let out_path = matlab_str(&tmp.path().join("rt_roundtrip.dcm"));

    let mut e = Engine::default();
    e.execute(&format!(
        "info = dicominfo('{rt_path}');\n\
         rt = dicomContours(info);\n\
         newPts = [1 2 6; 4 2 6; 4 5 6; 1 5 6];\n\
         rt2 = addContour(rt, 9, 'Spine', newPts, 'Closed_planar', [100 150 200]);\n\
         rt3 = rt2.deleteContour(2);\n\
         infoOut = convertToInfo(rt3);\n\
         dicomwrite([], '{out_path}', infoOut, 'CreateMode', 'copy');\n\
         infoBack = dicominfo('{out_path}');\n\
         rtBack = dicomContours(infoBack);\n\
         eq = isequal(rt3, rtBack);\n\
         numsBack = rtBack.ROIs.Number;\n\
         spinePts = rtBack.ROIs.ContourData{{3}}{{1}};\n"
    ))
    .unwrap();

    assert!(
        e.execute("double(eq)").unwrap().output[0].contains('1'),
        "round-trip dicomContours objects should be equal"
    );
    assert_eq!(get_f64_vec(&e, "numsBack"), vec![1.0, 5.0, 9.0]);
    assert_close_slice(
        &get_f64_vec(&e, "spinePts"),
        &[1.0, 4.0, 4.0, 1.0, 2.0, 2.0, 5.0, 5.0, 6.0, 6.0, 6.0, 6.0],
        1e-6,
        "spinePts",
    );
}

#[test]
fn convert_to_info_keeps_rtstruct_image_references_and_observations() {
    // DICOM PS3.3 C.8.8.5, C.8.8.6 and C.8.8.8. Extend the pydicom fixture
    // with distinct image UIDs, reordered structures and two observations
    // for ROI 5. Object equality alone only checks the modeled ROI fields.
    let rt_path = matlab_str(&fixture_dir().join("rtstruct_sample.dcm"));
    let tmp = tempfile::tempdir().unwrap();
    let same_path = matlab_str(&tmp.path().join("same.dcm"));
    let edited_path = matlab_str(&tmp.path().join("edited.dcm"));
    let mut e = Engine::default();
    e.execute(&format!(
        r#"
        info = dicominfo('{rt_path}');
        ss = info.StructureSetROISequence;
        target = ss.Item_1;
        target.ROIDescription = 'Target';
        ss.Item_1 = ss.Item_3;
        ss.Item_1.ROIDescription = 'Seed';
        ss.Item_3 = target;
        info.StructureSetROISequence = ss;
        rc = info.ROIContourSequence;
        img = struct('ReferencedSOPClassUID', '1.2.840.10008.5.1.4.1.1.4', 'ReferencedSOPInstanceUID', '2.25.101');
        rc.Item_1.ContourSequence.Item_1.ContourImageSequence = struct('Item_1', img);
        img.ReferencedSOPInstanceUID = '2.25.102';
        rc.Item_1.ContourSequence.Item_2.ContourImageSequence = struct('Item_1', img);
        img.ReferencedSOPInstanceUID = '2.25.103';
        rc.Item_3.ContourSequence.Item_1.ContourImageSequence = struct('Item_1', img);
        info.ROIContourSequence = rc;
        obs = info.RTROIObservationsSequence;
        obs.Item_1.RTROIInterpretedType = 'PTV';
        obs.Item_3.RTROIInterpretedType = 'MARKER';
        obs.Item_4 = obs.Item_3;
        obs.Item_4.ObservationNumber = 17;
        obs.Item_4.ROIObservationLabel = 'Second reading';
        obs.Item_3.RTRelatedROISequence = struct('Item_1', struct('ReferencedROINumber', 1));
        obs.Item_3.RelatedRTROIObservationsSequence = struct('Item_1', struct('ObservationNumber', 1), 'Item_2', struct('ObservationNumber', 17));
        info.RTROIObservationsSequence = obs;
        rt = dicomContours(info);
        edited = addContour(deleteContour(rt, [1 2]), 1, 'New', [4 5 6], 'Point');

        dicomwrite([], '{same_path}', convertToInfo(rt), 'CreateMode', 'copy');
        same = dicominfo('{same_path}');
        assert(isequal(same.RTROIObservationsSequence, obs));
        assert(isequal(same.ROIContourSequence, rc));
        assert(strcmp(same.StructureSetROISequence.Item_1.ROIDescription, 'Target'));

        dicomwrite([], '{edited_path}', edited.convertToInfo(), 'CreateMode', 'copy');
        after = dicominfo('{edited_path}');
        updated = after.RTROIObservationsSequence;
        assert(numel(fieldnames(updated)) == 3);
        assert(updated.Item_1.ObservationNumber == 3);
        assert(updated.Item_1.ReferencedROINumber == 5);
        assert(strcmp(updated.Item_1.RTROIInterpretedType, 'MARKER'));
        assert(~isfield(updated.Item_1, 'RTRelatedROISequence'));
        links = updated.Item_1.RelatedRTROIObservationsSequence;
        assert(numel(fieldnames(links)) == 1);
        assert(links.Item_1.ObservationNumber == 17);
        assert(isequal(updated.Item_2, obs.Item_4));
        assert(updated.Item_3.ReferencedROINumber == 1);
        assert(updated.Item_3.ObservationNumber == 4);
        assert(strcmp(updated.Item_3.RTROIInterpretedType, 'ORGAN'));
        assert(isequal(after.ROIContourSequence.Item_1, rc.Item_3));
        assert(strcmp(after.StructureSetROISequence.Item_1.ROIDescription, 'Seed'));
        assert(~isfield(after.StructureSetROISequence.Item_2, 'ROIDescription'));
        assert(~isfield(after.ROIContourSequence.Item_2.ContourSequence.Item_1, 'ContourImageSequence'));
        "#
    ))
    .unwrap();
}

#[test]
fn plot_contour_creates_expected_line_objects() {
    // Reference: rtstruct_sample.dcm has 3 ROIs with 2 + 1 + 1 = 4 contours total.
    let rt_path = matlab_str(&fixture_dir().join("rtstruct_sample.dcm"));
    let mut e = Engine::default();
    e.execute(&format!(
        "info = dicominfo('{rt_path}');\n\
         rt = dicomContours(info);\n\
         figure;\n\
         ax1 = plotContour(rt);\n\
         nAll = numel(ax1.Children);\n\
         t1 = get(ax1.Children(1), 'Type');\n\
         figure;\n\
         ax2 = plotContour(rt, 1);\n\
         nOne = numel(ax2.Children);\n"
    ))
    .unwrap();

    assert_eq!(get_f64_vec(&e, "nAll"), vec![4.0]);
    assert!(e.execute("t1").unwrap().output[0].contains("line"));
    assert_eq!(get_f64_vec(&e, "nOne"), vec![2.0]);
}

#[test]
fn contours_validation_errors() {
    let rt_path = matlab_str(&fixture_dir().join("rtstruct_sample.dcm"));
    let mut e = Engine::default();

    assert!(e.execute("dicomContours(42)").is_err());
    assert!(e.execute("dicomContours(struct('PatientID','X'))").is_err());

    e.execute(&format!(
        "info = dicominfo('{rt_path}'); rt = dicomContours(info);"
    ))
    .unwrap();

    // Read-only ROIs property
    let err = e.execute("rt.ROIs = [];").unwrap_err();
    assert!(
        err.contains("read-only"),
        "unexpected read-only error: {err}"
    );

    // Duplicate ROI number
    let err = e
        .execute("addContour(rt, 1, 'Dup', [0 0 0; 1 0 0], 'Open_planar')")
        .unwrap_err();
    assert!(
        err.contains("already exists"),
        "unexpected dup error: {err}"
    );

    // Invalid geometric type
    let err = e
        .execute("addContour(rt, 99, 'Bad', [0 0 0; 1 0 0], 'InvalidType')")
        .unwrap_err();
    assert!(
        err.contains("invalid geometricType"),
        "unexpected geom type error: {err}"
    );

    // Invalid contourData columns
    let err = e
        .execute("addContour(rt, 99, 'Bad', [0 0; 1 0], 'Open_planar')")
        .unwrap_err();
    assert!(err.contains("M-by-3"), "unexpected shape error: {err}");

    // Nonexistent ROI in deleteContour and plotContour
    let err = e.execute("deleteContour(rt, 999)").unwrap_err();
    assert!(err.contains("not found"), "unexpected delete error: {err}");

    let err = e.execute("plotContour(rt, 999)").unwrap_err();
    assert!(err.contains("not found"), "unexpected plot error: {err}");
}

#[test]
fn make_isotropic_rejects_overflow_spacing_and_keeps_normal() {
    let bad_dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(bad_dir.path()).unwrap();
    e.execute(
        "X = uint16(reshape(1:16, 4, 4));
         M1 = struct('PixelSpacing', [1e30 1], 'ImagePositionPatient', [0 0 0], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '1.2.826.0.1.3680043.8.498.99991');
         M2 = struct('PixelSpacing', [1e30 1], 'ImagePositionPatient', [0 0 1], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '1.2.826.0.1.3680043.8.498.99991');
         dicomwrite(X, 's1.dcm', M1, 'ObjectType', 'CT Image Storage');
         dicomwrite(X + 1, 's2.dcm', M2, 'ObjectType', 'CT Image Storage');",
    )
    .unwrap();
    let bad_path = matlab_str(bad_dir.path());
    let err = e
        .execute(&format!(
            "dicomreadVolume('{bad_path}', 'MakeIsotropic', true)"
        ))
        .unwrap_err();
    assert!(
        err.contains("limit") || err.contains("overflow"),
        "expected overflow/limit error for [1e30 1] PixelSpacing, got: {err}"
    );

    let ok_dir = tempfile::tempdir().unwrap();
    e.set_file_directory(ok_dir.path()).unwrap();
    e.execute(
        "N1 = struct('PixelSpacing', [1 1], 'ImagePositionPatient', [0 0 0], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '1.2.826.0.1.3680043.8.498.99992');
         N2 = struct('PixelSpacing', [1 1], 'ImagePositionPatient', [0 0 1], 'ImageOrientationPatient', [1 0 0 0 1 0], 'SeriesInstanceUID', '1.2.826.0.1.3680043.8.498.99992');
         dicomwrite(X, 's1.dcm', N1, 'ObjectType', 'CT Image Storage');
         dicomwrite(X + 1, 's2.dcm', N2, 'ObjectType', 'CT Image Storage');",
    )
    .unwrap();
    let ok_path = matlab_str(ok_dir.path());
    e.execute(&format!(
        "[V, sp, d] = dicomreadVolume('{ok_path}', 'MakeIsotropic', true);
         sz = size(V);
         ps = sp.PixelSpacings;"
    ))
    .unwrap();
    assert_eq!(get_f64_vec(&e, "sz"), vec![4.0, 4.0, 1.0, 2.0]);
    assert_eq!(get_f64_vec(&e, "ps"), vec![1.0, 1.0, 1.0, 1.0]);
}
