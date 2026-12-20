//! References: MIL-STD-2500C (1 May 2006), tables A-1/A-3/A-3(A),
//! legacy fields in MIL-STD-2500A (1 October 1998), NumPy 2.5.4.
//! Reproduce: tool/ref-python.sh tool/refs/image/image_nitf.py.
//! DICOM positives reuse the project's independent PS3.10 fixtures.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::{fs, path::Path};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const NITF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/image/nitf");

fn quote(p: impl AsRef<Path>) -> String {
    p.as_ref().to_string_lossy().replace('\'', "''")
}
fn file(name: &str) -> String {
    quote(Path::new(NITF).join(name))
}
fn exec(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}: {err}"));
}
fn nums(e: &mut Engine, s: &str) -> Vec<f64> {
    exec(e, &format!("check_n=double({s});"));
    e.variables["check_n"].data().to_vec()
}
fn text(e: &mut Engine, s: &str) -> String {
    exec(e, &format!("check_t={s};"));
    match e.array("check_t").unwrap() {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        x => panic!("expected text: {x:?}"),
    }
}
fn error(e: &mut Engine, s: &str, contains: &str) {
    let err = e.execute(s).expect_err(s);
    assert!(err.contains(contains), "{s}: {err}; expected {contains}");
}
fn expected() -> Json {
    serde_json::from_str(include_str!("fixtures/image/nitf/expected.json")).unwrap()
}
fn values(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

#[test]
fn mil_std_2500c_all_modes_classes_and_masks_numpy() {
    let mut e = Engine::default();
    for (name, j) in expected().as_object().unwrap() {
        if name.starts_with("compressed_") {
            continue;
        }
        let idx = if name == "multiple.ntf" { ",2" } else { "" };
        exec(&mut e, &format!("X=nitfread('{}'{idx});", file(name)));
        assert_eq!(
            text(&mut e, "class(X)"),
            j["class"].as_str().unwrap(),
            "{name}"
        );
        let mut shape = values(&j["shape"]);
        while shape.len() > 2 && shape.last() == Some(&1.) {
            shape.pop();
        }
        assert_eq!(nums(&mut e, "size(X)"), shape, "{name}");
        assert_eq!(nums(&mut e, "X(:)"), values(&j["values"]), "{name}");
    }
}

#[test]
fn mil_std_pixelregion_every_mode_and_class_numpy() {
    let mut e = Engine::default();
    for (name, j) in expected().as_object().unwrap() {
        if name.starts_with("compressed_") || name == "multiple.ntf" {
            continue;
        }
        exec(
            &mut e,
            &format!(
                "X=nitfread('{}','pIxElReGiOn',{{uint16([2 2 5]),[2 3 7]}});",
                file(name)
            ),
        );
        let all = values(&j["values"]);
        let bands = j["shape"][2].as_u64().unwrap() as usize;
        let mut want = vec![];
        for b in 0..bands {
            for c in [1, 4] {
                for r in [1, 3] {
                    want.push(all[r + 5 * (c + 7 * b)]);
                }
            }
        }
        assert_eq!(nums(&mut e, "X(:)"), want, "{name}");
        let shape = if bands == 1 {
            vec![2., 2.]
        } else {
            vec![2., 2., bands as f64]
        };
        assert_eq!(nums(&mut e, "size(X)"), shape, "{name}");
    }
    exec(
        &mut e,
        &format!(
            "X=nitfread('{}',2,'PixelRegion',{{[5 5],[7 7]}});",
            file("multiple.ntf")
        ),
    );
    let refs = expected();
    let all = values(&refs["multiple.ntf"]["values"]);
    assert_eq!(nums(&mut e, "X(:)"), [all[34], all[69], all[104]]);
    exec(
        &mut e,
        &format!(
            "X=nitfread('{}','PixelRegion',{{[1 2],[1 3]}});",
            file("B_INT8.ntf")
        ),
    );
    assert_eq!(nums(&mut e, "size(X)"), [2., 3., 3.]);
}

#[test]
fn mil_std_header_metadata_and_segment_directory() {
    let mut e = Engine::default();
    exec(&mut e, &format!("i=nitfinfo('{}');", file("metadata.ntf")));
    for (expr, want) in [
        ("i.FHDR", "NITF"),
        ("i.FVER", "02.10"),
        ("i.FileTitle", "reference NITF"),
        ("i.FormatVersion", "2.1"),
        ("i.FileHeaderMetadata.OriginatingStationID", "MATRUST"),
        ("i.ImageSubheaderMetadata(1).ImageCompression", "NC"),
        ("i.ImageSubheaderMetadata(1).ImageMode", "B"),
        ("i.ImageSubheaderMetadata(1).PixelValueType", "INT"),
        (
            "i.ImageSubheaderMetadata(1).ImageComments",
            "fixture comment",
        ),
        (
            "i.ImageSubheaderMetadata(1).IGEOLO",
            "010000N0020000E010000N0020000E010000N0020000E010000N0020000E",
        ),
    ] {
        assert_eq!(text(&mut e, expr), want, "{expr}");
    }
    for (expr, want) in [
        ("i.NumberOfImageSegments", 1.),
        ("i.NumberOfGraphicSegments", 1.),
        ("i.NumberOfTextSegments", 1.),
        ("i.NumberOfDataExtensionSegments", 1.),
        ("i.ImageSubheaderMetadata(1).NumberOfRows", 5.),
        ("i.ImageSubheaderMetadata(1).NumberOfColumns", 7.),
        ("i.ImageSubheaderMetadata(1).NumberOfBands", 10.),
        ("i.ImageSubheaderMetadata(1).NumberOfBitsPerPixel", 8.),
        ("i.GraphicsSubheaderMetadata(1).SubheaderLength", 258.),
        ("i.GraphicsSubheaderMetadata(1).DataLength", 3.),
        ("i.TextSubheaderMetadata(1).SubheaderLength", 282.),
        ("i.TextSubheaderMetadata(1).DataLength", 11.),
        ("i.DataExtensionSubheaderMetadata(1).SubheaderLength", 200.),
        ("i.DataExtensionSubheaderMetadata(1).DataLength", 10.),
    ] {
        assert_eq!(nums(&mut e, expr), [want], "{expr}");
    }
    assert_eq!(
        nums(&mut e, "i.FileSize"),
        [fs::metadata(Path::new(NITF).join("metadata.ntf"))
            .unwrap()
            .len() as f64]
    );
    assert_eq!(
        nums(
            &mut e,
            "i.ImageSubheaderMetadata(1).BandMetadata(1).LookupTables"
        ),
        [1., 2., 3.]
    );
    assert_eq!(
        nums(
            &mut e,
            "i.ImageSubheaderMetadata(1).DataOffset == i.ImageSubheaderMetadata(1).SubheaderOffset+i.ImageSubheaderMetadata(1).SubheaderLength"
        ),
        [1.]
    );
    exec(&mut e, &format!("i=nitfinfo('{}');", file("multiple.ntf")));
    assert_eq!(nums(&mut e, "i.NumberOfImageSegments"), [2.]);
    assert_eq!(
        text(&mut e, "i.ImageSubheaderMetadata(2).PixelValueType"),
        "SI"
    );
    exec(&mut e, &format!("i=nitfinfo('{}');", file("legacy20.ntf")));
    assert_eq!(text(&mut e, "i.FSDEVT"), "legacy declassification event");
    assert_eq!(
        text(&mut e, "i.ImageSubheaderMetadata(1).ISDEVT"),
        "legacy declassification event"
    );
    exec(&mut e, &format!("i=nitfinfo('{}');", file("empty.ntf")));
    assert_eq!(nums(&mut e, "numel(i.ImageSubheaderMetadata)"), [0.]);
    // BCS/ECS field codes are not UTF-8: preserve an extended byte in titles.
    let dir = tempfile::Builder::new()
        .prefix("matrust-nitf-text-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let p = dir.path().join("text.ntf");
    let mut b = fs::read(Path::new(NITF).join("B_INT8.ntf")).unwrap();
    b[39..119].fill(b' ');
    b[39..43].copy_from_slice(b"caf\xe9");
    fs::write(&p, b).unwrap();
    exec(&mut e, &format!("i=nitfinfo('{}');", quote(&p)));
    assert_eq!(text(&mut e, "i.FileTitle"), "caf\u{e9}");
}

#[test]
fn isnitf_fhdr_fver_logical_and_version_outputs() {
    let mut e = Engine::default();
    for (name, want) in [
        ("B_INT8.ntf", "2.1"),
        ("legacy20.ntf", "2.0"),
        ("nsif.ntf", "1.0"),
    ] {
        exec(&mut e, &format!("[tf,v]=isnitf('{}');", file(name)));
        assert_eq!(nums(&mut e, "tf"), [1.]);
        assert_eq!(text(&mut e, "class(tf)"), "logical");
        assert_eq!(text(&mut e, "v"), want);
        assert_eq!(
            nums(&mut e, &format!("isnitf(string('{}'))", file(name))),
            [1.]
        );
    }
    let dir = tempfile::Builder::new()
        .prefix("matrust-nitf-magic-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    for (n, bytes, yes, v) in [
        ("header", b"NITF02.10".as_slice(), 1., "2.1"),
        ("old", b"NITF01.10".as_slice(), 0., "UNK"),
        ("short", b"NITF02.1".as_slice(), 0., "UNK"),
        ("wrong", b"NSIF02.10".as_slice(), 0., "UNK"),
        ("empty", b"".as_slice(), 0., "UNK"),
    ] {
        let p = dir.path().join(n);
        fs::write(&p, bytes).unwrap();
        exec(&mut e, &format!("[tf,v]=isnitf('{}');", quote(&p)));
        assert_eq!(nums(&mut e, "tf"), [yes]);
        assert_eq!(text(&mut e, "v"), v);
    }
    exec(
        &mut e,
        &format!(
            "[tf,v]=isnitf('{}');",
            quote(Path::new(ROOT).join("image/hdr_exif_1.png"))
        ),
    );
    assert_eq!(nums(&mut e, "tf"), [0.]);
    assert_eq!(text(&mut e, "v"), "UNK");
}

#[test]
fn isdicom_part10_existing_fixtures_png_and_headerless_fallback() {
    let mut e = Engine::default();
    for name in [
        "dicom/explicit_le_defined.dcm",
        "dicom/frames_rgb_u8_f1_pc1_explicit_le.dcm",
        "apps/dicom/gradient_4x4.dcm",
    ] {
        assert_eq!(
            nums(
                &mut e,
                &format!("isdicom('{}')", quote(Path::new(ROOT).join(name)))
            ),
            [1.]
        );
    }
    assert_eq!(
        nums(
            &mut e,
            &format!(
                "isdicom('{}')",
                quote(Path::new(ROOT).join("image/hdr_exif_1.png"))
            )
        ),
        [0.]
    );
    assert_eq!(
        nums(&mut e, &format!("isdicom('{}')", file("B_INT8.ntf"))),
        [0.]
    );
    let dir = tempfile::Builder::new()
        .prefix("matrust-isdicom-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let raw = fs::read(Path::new(ROOT).join("dicom/explicit_le_defined.dcm")).unwrap();
    let p = dir.path().join("headerless.dcm");
    fs::write(&p, &raw[132..]).unwrap();
    assert_eq!(nums(&mut e, &format!("isdicom('{}')", quote(&p))), [0.]);
    fs::write(&p, [vec![0; 128], b"DICM".to_vec()].concat()).unwrap();
    assert_eq!(nums(&mut e, &format!("isdicom('{}')", quote(&p))), [1.]);
    fs::write(&p, b"DICM").unwrap();
    assert_eq!(nums(&mut e, &format!("isdicom('{}')", quote(&p))), [0.]);
}

#[test]
fn nitf_compressed_errors_name_ic_and_metadata_remains_readable() {
    let mut e = Engine::default();
    for ic in ["C3", "C8", "M3", "C4"] {
        let p = file(&format!("compressed_{ic}.ntf"));
        error(&mut e, &format!("nitfread('{p}')"), &format!("IC={ic}"));
        exec(&mut e, &format!("i=nitfinfo('{p}');"));
        assert_eq!(text(&mut e, "i.ImageSubheaderMetadata(1).IC"), ic);
    }
}

#[test]
fn nitf_errors_and_malformed_file_ranges() {
    let mut e = Engine::default();
    let p = file("B_INT8.ntf");
    for (src, want) in [
        ("isnitf()".into(), "one filename"),
        ("nitfinfo(1)".into(), "filename"),
        ("nitfread()".into(), "nitfread(filename"),
        (format!("nitfread('{p}',0)"), "positive integer"),
        (format!("nitfread('{p}',1.2)"), "positive integer"),
        (format!("nitfread('{p}',2)"), "exceeds"),
        (
            format!("nitfread('{p}','Bands',{{[1 2],[1 2]}})"),
            "unknown option",
        ),
        (
            format!("nitfread('{p}','PixelRegion',{{[1 0 5],[1 7]}})"),
            "positive integers",
        ),
        (
            format!("nitfread('{p}','PixelRegion',{{[1 6],[1 7]}})"),
            "outside",
        ),
        (
            format!("nitfread('{p}','PixelRegion',{{[4 2],[1 7]}})"),
            "outside",
        ),
        (
            format!("nitfread('{p}','PixelRegion',{{1,[1 2]}})"),
            "vectors",
        ),
        (
            format!("nitfread('{p}','PixelRegion',{{[1 2];[1 2]}})"),
            "1-by-2",
        ),
        (format!("[x,y]=nitfinfo('{p}')"), "too many output"),
        (format!("[x,y,z]=isnitf('{p}')"), "too many output"),
        (format!("nitfread('{}')", file("empty.ntf")), "exceeds"),
    ] {
        error(&mut e, &src, want);
    }
    let dir = tempfile::Builder::new()
        .prefix("matrust-nitf-bad-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let bad = dir.path().join("bad.ntf");
    let quoted = quote(&bad);
    error(&mut e, &format!("isnitf('{quoted}')"), "unable to open");
    error(
        &mut e,
        &format!("isdicom('{}')", quote(dir.path())),
        "regular file",
    );
    let original = fs::read(Path::new(NITF).join("B_INT8.ntf")).unwrap();
    for (offset, replacement, want) in [
        (0, b"NITF01.10".as_slice(), "unsupported FHDR/FVER"),
        (342, b"000000000001".as_slice(), "FL file length"),
        (354, b"000001".as_slice(), "header length"),
        (363, b"999999".as_slice(), "segment lengths"),
        (360, b"x01".as_slice(), "NUMI"),
    ] {
        let mut b = original.clone();
        b[offset..offset + replacement.len()].copy_from_slice(replacement);
        fs::write(&bad, b).unwrap();
        error(&mut e, &format!("nitfread('{quoted}')"), want);
    }
    let hl = std::str::from_utf8(&original[354..360])
        .unwrap()
        .parse::<usize>()
        .unwrap();
    {
        let (token, repl, want) = (b"INT".as_slice(), b"XYZ".as_slice(), "PVTYPE=XYZ");
        let at = original[hl..]
            .windows(token.len())
            .position(|x| x == token)
            .unwrap()
            + hl;
        let mut b = original.clone();
        b[at..at + repl.len()].copy_from_slice(repl);
        fs::write(&bad, b).unwrap();
        error(&mut e, &format!("nitfread('{quoted}')"), want);
    }
    let mut b = fs::read(Path::new(NITF).join("NM_B_SI16.ntf")).unwrap();
    let h = std::str::from_utf8(&b[354..360])
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let sub = std::str::from_utf8(&b[363..369])
        .unwrap()
        .parse::<usize>()
        .unwrap();
    b[h + sub..h + sub + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(&bad, b).unwrap();
    error(&mut e, &format!("nitfread('{quoted}')"), "IMDATOFF");
}

#[test]
fn nitf_bounds_output_block_and_metadata_before_allocation() {
    use matrust::engine::Limits;
    let dir = tempfile::Builder::new()
        .prefix("matrust-nitf-limits-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let p = dir.path().join("huge.ntf");
    let mut b = fs::read(Path::new(NITF).join("unblocked.ntf")).unwrap();
    let hl = std::str::from_utf8(&b[354..360])
        .unwrap()
        .parse::<usize>()
        .unwrap();
    // A-3: NROWS starts 333 bytes into a 2.1 image subheader.
    b[hl + 333..hl + 341].copy_from_slice(b"99999999");
    fs::write(&p, b).unwrap();
    let mut e = Engine::default();
    error(
        &mut e,
        &format!("nitfread('{}')", quote(&p)),
        "element limit",
    );
    // A tiny requested output must still bound its physical storage block.
    error(
        &mut e,
        &format!("nitfread('{}','PixelRegion',{{[1 1],[1 1]}})", quote(&p)),
        "workspace limit",
    );
    let mut limits = Limits::browser();
    limits.memory_bytes = 32 * 1024;
    let mut e = Engine::with_limits(limits);
    error(
        &mut e,
        &format!("nitfinfo('{}')", file("metadata.ntf")),
        "metadata exceeds workspace",
    );
}
