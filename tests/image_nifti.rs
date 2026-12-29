//! niftiinfo, niftiread and niftiwrite.
//! References: tool/ref-python.sh tool/refs/image/image_nifti.py writes the fixtures in
//! tests/fixtures/image/nifti/ with nibabel 5.5 (NIfTI-1/2, both byte orders, gzip, .hdr/.img
//! pairs, every supported datatype) and expected.json holds nibabel's raw header fields,
//! its sform/qform affines and the unscaled data, column-major. Field names, Datatype class
//! names and the T = A' affine3d convention follow the public MathWorks pages.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::fs;
use std::path::Path;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/image/nifti");

fn refs() -> Json {
    serde_json::from_str(include_str!("fixtures/image/nifti/expected.json")).unwrap()
}

fn floats(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap_or(f64::NAN))
        .collect()
}

fn quote(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

fn fixture(name: &str) -> String {
    quote(&Path::new(FIXTURES).join(name))
}

fn exec(e: &mut Engine, src: &str) {
    e.execute(src).unwrap_or_else(|x| panic!("{src}: {x}"));
}

fn in_folder() -> (Engine, tempfile::TempDir) {
    let dir = tempfile::Builder::new()
        .prefix("matrust-nifti-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let mut e = Engine::default();
    exec(&mut e, &format!("cd('{}');", quote(dir.path())));
    (e, dir)
}

fn err_has(e: &mut Engine, src: &str, text: &str) {
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error"),
        Err(x) => assert!(x.contains(text), "{src} -> {x}\nwanted: {text}"),
    }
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

fn near(actual: &[f64], expected: &[f64], tol: f64, what: &str) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{what}: length {actual:?} vs {expected:?}"
    );
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{what} at {i}: got {a:e}, expected {b:e}"
        );
    }
}

fn class_of(dtype: &str) -> &'static str {
    match dtype.trim_start_matches(['<', '>', '|']) {
        "int16" | "i2" => "int16",
        "f4" | "float32" => "single",
        "float64" | "f8" => "double",
        "i4" | "int32" => "int32",
        "uint8" | "u1" => "uint8",
        "u2" | "uint16" => "uint16",
        "int8" | "i1" => "int8",
        "uint32" | "u4" => "uint32",
        "int64" | "i8" => "int64",
        "uint64" | "u8" => "uint64",
        "complex128" | "c16" => "double",
        "c8" | "complex64" => "double",
        other => panic!("dtype {other}"),
    }
}

/// Row-major 4x4 from the JSON, transposed into MATLAB column-major order of T = A'.
fn t_of(a: &[f64]) -> Vec<f64> {
    // T(i, j) = A(j, i); column-major T lists column j = row j of A.
    a.to_vec()
}

#[test]
fn niftiread_matches_nibabel_for_every_fixture() {
    let r = refs();
    let mut e = Engine::default();
    for (case, c) in r.as_object().unwrap() {
        let file = c["file"].as_str().unwrap();
        exec(&mut e, &format!("V = niftiread('{}');", fixture(file)));
        let class = class_of(c["dtype"].as_str().unwrap());
        assert_eq!(text(&mut e, "class(V)"), class, "{case}");
        let shape = floats(&c["shape"]);
        assert_eq!(values(&mut e, "size(V)"), shape, "{case}");
        if let Some(real) = c.get("real") {
            yes(&mut e, "~isreal(V)");
            near(&values(&mut e, "real(V(:))"), &floats(real), 0., case);
            near(&values(&mut e, "imag(V(:))"), &floats(&c["imag"]), 0., case);
        } else {
            near(&values(&mut e, "V(:)"), &floats(&c["data"]), 0., case);
        }
    }
}

#[test]
fn niftiinfo_fields_match_the_nibabel_headers() {
    let r = refs();
    let mut e = Engine::default();
    for (case, c) in r.as_object().unwrap() {
        let h = &c["header"];
        let file = c["file"].as_str().unwrap();
        exec(&mut e, &format!("info = niftiinfo('{}');", fixture(file)));
        let dim = floats(&h["dim"]);
        let nd = dim[0] as usize;
        assert_eq!(values(&mut e, "info.ImageSize"), &dim[1..=nd], "{case}");
        let pix = floats(&h["pixdim"]);
        near(
            &values(&mut e, "info.PixelDimensions"),
            &pix[1..=nd],
            0.,
            case,
        );
        assert_eq!(values(&mut e, "info.Qfactor"), [pix[0]], "{case}");
        assert_eq!(
            values(&mut e, "info.BitsPerPixel"),
            floats(&h["bitpix"]),
            "{case}"
        );
        assert_eq!(
            values(&mut e, "info.raw.datatype"),
            floats(&h["datatype"]),
            "{case}"
        );
        assert_eq!(
            values(&mut e, "info.raw.vox_offset"),
            floats(&h["vox_offset"]),
            "{case}"
        );
        assert_eq!(values(&mut e, "info.raw.dim"), dim, "{case}");
        assert_eq!(
            text(&mut e, "info.raw.magic"),
            h["magic"].as_str().unwrap(),
            "{case}"
        );
        assert_eq!(
            values(&mut e, "info.raw.sizeof_hdr"),
            [h["sizeof_hdr"].as_f64().unwrap()],
            "{case}"
        );
        let version = if h["sizeof_hdr"] == 348 {
            "NIfTI1"
        } else {
            "NIfTI2"
        };
        assert_eq!(text(&mut e, "info.Version"), version, "{case}");
        assert_eq!(
            text(&mut e, "info.Description"),
            h["descrip"].as_str().unwrap()
        );
        assert_eq!(
            values(&mut e, "info.MultiplicativeScaling"),
            floats(&h["scl_slope"])
        );
        assert_eq!(
            values(&mut e, "info.AdditiveOffset"),
            floats(&h["scl_inter"])
        );
        let mut range = floats(&h["cal_min"]);
        range.extend(floats(&h["cal_max"]));
        assert_eq!(
            values(&mut e, "info.DisplayIntensityRange"),
            range,
            "{case}"
        );
        // Transform: sform when its code is set, else qform, else pixdim scaling.
        let (name, a) = if c["sform_code"].as_i64().unwrap() > 0 {
            ("Sform", floats(&c["sform"]))
        } else if c["qform_code"].as_i64().unwrap() > 0 {
            ("Qform", floats(&c["qform"]))
        } else {
            let mut a = vec![0.; 16];
            for k in 0..3 {
                a[k * 5] = pix[k + 1];
            }
            a[15] = 1.;
            ("Old", a)
        };
        assert_eq!(text(&mut e, "info.TransformName"), name, "{case}");
        assert_eq!(text(&mut e, "class(info.Transform)"), "affine3d", "{case}");
        // nibabel computes qform in float64 from float32 fields, as we do.
        near(
            &values(&mut e, "info.Transform.T(:)"),
            &t_of(&a),
            1e-6,
            case,
        );
        let fields = text(&mut e, "strjoin(fieldnames(info)', ',')");
        assert_eq!(
            fields,
            "Filename,Filemoddate,Filesize,Version,Description,ImageSize,PixelDimensions,\
             Datatype,BitsPerPixel,SpaceUnits,TimeUnits,AdditiveOffset,MultiplicativeScaling,\
             TimeOffset,SliceCode,FrequencyDimension,PhaseDimension,SpatialDimension,\
             DisplayIntensityRange,TransformName,Transform,Qfactor,raw"
        );
    }
}

#[test]
fn niftiinfo_decodes_units_slice_code_dim_info_and_offsets() {
    let mut e = Engine::default();
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v1_le_int16.nii")),
    );
    // xyzt_units 18 = millimetre (2) + millisecond (16); slice_code 3; dim_info 57 = 1 | 2<<2 | 3<<4.
    assert_eq!(text(&mut e, "info.SpaceUnits"), "Millimeter");
    assert_eq!(text(&mut e, "info.TimeUnits"), "Millisecond");
    assert_eq!(text(&mut e, "info.SliceCode"), "Alternate-Increasing");
    assert_eq!(values(&mut e, "info.FrequencyDimension"), [1.]);
    assert_eq!(values(&mut e, "info.PhaseDimension"), [2.]);
    assert_eq!(values(&mut e, "info.SpatialDimension"), [3.]);
    assert_eq!(values(&mut e, "info.TimeOffset"), [1.5]);
    assert_eq!(text(&mut e, "info.Datatype"), "int16");
    assert_eq!(text(&mut e, "class(info.raw.dim)"), "int16");
    assert_eq!(values(&mut e, "info.raw.slice_duration"), [0.25]);
    yes(&mut e, &format!("info.Filesize == {}", 400));
    yes(
        &mut e,
        "ischar(info.Filemoddate) && ~isempty(info.Filemoddate)",
    );
    // Scaling is reported but niftiread does not apply it (slope 2, offset -1).
    exec(&mut e, "V = niftiread(info);");
    yes(&mut e, "isa(V, 'int16') && V(1) == -300 && V(2) == -263");
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v1_be_single.nii.gz")),
    );
    assert_eq!(text(&mut e, "info.SpaceUnits"), "Meter");
    assert_eq!(text(&mut e, "info.TimeUnits"), "Second");
    assert_eq!(values(&mut e, "info.Qfactor"), [-1.]);
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v2_le_double.nii")),
    );
    assert_eq!(text(&mut e, "info.SpaceUnits"), "Micron");
    assert_eq!(text(&mut e, "info.TimeUnits"), "None");
    assert_eq!(text(&mut e, "class(info.raw.dim)"), "int64");
    assert_eq!(values(&mut e, "info.raw.sform_code"), [4.]);
}

#[test]
fn pair_files_resolve_from_hdr_img_or_bare_name_and_two_argument_form() {
    let r = refs();
    let want = floats(&r["pair_uint8"]["data"]);
    let mut e = Engine::default();
    let base = fixture("pair_uint8");
    for src in [
        format!("V = niftiread('{base}.hdr');"),
        format!("V = niftiread('{base}.img');"),
        format!("V = niftiread('{base}');"),
        format!("V = niftiread('{base}.hdr', '{base}.img');"),
        format!("V = niftiread(niftiinfo('{base}.img'));"),
    ] {
        exec(&mut e, &src);
        assert_eq!(values(&mut e, "V(:)"), want, "{src}");
        assert_eq!(text(&mut e, "class(V)"), "uint8");
    }
    exec(&mut e, &format!("info = niftiinfo('{base}');"));
    assert_eq!(text(&mut e, "info.raw.magic"), "ni1");
    assert_eq!(text(&mut e, "info.TransformName"), "Qform");
    let want = floats(&r["v1_be_single"]["data"]);
    exec(
        &mut e,
        &format!("V = niftiread('{}');", fixture("v1_be_single")),
    );
    near(&values(&mut e, "V(:)"), &want, 0., "bare .nii.gz name");
}

#[test]
fn round_trips_every_class_version_layout_and_byte_order() {
    let (mut e, dir) = in_folder();
    exec(
        &mut e,
        "base = reshape(0:59, 3, 4, 5); base(2) = -7; base(3) = 250.5;",
    );
    let classes = [
        ("uint8", "uint8(base)"),
        ("int16", "int16(base * 97)"),
        ("int32", "int32(base * 70001)"),
        ("single", "single(base / 3)"),
        ("double", "base / 7 + pi"),
        ("logical", "mod(base, 3) == 1"),
        ("int8", "int8(base)"),
        ("uint16", "uint16(base * 1000)"),
        ("uint32", "uint32(base * 1e7)"),
        ("int64", "int64(base) * int64(2)^40"),
        ("uint64", "uint64(base) * uint64(2)^50"),
        ("double", "base + 2i * base"),
    ];
    let layouts = [
        ("", "nii"),
        (", 'Compressed', true", "nii.gz"),
        (", 'Combined', false", "hdr"),
        (", 'Combined', false, 'Compressed', true", "hdr.gz"),
    ];
    let mut k = 0;
    for (class, expr) in classes {
        for version in ["NIfTI1", "NIfTI2"] {
            for endian in ["little", "big"] {
                for (opts, ext) in layouts {
                    k += 1;
                    let name = format!("rt{k}");
                    exec(&mut e, &format!("A = {expr};"));
                    exec(
                        &mut e,
                        &format!(
                            "niftiwrite(A, '{name}', 'Version', '{version}', 'Endian', '{endian}'{opts});"
                        ),
                    );
                    let file = dir.path().join(format!("{name}.{ext}"));
                    assert!(file.is_file(), "{class} {version} {endian} {ext}");
                    if ext.starts_with("hdr") {
                        let img = ext.replace("hdr", "img");
                        assert!(dir.path().join(format!("{name}.{img}")).is_file());
                    }
                    let bytes = fs::read(&file).unwrap();
                    if ext.ends_with(".gz") {
                        assert_eq!(bytes[..2], [0x1f, 0x8b], "gzip magic");
                    } else {
                        let size: u32 = if version == "NIfTI1" { 348 } else { 540 };
                        let want = if endian == "big" {
                            size.to_be_bytes()
                        } else {
                            size.to_le_bytes()
                        };
                        assert_eq!(bytes[..4], want, "sizeof_hdr {version} {endian}");
                    }
                    exec(&mut e, &format!("B = niftiread('{name}.{ext}');"));
                    let what = format!("{class} {version} {endian} {ext}");
                    assert_eq!(text(&mut e, "class(B)"), class, "{what}");
                    yes(&mut e, "isequal(size(A), size(B)) && isequal(A, B)");
                    exec(&mut e, &format!("info = niftiinfo('{name}.{ext}');"));
                    assert_eq!(text(&mut e, "info.Version"), version, "{what}");
                    assert_eq!(text(&mut e, "info.Datatype"), class, "{what}");
                }
            }
        }
    }
}

#[test]
fn default_header_and_name_handling() {
    let (mut e, dir) = in_folder();
    exec(&mut e, "niftiwrite(magic(4), 'plain.nii');");
    assert!(dir.path().join("plain.nii").is_file());
    let bytes = fs::read(dir.path().join("plain.nii")).unwrap();
    assert_eq!(bytes.len(), 352 + 16 * 8);
    assert_eq!(&bytes[344..348], b"n+1\0");
    exec(&mut e, "info = niftiinfo('plain');");
    assert_eq!(values(&mut e, "info.ImageSize"), [4., 4.]);
    assert_eq!(values(&mut e, "info.PixelDimensions"), [1., 1.]);
    assert_eq!(text(&mut e, "info.TransformName"), "Sform");
    assert_eq!(text(&mut e, "info.SpaceUnits"), "Millimeter");
    assert_eq!(text(&mut e, "info.TimeUnits"), "Second");
    assert_eq!(values(&mut e, "info.raw.vox_offset"), [352.]);
    near(
        &values(&mut e, "info.Transform.T(:)"),
        &[
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ],
        0.,
        "identity",
    );
    // An extension in the name is replaced by the layout the options choose.
    exec(
        &mut e,
        "niftiwrite(uint8(1:5), \"vec.nii\", 'Combined', false);",
    );
    assert!(dir.path().join("vec.hdr").is_file() && dir.path().join("vec.img").is_file());
    assert_eq!(fs::metadata(dir.path().join("vec.img")).unwrap().len(), 5);
    exec(&mut e, "v = niftiread('vec.hdr');");
    yes(&mut e, "isequal(v, uint8(1:5))");
    exec(
        &mut e,
        "niftiwrite(ones(2,2,1,3), 'four', 'Version', 'NIfTI2');",
    );
    exec(&mut e, "info = niftiinfo('four.nii');");
    assert_eq!(values(&mut e, "info.ImageSize"), [2., 2., 1., 3.]);
    assert_eq!(values(&mut e, "info.raw.vox_offset"), [544.]);
}

#[test]
fn niftiwrite_with_info_keeps_the_metadata() {
    let (mut e, _dir) = in_folder();
    let r = refs();
    // Sform source: every documented field survives a write with info.
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v1_le_int16.nii")),
    );
    exec(
        &mut e,
        &format!("V = niftiread('{}');", fixture("v1_le_int16.nii")),
    );
    exec(
        &mut e,
        "info.Description = 'edited'; niftiwrite(V, 'copy', info);",
    );
    exec(
        &mut e,
        "c = niftiinfo('copy.nii'); W = niftiread('copy.nii');",
    );
    yes(&mut e, "isequal(V, W)");
    assert_eq!(text(&mut e, "c.Description"), "edited");
    for f in [
        "ImageSize",
        "PixelDimensions",
        "AdditiveOffset",
        "MultiplicativeScaling",
        "TimeOffset",
        "FrequencyDimension",
        "PhaseDimension",
        "SpatialDimension",
        "DisplayIntensityRange",
        "Qfactor",
        "raw.slice_duration",
        "raw.qform_code",
        "raw.quatern_b",
    ] {
        yes(&mut e, &format!("isequal(c.{f}, info.{f})"));
    }
    for f in [
        "SpaceUnits",
        "TimeUnits",
        "SliceCode",
        "TransformName",
        "Datatype",
    ] {
        yes(&mut e, &format!("strcmp(c.{f}, info.{f})"));
    }
    near(
        &values(&mut e, "c.Transform.T(:)"),
        &t_of(&floats(&r["v1_le_int16"]["sform"])),
        1e-6,
        "sform kept",
    );
    // Qform source with a reflection: the quaternion is recomputed from Transform.
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v1_be_single.nii.gz")),
    );
    exec(
        &mut e,
        &format!("V = niftiread('{}');", fixture("v1_be_single.nii.gz")),
    );
    exec(
        &mut e,
        "niftiwrite(V, 'q', info, 'Compressed', true, 'Endian', 'big');",
    );
    exec(&mut e, "c = niftiinfo('q.nii.gz');");
    assert_eq!(text(&mut e, "c.TransformName"), "Qform");
    assert_eq!(values(&mut e, "c.Qfactor"), [-1.]);
    near(
        &values(&mut e, "c.Transform.T(:)"),
        &t_of(&floats(&r["v1_be_single"]["qform"])),
        1e-5,
        "qform recomputed",
    );
    // A changed transform object is written into the sform.
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v2_le_double.nii")),
    );
    exec(&mut e, "V = niftiread(info);");
    exec(
        &mut e,
        "T = eye(4); T(4,1:3) = [5 6 7]; info.Transform = affine3d(T);",
    );
    exec(&mut e, "niftiwrite(V, 'moved', info);");
    exec(&mut e, "c = niftiinfo('moved');");
    assert_eq!(text(&mut e, "c.Version"), "NIfTI2");
    yes(&mut e, "isequal(c.Transform.T, T) && c.raw.sform_code == 4");
}

#[test]
fn error_texts() {
    let (mut e, dir) = in_folder();
    err_has(
        &mut e,
        "niftiread('missing.nii')",
        "file \"missing.nii\" does not exist",
    );
    err_has(&mut e, "niftiinfo('missing')", "does not exist");
    fs::write(dir.path().join("junk.nii"), vec![7u8; 400]).unwrap();
    err_has(&mut e, "niftiread('junk.nii')", "not a NIfTI file");
    let mut bad = fs::read(Path::new(FIXTURES).join("v1_int8.nii")).unwrap();
    bad[344..348].copy_from_slice(b"abc\0");
    fs::write(dir.path().join("analyze.nii"), &bad).unwrap();
    err_has(&mut e, "niftiinfo('analyze.nii')", "magic string");
    let good = fs::read(Path::new(FIXTURES).join("v1_int8.nii")).unwrap();
    fs::write(dir.path().join("short.nii"), &good[..good.len() - 3]).unwrap();
    err_has(&mut e, "niftiread('short.nii')", "truncated");
    fs::copy(
        Path::new(FIXTURES).join("pair_uint8.hdr"),
        dir.path().join("lonely.hdr"),
    )
    .unwrap();
    err_has(&mut e, "niftiread('lonely.hdr')", "image file");
    err_has(&mut e, "niftiread()", "expected niftiread(filename)");
    err_has(&mut e, "niftiread(5)", "FILENAME must be");
    err_has(&mut e, "niftiinfo(struct('a', 1))", "FILENAME must be");
    err_has(
        &mut e,
        "niftiwrite({1}, 'x')",
        "V must be a nonempty numeric or logical array",
    );
    err_has(&mut e, "niftiwrite([], 'x')", "V must be a nonempty");
    err_has(
        &mut e,
        "niftiwrite(1, 'x', 'Endian', 'middle')",
        "'Endian' must be 'little' or 'big'",
    );
    err_has(
        &mut e,
        "niftiwrite(1, 'x', 'Version', 'NIfTI3')",
        "'Version' must be 'NIfTI1' or 'NIfTI2'",
    );
    err_has(
        &mut e,
        "niftiwrite(1, 'x', 'Compressed', 'yes')",
        "'Compressed' must be a logical scalar",
    );
    err_has(
        &mut e,
        "niftiwrite(1, 'x', 'Bogus', 1)",
        "unknown option 'Bogus'",
    );
    err_has(
        &mut e,
        "niftiwrite(1, 'x', 'Compressed')",
        "name-value arguments must come in pairs",
    );
    err_has(&mut e, "niftiwrite(zeros(1, 40000), 'x')", "exceeds 32767");
    exec(
        &mut e,
        "niftiwrite(zeros(1, 40000, 'uint8'), 'wide', 'Version', 'NIfTI2');",
    );
    exec(&mut e, "w = niftiread('wide');");
    yes(&mut e, "isequal(size(w), [1 40000])");
    exec(
        &mut e,
        &format!("info = niftiinfo('{}');", fixture("v1_le_int16.nii")),
    );
    err_has(
        &mut e,
        "niftiwrite(zeros(4, 3, 2), 'x', info)",
        "info.Datatype 'int16' does not match the class of V (double)",
    );
    err_has(
        &mut e,
        "niftiwrite(zeros(4, 3, 'int16'), 'x', info)",
        "info.ImageSize [4 3 2] does not match the size of V [4 3]",
    );
    exec(&mut e, "info.TransformName = 'Matrix';");
    err_has(
        &mut e,
        "niftiwrite(zeros(4, 3, 2, 'int16'), 'x', info)",
        "TransformName must be 'Sform', 'Qform' or 'Old'",
    );
    err_has(
        &mut e,
        "[a, b] = niftiread('wide.nii')",
        "does not support 2 outputs",
    );
    assert!(!dir.path().join("x.nii").exists());
}

#[test]
fn huge_vox_offset_nii_gz_errors_fast() {
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    exec(
        &mut e,
        "niftiwrite(uint8([1 2; 3 4]), 'normal', 'Compressed', true);",
    );
    exec(&mut e, "ok = niftiread('normal.nii.gz');");
    yes(&mut e, "isequal(ok, uint8([1 2; 3 4]))");

    // Decompress, patch vox_offset (NIfTI-1 byte 108..112, f32 LE) to 3e9, and recompress.
    let gz_bytes = std::fs::read(dir.path().join("normal.nii.gz")).unwrap();
    let mut nii = Vec::new();
    flate2::read::GzDecoder::new(&gz_bytes[..])
        .read_to_end(&mut nii)
        .unwrap();
    nii[108..112].copy_from_slice(&3.0e9_f32.to_le_bytes());

    let bad_path = dir.path().join("huge_offset.nii.gz");
    let mut enc = flate2::write::GzEncoder::new(
        std::fs::File::create(&bad_path).unwrap(),
        flate2::Compression::fast(),
    );
    enc.write_all(&nii).unwrap();
    enc.finish().unwrap();

    let start = std::time::Instant::now();
    err_has(&mut e, "niftiread('huge_offset.nii.gz')", "vox_offset");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "huge vox_offset took too long: {:?}",
        start.elapsed()
    );
}

#[test]
fn plain_nii_large_vox_offset_reads() {
    // The 64 MiB vox_offset budget guards gzip inflation only; a plain .nii reads as before.
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    exec(&mut e, "niftiwrite(uint8(7), 'small');");
    let bytes = fs::read(dir.path().join("small.nii")).unwrap();
    let old = f32::from_le_bytes(bytes[108..112].try_into().unwrap()) as usize;
    let offset = 64 * 1024 * 1024 + 16;
    let mut out = bytes[..old].to_vec();
    out[108..112].copy_from_slice(&(offset as f32).to_le_bytes());
    out.resize(offset, 0);
    out.extend_from_slice(&bytes[old..]);
    fs::write(dir.path().join("large.nii"), out).unwrap();
    exec(&mut e, "v = niftiread('large.nii');");
    yes(&mut e, "isequal(v, uint8(7))");
}

#[test]
fn oversized_volume_errors_before_its_data_is_read() {
    // dim = [3 1024 1024 256] doubles: 2 GiB of zeros in a ~2 MB .nii.gz (one gzip member
    // per MiB). The result element limit refuses it before any voxel is inflated (it took
    // 8-12 s, uncancellable). Complex and RGB volumes over their limits: header only.
    // Desktop limits: the browser memory budget of Engine::default() would refuse first.
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.limits_set(matrust::engine::Limits::local());
    e.set_file_directory(dir.path()).unwrap();
    exec(&mut e, "niftiwrite(zeros(2, 2), 'base');");
    let bytes = fs::read(dir.path().join("base.nii")).unwrap();
    let old = f32::from_le_bytes(bytes[108..112].try_into().unwrap()) as usize;
    let gz = |data: &[u8]| {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    };
    let zeros = gz(&vec![0u8; 1 << 20]);
    for (name, datatype, bitpix, dims, mib, want) in [
        (
            "double.nii.gz",
            64i16,
            64i16,
            [3i16, 1024, 1024, 256],
            2048,
            "element limit",
        ),
        (
            "complex.nii.gz",
            1792,
            128,
            [3, 1024, 1024, 16],
            0,
            "Complex matrix exceeds",
        ),
        (
            "rgb.nii.gz",
            128,
            24,
            [3, 1024, 1024, 17],
            0,
            "element limit",
        ),
    ] {
        let mut head = bytes[..old].to_vec();
        for (k, d) in dims.iter().enumerate() {
            head[40 + 2 * k..42 + 2 * k].copy_from_slice(&d.to_le_bytes());
        }
        head[70..72].copy_from_slice(&datatype.to_le_bytes());
        head[72..74].copy_from_slice(&bitpix.to_le_bytes());
        let mut file = gz(&head);
        for _ in 0..mib {
            file.extend_from_slice(&zeros);
        }
        fs::write(dir.path().join(name), &file).unwrap();
        let start = std::time::Instant::now();
        err_has(&mut e, &format!("v = niftiread('{name}');"), want);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "{name} took {:?}",
            start.elapsed()
        );
    }
    exec(&mut e, "v = niftiread('base.nii');");
    yes(&mut e, "isequal(v, zeros(2, 2))");
}

#[test]
fn multi_chunk_volumes_packed_binary_and_rgba_round_trip() {
    let (mut e, dir) = in_folder();
    // 64x64x10 = 40,960 voxels (> 64 KiB for int16, single, double, complex128) across
    // combined/separate, little/big endian, and plain/gzip paths.
    exec(
        &mut e,
        "idx = reshape(0:40959, 64, 64, 10); \
         A16 = int16(mod(idx * 37, 30000) - 15000); \
         Af32 = single(idx / 128 - 100); \
         Af64 = idx / 17 + 0.125; \
         Ac = (idx / 32) - 1i * (mod(idx, 97) / 4);",
    );
    for (var, name, opts) in [
        ("A16", "mc_i16_le", ""),
        (
            "A16",
            "mc_i16_be_gz",
            ", 'Endian', 'big', 'Compressed', true",
        ),
        ("Af32", "mc_f32_pair", ", 'Combined', false"),
        (
            "Af32",
            "mc_f32_pair_be_gz",
            ", 'Combined', false, 'Endian', 'big', 'Compressed', true",
        ),
        ("Af64", "mc_f64_be", ", 'Endian', 'big'"),
        ("Ac", "mc_c128_le", ""),
        (
            "Ac",
            "mc_c128_be_gz",
            ", 'Endian', 'big', 'Compressed', true",
        ),
    ] {
        exec(&mut e, &format!("niftiwrite({var}, '{name}'{opts});"));
        exec(&mut e, &format!("B = niftiread('{name}');"));
        yes(
            &mut e,
            &format!("isequal(B, {var}) && strcmp(class(B), class({var}))"),
        );
    }

    // Packed DT_BINARY (bitpix == 1) with non-multiple-of-8 voxel count (19 voxels -> 3 bytes).
    let base = fs::read(dir.path().join("mc_i16_le.nii")).unwrap();
    let mut bin_file = base[..352].to_vec();
    for (k, d) in [2i16, 19, 1, 1, 1, 1, 1, 1].iter().enumerate() {
        bin_file[40 + 2 * k..42 + 2 * k].copy_from_slice(&d.to_le_bytes());
    }
    bin_file[70..72].copy_from_slice(&1i16.to_le_bytes()); // DT_BINARY
    bin_file[72..74].copy_from_slice(&1i16.to_le_bytes()); // bitpix = 1
    let packed_bytes = [0b1011_0100u8, 0b0101_1010u8, 0b0000_0101u8];
    bin_file.extend_from_slice(&packed_bytes);
    fs::write(dir.path().join("packed.nii"), &bin_file).unwrap();
    exec(&mut e, "L = niftiread('packed.nii');");
    assert_eq!(text(&mut e, "class(L)"), "logical");
    assert_eq!(values(&mut e, "size(L)"), [19., 1.]);
    let want_bits: Vec<f64> = (0..19)
        .map(|i| f64::from((packed_bytes[i / 8] >> (i % 8)) & 1))
        .collect();
    assert_eq!(values(&mut e, "L(:)"), want_bits);

    // Multi-chunk RGBA32 (> 64 KiB payload: 64x64x6 = 24,576 voxels -> 98,304 bytes).
    let mut rgba_file = base[..352].to_vec();
    for (k, d) in [3i16, 64, 64, 6, 1, 1, 1, 1].iter().enumerate() {
        rgba_file[40 + 2 * k..42 + 2 * k].copy_from_slice(&d.to_le_bytes());
    }
    rgba_file[70..72].copy_from_slice(&2304i16.to_le_bytes()); // DT_RGBA32
    rgba_file[72..74].copy_from_slice(&32i16.to_le_bytes());
    let n_vox = 64 * 64 * 6usize;
    rgba_file.reserve(n_vox * 4);
    for i in 0..n_vox {
        rgba_file.push((i % 251) as u8);
        rgba_file.push(((i * 3 + 7) % 251) as u8);
        rgba_file.push(((i * 5 + 13) % 251) as u8);
        rgba_file.push(((i * 7 + 19) % 251) as u8);
    }
    fs::write(dir.path().join("rgba_big.nii"), &rgba_file).unwrap();
    exec(&mut e, "R = niftiread('rgba_big.nii');");
    assert_eq!(text(&mut e, "class(R)"), "uint8");
    assert_eq!(values(&mut e, "size(R)"), [64., 64., 6., 4.]);
    exec(
        &mut e,
        "iv = reshape(0:24575, 64, 64, 6); \
         ok_rgba = isequal(R(:,:,:,1), uint8(mod(iv, 251))) && \
                   isequal(R(:,:,:,2), uint8(mod(iv*3 + 7, 251))) && \
                   isequal(R(:,:,:,3), uint8(mod(iv*5 + 13, 251))) && \
                   isequal(R(:,:,:,4), uint8(mod(iv*7 + 19, 251)));",
    );
    yes(&mut e, "ok_rgba");
}
