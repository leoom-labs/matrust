//! Reference: tool/refs/image/image_icc.py, ICC.1:2010 layouts independently
//! parsed by Python struct + NumPy; IDs from hashlib.md5. Never MATLAB.
use matrust::Engine;
use serde_json::Value as Json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/image/icc")
}
fn reference() -> Json {
    serde_json::from_str(include_str!("fixtures/image/icc/expected.json")).unwrap()
}
fn quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "''"))
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(".crew")
            .join(format!(
                "icc-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn file(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn run(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}\n{err}"));
}
fn values(e: &mut Engine, s: &str) -> Vec<f64> {
    run(e, &format!("actual__=double({s});"));
    e.variables["actual__"].data().to_vec()
}
fn close(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len());
    for (j, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!((a - b).abs() < 1e-12, "index {j}: {a} != {b}");
    }
}
fn list(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn colmajor(j: &Json) -> Vec<f64> {
    let rows = j.as_array().unwrap();
    (0..rows[0].as_array().unwrap().len())
        .flat_map(|c| rows.iter().map(move |r| r[c].as_f64().unwrap()))
        .collect()
}
fn tag<'a>(j: &'a Json, sig: &str) -> &'a Json {
    j["tags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["signature"] == sig)
        .unwrap()
}
fn load(version: usize) -> Engine {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "P=iccread({});",
            quote(&fixtures().join(format!("v{version}.icc")))
        ),
    );
    e
}

#[test]
fn iccread_v2_fields_numpy_struct_reference() {
    // Reference: NumPy big-endian fixed-point arrays + struct header parser.
    let all = reference();
    let j = &all["v2"];
    let mut e = load(2);
    close(&values(&mut e, "P.Header.Version"), &[2.1]);
    close(
        &values(&mut e, "P.Header.ProfileSize"),
        &[j["size"].as_f64().unwrap()],
    );
    close(
        &values(&mut e, "P.Header.CreationDate"),
        &[2026., 12., 4., 12., 34., 56.],
    );
    assert_eq!(
        values(
            &mut e,
            "strcmp(P.Header.ColorSpace,'RGB') & strcmp(P.Header.DeviceClass,'mntr') & strcmp(P.Header.ConnectionSpace,'XYZ')"
        ),
        [1.]
    );
    assert_eq!(
        values(
            &mut e,
            "strcmp(P.Description.String,'Test sRGB v2') & strcmp(P.Copyright,'Test fixture - public domain')"
        ),
        [1.]
    );
    for (sig, field) in [
        ("wtpt", "MediaWhitePoint"),
        ("rXYZ", "MatTRC.RedColorant"),
        ("gXYZ", "MatTRC.GreenColorant"),
        ("bXYZ", "MatTRC.BlueColorant"),
    ] {
        close(
            &values(&mut e, &format!("P.{field}")),
            &colmajor(&tag(j, sig)["values"]),
        );
    }
    for (sig, field) in [
        ("rTRC", "RedTRC"),
        ("gTRC", "GreenTRC"),
        ("bTRC", "BlueTRC"),
    ] {
        close(
            &values(&mut e, &format!("P.MatTRC.{field}")),
            &list(&tag(j, sig)["values"]),
        );
    }
    assert_eq!(
        values(
            &mut e,
            "isa(P.MatTRC.BlueTRC,'uint16') & isa(P.PrivateTags{1,2},'uint8') & strcmp(P.PrivateTags{1,1},'test')"
        ),
        [1.]
    );
    assert_eq!(values(&mut e, "strcmp(P.PrivateTags{2,1},'zz  ')"), [1.]);
    close(
        &values(&mut e, "P.PrivateTags{1,2}"),
        &list(&tag(j, "test")["raw"]),
    );
    for (i, t) in j["tags"].as_array().unwrap().iter().enumerate() {
        let sig = t["signature"].as_str().unwrap();
        assert_eq!(
            values(
                &mut e,
                &format!("strcmp(P.TagTable{{{},1}},'{sig}')", i + 1)
            ),
            [1.]
        );
        close(
            &values(
                &mut e,
                &format!("[P.TagTable{{{},2}},P.TagTable{{{},3}}]", i + 1, i + 1),
            ),
            &[t["offset"].as_f64().unwrap(), t["size"].as_f64().unwrap()],
        );
    }
    assert_eq!(
        values(
            &mut e,
            &format!("strcmp(P.Filename,{})", quote(&fixtures().join("v2.icc")))
        ),
        [1.]
    );
    close(
        &values(&mut e, "P.ChromaticAdaptation"),
        &values(&mut load(2), "P.AToB0.Matrix"),
    );
}
#[test]
fn iccread_lut8_lut16_numpy_reference() {
    // Reference: NumPy reshapes of channel-major 1-D tables/interleaved CLUT.
    let all = reference();
    let mut e = load(2);
    for (sig, field) in [("A2B0", "AToB0"), ("B2A0", "BToA0")] {
        let t = tag(&all["v2"], sig);
        for (key, name) in [
            ("matrix", "Matrix"),
            ("input", "InputTable"),
            ("clut", "CLUT"),
            ("output", "OutputTable"),
        ] {
            close(
                &values(&mut e, &format!("P.{field}.{name}")),
                &colmajor(&t[key]),
            );
        }
        assert_eq!(
            values(
                &mut e,
                &format!(
                    "P.{field}.InputChannels==3 & P.{field}.OutputChannels==3 & P.{field}.GridPoints==2"
                )
            ),
            [1.]
        );
    }
    assert_eq!(
        values(
            &mut e,
            "isa(P.AToB0.CLUT,'uint8') & isa(P.BToA0.CLUT,'uint16')"
        ),
        [1.]
    );
}
#[test]
fn iccread_v4_parametric_mab_mba_numpy_reference() {
    // Reference: NumPy s15Fixed16 parser, struct multi-stage offsets/UTF-16BE.
    let all = reference();
    let j = &all["v4"];
    let mut e = load(4);
    assert_eq!(
        values(
            &mut e,
            "strcmp(P.Description.String,'Test sRGB v4') & strcmp(P.Description.Strings{1},'Profil café') & strcmp(P.Copyright,'Reference © 2026')"
        ),
        [1.]
    );
    close(&values(&mut e, "P.Header.Version"), &[4.3]);
    for (sig, field, f) in [
        ("rTRC", "RedTRC", 0.),
        ("gTRC", "GreenTRC", 3.),
        ("bTRC", "BlueTRC", 4.),
    ] {
        close(
            &values(&mut e, &format!("P.MatTRC.{field}.FunctionType")),
            &[f],
        );
        close(
            &values(&mut e, &format!("P.MatTRC.{field}.Parameters")),
            &list(&tag(j, sig)["values"]),
        );
    }
    for (sig, field) in [("A2B0", "AToB0"), ("B2A0", "BToA0")] {
        let t = tag(j, sig);
        close(
            &values(&mut e, &format!("P.{field}.Matrix")),
            &colmajor(&t["matrix"]),
        );
        close(
            &values(&mut e, &format!("P.{field}.MatrixOffsets")),
            &list(&t["matrix_offsets"]),
        );
        close(
            &values(&mut e, &format!("P.{field}.CLUT.Table")),
            &colmajor(&t["clut"]),
        );
        close(
            &values(&mut e, &format!("P.{field}.CLUT.GridPoints")),
            &[2., 2., 2.],
        );
        for k in 0..3 {
            close(
                &values(
                    &mut e,
                    &format!("P.{field}.BCurves{{{}}}.Parameters", k + 1),
                ),
                &list(&t["b_parameters"][k]),
            );
        }
        close(
            &values(&mut e, &format!("P.{field}.MCurves{{1}}.FunctionType")),
            &[1.],
        );
        close(
            &values(&mut e, &format!("P.{field}.ACurves{{1}}.FunctionType")),
            &[2.],
        );
    }
}
#[test]
fn iccread_optional_multi_stages_icc_struct_reference() {
    // Reference: ICC.1:2010 10.10/10.11 permitted combinations, independent
    // struct fixture builder and hashlib IDs for each optional-stage form.
    let t = Temp::new();
    for mode in 0..3 {
        let mut e = Engine::default();
        let dest = t.file("stages.icc");
        run(
            &mut e,
            &format!(
                "P=iccread({});Q=iccwrite(P,{});",
                quote(&fixtures().join(format!("v4-stages-{mode}.icc"))),
                quote(&dest)
            ),
        );
        assert_eq!(values(&mut e, "isicc(P) & isicc(Q)"), [1.]);
        for field in ["AToB0", "BToA0"] {
            assert_eq!(
                values(
                    &mut e,
                    &format!("isfield(P.{field},'Matrix') & isfield(P.{field},'MCurves')")
                ),
                [if mode == 1 { 1. } else { 0. }]
            );
            assert_eq!(
                values(
                    &mut e,
                    &format!("isfield(P.{field},'CLUT') & isfield(P.{field},'ACurves')")
                ),
                [if mode == 2 { 1. } else { 0. }]
            );
            assert_eq!(values(&mut e, &format!("numel(P.{field}.BCurves)")), [3.]);
        }
        assert_eq!(
            fs::read(&dest).unwrap(),
            fs::read(fixtures().join(format!("v4-stages-{mode}-written.icc"))).unwrap()
        );
    }
}
#[test]
fn iccwrite_roundtrip_and_description_edits_hashlib_reference() {
    // Reference: independent byte builder + hashlib.md5 ICC zero ranges.
    let t = Temp::new();
    let all = reference();
    for version in [2, 4] {
        let mut e = load(version);
        let dest = t.file(&format!("write-{version}.icc"));
        let second = t.file(&format!("second-{version}.icc"));
        run(
            &mut e,
            &format!(
                "Q=iccwrite(P,{});R=iccread({});S=iccwrite(R,{});",
                quote(&dest),
                quote(&dest),
                quote(&second)
            ),
        );
        let expected = fs::read(fixtures().join(format!("v{version}-written.icc"))).unwrap();
        assert_eq!(
            fs::read(&dest).unwrap(),
            expected,
            "v{version} canonical byte roundtrip"
        );
        assert_eq!(
            fs::read(&second).unwrap(),
            expected,
            "v{version} second read/write"
        );
        close(
            &values(&mut e, "Q.Header.ProfileID"),
            &list(&all[format!("v{version}")]["id"]),
        );
        assert_eq!(
            values(
                &mut e,
                &format!(
                    "strcmp(Q.Filename,{}) & isequal(Q,R) & isicc(Q)",
                    quote(&dest)
                )
            ),
            [1.]
        );
        // Header.ProfileID and TagTable offsets/sizes are derived, not trusted.
        run(
            &mut e,
            "P.Description.String='Changed reference';P.Header.ProfileSize=1;P.Header.ProfileID=zeros(1,16);P.TagTable{1,2}=0;P.TagTable{1,3}=0;",
        );
        run(&mut e, &format!("Q=iccwrite(P,{});", quote(&dest)));
        assert_eq!(
            fs::read(&dest).unwrap(),
            fs::read(fixtures().join(format!("v{version}-changed.icc"))).unwrap()
        );
        assert_eq!(
            values(
                &mut e,
                "strcmp(Q.Description.String,'Changed reference') & isicc(Q)"
            ),
            [1.]
        );
    }
}
#[test]
fn isicc_required_tags_and_invalid_structures_icc_spec_reference() {
    // Reference: ICC.1:2010 section 8 profile-class required-tag rules.
    let mut e = load(2);
    assert_eq!(values(&mut e, "isicc(P)"), [1.]);
    for expression in [
        "[]",
        "7",
        "'profile'",
        "struct()",
        "rmfield(P,'Header')",
        "rmfield(P,'Copyright')",
        "rmfield(P,'Description')",
        "rmfield(P,'MediaWhitePoint')",
        "rmfield(P,'MatTRC')",
    ] {
        // A stale TagTable referring to removed payload fields is malformed.
        assert_eq!(
            values(&mut e, &format!("isicc({expression})")),
            [0.],
            "{expression}"
        );
    }
    for (field, invalid) in [
        ("Version", "3.0"),
        ("DeviceClass", "'xxxx'"),
        ("ColorSpace", "'FAKE'"),
        ("RenderingIntent", "4"),
        ("Signature", "'bad!'"),
        ("CreationDate", "[2026 13 1 0 0 0]"),
    ] {
        run(&mut e, &format!("Q=P;Q.Header.{field}={invalid};"));
        assert_eq!(values(&mut e, "isicc(Q)"), [0.], "{field}");
    }
    run(&mut e, "Q=P;Q.MatTRC.GreenTRC=-2;");
    assert_eq!(values(&mut e, "isicc(Q)"), [0.]);
    run(&mut e, "Q=P;Q.Header=rmfield(Q.Header,'Version');");
    assert_eq!(values(&mut e, "isicc(Q)"), [0.]);
    let t = Temp::new();
    let dest = t.file("keep.icc");
    fs::write(&dest, b"keep existing data").unwrap();
    assert!(
        e.execute(&format!("iccwrite(Q,{});", quote(&dest)))
            .is_err()
    );
    assert_eq!(fs::read(dest).unwrap(), b"keep existing data");
}
#[test]
fn iccfind_two_profiles_case_insensitive_doc_reference() {
    // Reference: MathWorks iccfind doc text: Description substring, column cells.
    // The profiles/descriptions themselves come from the NumPy/struct fixture.
    let t = Temp::new();
    fs::copy(fixtures().join("v2.icc"), t.file("a-v2.ICC")).unwrap();
    fs::copy(fixtures().join("v4.icc"), t.file("b-v4.icm")).unwrap();
    fs::write(t.file("broken.icc"), b"invalid").unwrap();
    fs::write(t.file("ignored.txt"), b"ignored").unwrap();
    fs::create_dir(t.file("sub")).unwrap();
    fs::copy(fixtures().join("v2.icc"), t.file("sub/nested.icc")).unwrap();
    let mut e = Engine::default();
    run(&mut e, &format!("[P,D]=iccfind({});", quote(&t.0)));
    assert_eq!(
        values(
            &mut e,
            "isequal(size(P),[2 1]) & isequal(size(D),[2 1]) & strcmp(D{1},'Test sRGB v2') & strcmp(D{2},'Test sRGB v4') & isicc(P{1}) & isicc(P{2})"
        ),
        [1.]
    );
    run(&mut e, &format!("[P,D]=iccfind({},\"sRgB\");", quote(&t.0)));
    assert_eq!(values(&mut e, "numel(P)"), [2.]);
    run(&mut e, &format!("[P,D]=iccfind({},'V4');", quote(&t.0)));
    assert_eq!(
        values(&mut e, "numel(P)==1 & strcmp(D{1},'Test sRGB v4')"),
        [1.]
    );
    run(&mut e, &format!("[P,D]=iccfind({},'absent');", quote(&t.0)));
    assert_eq!(
        values(&mut e, "isequal(size(P),[0 1]) & isequal(size(D),[0 1])"),
        [1.]
    );
    fs::remove_file(t.file("b-v4.icm")).unwrap();
    run(&mut e, &format!("P=iccfind({});", quote(&t.0)));
    assert_eq!(values(&mut e, "numel(P)"), [1.]);
}
#[test]
fn iccread_embedded_tiff_path_search_and_iccroot_doc_reference() {
    // Reference: MathWorks iccread TIFF/path behaviour; TIFF 6.0 IFD layout
    // built by Python struct, ICC payload validated by NumPy.
    for name in ["embedded-le.tif", "embedded-be.tif"] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!("P=iccread({});", quote(&fixtures().join(name))),
        );
        assert_eq!(
            values(
                &mut e,
                "isicc(P) & strcmp(P.Description.String,'Test sRGB v2')"
            ),
            [1.]
        );
    }
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("addpath({});P=iccread('v4.icc');", quote(&fixtures())),
    );
    assert_eq!(values(&mut e, "isicc(P)"), [1.]);
    let root = if cfg!(target_os = "windows") {
        std::env::var_os("SystemRoot").map(PathBuf::from).map(|p| {
            p.join("System32")
                .join("spool")
                .join("drivers")
                .join("color")
        })
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/ColorSync/Profiles"))
    } else {
        Some(PathBuf::from("/usr/share/color/icc"))
    };
    let root = root.filter(|p| p.is_dir()).unwrap_or_default();
    assert_eq!(
        values(&mut e, &format!("strcmp(iccroot(),{})", quote(&root))),
        [1.]
    );
}
#[test]
fn truncated_malformed_bounded_and_cancelled_icc_spec_reference() {
    // Reference: ICC.1:2010 lengths/offsets; struct fixture prefixes are invalid.
    let t = Temp::new();
    let path = t.file("bad.icc");
    let mut e = Engine::default();
    for name in ["v2.icc", "v4.icc", "embedded-le.tif", "embedded-be.tif"] {
        let bytes = fs::read(fixtures().join(name)).unwrap();
        for n in [
            0,
            1,
            7,
            31,
            127,
            128,
            131,
            145,
            bytes.len() / 2,
            bytes.len() - 1,
        ] {
            fs::write(&path, &bytes[..n]).unwrap();
            assert!(
                e.execute(&format!("iccread({});", quote(&path))).is_err(),
                "{name} prefix {n}"
            );
        }
    }
    let original = fs::read(fixtures().join("v4.icc")).unwrap();
    let tagoff = |index: usize| {
        u32::from_be_bytes(
            original[136 + index * 12..140 + index * 12]
                .try_into()
                .unwrap(),
        ) as usize
    };
    for (at, patch) in [
        (36, b"nope".to_vec()),
        (8, vec![5]),
        (128, u32::MAX.to_be_bytes().to_vec()),
        (136, 128u32.to_be_bytes().to_vec()),
        (tagoff(11) + 8, vec![0]),
        (tagoff(11) + 12, u32::MAX.to_be_bytes().to_vec()),
        (tagoff(11) + 28, 0u32.to_be_bytes().to_vec()),
        (tagoff(6) + 8, 99u16.to_be_bytes().to_vec()),
        (tagoff(0) + 24, u32::MAX.to_be_bytes().to_vec()),
    ] {
        let mut b = original.clone();
        b[at..at + patch.len()].copy_from_slice(&patch);
        fs::write(&path, b).unwrap();
        assert!(
            e.execute(&format!("iccread({});", quote(&path))).is_err(),
            "patch at {at}"
        );
    }
    let mut limits = e.limits_active();
    limits.memory_bytes = 1024;
    e.limits_set(limits);
    let err = e
        .execute(&format!("iccread({});", quote(&fixtures().join("v2.icc"))))
        .unwrap_err();
    assert!(err.contains("limit"), "{err}");
    e.limits_set(matrust::engine::Limits::default());
    e.cancellation().store(true, Ordering::Relaxed);
    assert!(e.execute("iccroot();").unwrap_err().contains("cancel"));
    for s in [
        "iccread()",
        "iccread(1)",
        "iccwrite(1)",
        "iccroot(1)",
        "isicc()",
        "iccfind()",
        "[a,b]=iccread('missing.icc')",
        "[a,b,c]=iccfind('.')",
    ] {
        assert!(Engine::default().execute(s).is_err(), "{s}");
    }
}
#[test]
fn icc_help_examples_and_registration() {
    // Reference: documented forms. The file examples build a minimal gray
    // display profile themselves. Its size follows from the ICC.1:2010
    // layouts: header 128 + tag count 4 + 4 entries * 12 = 180; desc
    // (textDescriptionType, 14 characters + NUL) 105, cprt (textType, 12
    // characters + NUL) 21, wtpt (XYZType) 20, kTRC (curveType, one entry) 14,
    // each tag aligned to 4 bytes: 180 + 108 + 24 + 20 + 16 = 348.
    let pages = include_str!("../assets/help/functions.md");
    let shown = [
        ("iccread", "strcmp(ans,'GRAY')"),
        ("iccwrite", "ans==348"),
        ("iccfind", "isequal(descriptions,{'Gray gamma 2.2'})"),
    ];
    for name in ["iccread", "iccwrite", "isicc", "iccfind", "iccroot"] {
        let page = pages
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        let mut n = 0;
        for code in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            // Examples write below pwd: give each one its own task folder.
            let t = Temp::new();
            let mut e = Engine::default();
            e.set_file_directory(&t.0).unwrap();
            run(&mut e, code);
            if let Some((_, check)) = shown.iter().find(|(f, _)| *f == name) {
                assert_eq!(values(&mut e, check), [1.], "{name}: {code}");
            }
            n += 1;
        }
        assert!(n > 0);
        assert_eq!(
            values(
                &mut Engine::default(),
                &format!("exist('{name}','builtin')")
            ),
            [5.]
        );
    }
}

#[test]
fn localized_aliases_are_charged_before_decoding() {
    let t = Temp::new();
    let mut b = fs::read(fixtures().join("v4.icc")).unwrap()[..128].to_vec();
    let n = 256usize;
    let len = 131072usize;
    let off = 168usize;
    let size = 16 + n * 12 + len;
    b.resize(off + size, 0);
    let profile_len = b.len() as u32;
    b[0..4].copy_from_slice(&profile_len.to_be_bytes());
    b[128..132].copy_from_slice(&3u32.to_be_bytes());
    for (i, sig) in [b"desc", b"dmnd", b"dmdd"].iter().enumerate() {
        let at = 132 + i * 12;
        b[at..at + 4].copy_from_slice(*sig);
        b[at + 4..at + 8].copy_from_slice(&(off as u32).to_be_bytes());
        b[at + 8..at + 12].copy_from_slice(&(size as u32).to_be_bytes());
    }
    b[off..off + 4].copy_from_slice(b"mluc");
    b[off + 8..off + 12].copy_from_slice(&(n as u32).to_be_bytes());
    b[off + 12..off + 16].copy_from_slice(&12u32.to_be_bytes());
    for i in 0..n {
        let at = off + 16 + i * 12;
        b[at..at + 4].copy_from_slice(b"enUS");
        b[at + 4..at + 8].copy_from_slice(&(len as u32).to_be_bytes());
        b[at + 8..at + 12].copy_from_slice(&((16 + n * 12) as u32).to_be_bytes());
    }
    let path = t.file("expanded.icc");
    fs::write(&path, b).unwrap();
    let err = Engine::default()
        .execute(&format!("iccread({})", quote(&path)))
        .expect_err("expanded strings must be bounded");
    assert!(err.contains("limit"), "{err}");
}
#[cfg(unix)]
#[test]
fn iccwrite_failure_preserves_existing_file() {
    use std::os::unix::fs::PermissionsExt;
    let t = Temp::new();
    let existing = t.file("existing.icc");
    fs::write(&existing, b"original").unwrap();
    let mut e = load(4);
    fs::set_permissions(&t.0, fs::Permissions::from_mode(0o555)).unwrap();
    let result = e.execute(&format!("iccwrite(P,{})", quote(&existing)));
    fs::set_permissions(&t.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read(existing).unwrap(), b"original");
}
