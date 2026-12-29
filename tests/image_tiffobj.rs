//! Tiff object, read side: constants, tags, strips, tiles, directories, the
//! RGBA interface and errors.
//! References (tool/refs/image/image_tiffobj.py, run with tool/ref-python.sh):
//! fixtures written by tifffile 2026.10.15 (uncompressed, Deflate, predictor 2,
//! tiles, separate planes, SubIFDs, BigTIFF, big-endian) and by Pillow 13.0.0
//! with LibTIFF 4.7.2 (LZW, PackBits, floating-point predictor); the pixel
//! values are closed formulas rebuilt here, tag values are those tifffile
//! reads back, and the RGBA results of 8-bit images are OpenCV 5.1.0 output
//! (LibTIFF TIFFReadRGBAStrip/Tile). Constant values: TIFF 6.0 specification.
//! Never MATLAB.
use matrust::{Array, Engine};
use serde_json::Value as Json;
use std::{
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/image/image_tiffobj"
);

fn quote(p: impl AsRef<Path>) -> String {
    p.as_ref().to_string_lossy().replace('\'', "''")
}
fn file(name: &str) -> String {
    quote(Path::new(DIR).join(name))
}
fn exec(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}: {err}"));
}
/// An engine with `t = Tiff(<fixture>)`.
fn open(name: &str) -> Engine {
    let mut e = Engine::default();
    exec(&mut e, &format!("t=Tiff('{}');", file(name)));
    e
}
fn nums(e: &mut Engine, s: &str) -> Vec<f64> {
    exec(e, &format!("check_n=double({s});"));
    e.variables["check_n"].data().to_vec()
}
/// Runs the statements before the last "; " and checks that the expression
/// after it is true.
fn holds(e: &mut Engine, s: &str) {
    let expression = match s.rsplit_once("; ") {
        Some((setup, expression)) => {
            exec(e, &format!("{setup};"));
            expression
        }
        None => s,
    };
    assert_eq!(nums(e, &format!("isequal({expression},true)")), [1.], "{s}");
}
fn text(e: &mut Engine, s: &str) -> String {
    exec(e, &format!("check_t=char({s});"));
    match e.array("check_t").unwrap() {
        Array::Character(c) => String::from_utf16_lossy(c.units()),
        x => panic!("expected text: {x:?}"),
    }
}
fn error(e: &mut Engine, s: &str, contains: &str) {
    let err = e.execute(s).expect_err(s);
    assert!(err.contains(contains), "{s}: {err}; expected {contains}");
}
fn reference() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_tiffobj/reference.json")).unwrap()
}
fn values(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap_or_else(|| panic!("not a list: {j}"))
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

// Zero-based row and column grids, and the pixel formulas of the reference script.
fn rows(h: usize, w: usize) -> String {
    format!("repmat((0:{})',1,{w})", h - 1)
}
fn cols(h: usize, w: usize) -> String {
    format!("repmat(0:{},{h},1)", w - 1)
}
fn planes(n: usize, f: impl Fn(usize) -> String) -> String {
    format!("cat(3,{})", (0..n).map(f).collect::<Vec<_>>().join(","))
}
fn gray8(h: usize, w: usize) -> String {
    format!("uint8(mod(7*{}+13*{},256))", rows(h, w), cols(h, w))
}
fn rgb16(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    planes(3, |k| {
        format!("uint16(mod(1000*{r}+37*{c}+21001*{k}+{r}.*{c},65536))")
    })
}
fn int16_planes(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    planes(3, |k| {
        format!("int16(mod({r}*311+{c}*127+{k}*5003,65536)-32768)")
    })
}
fn float32(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    format!("single({r}*0.25-{c}*1.5+0.125*{r}.*{c})")
}
fn noise8(h: usize, w: usize, n: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    planes(n, |k| {
        format!("uint8(mod({r}.*{r}*31+{c}.*{c}*17+{k}*101+floor({r}.*{c}/3)*7+{r}*13+{c},251))")
    })
}
fn runs8(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    format!(
        "uint8((mod(floor({r}/4)+floor({c}/9),2)==0).*mod({r}*5,256)+(mod(floor({r}/4)+floor({c}/9),2)~=0).*mod({r}.*{c},256))"
    )
}
fn gray16(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    format!("uint16(mod({r}*2221+{c}*733+{r}.*{c}*3,65536))")
}
fn rgba8(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    planes(4, |k| {
        format!("uint8(mod({r}*29+{c}*53+{k}*71+{r}.*{c},256))")
    })
}
fn bilevel(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    format!("(mod({r}*3+{c}*5+{r}.*{c},7)<3)")
}

/// A little-endian classic TIFF: one directory at offset 8, then `data`.
/// Entries are (tag, type, count, value or offset).
fn tiff(entries: &[(u16, u16, u32, u32)], next: u32, data: &[u8]) -> Vec<u8> {
    let mut b = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
    b.extend((entries.len() as u16).to_le_bytes());
    for &(tag, typ, count, value) in entries {
        b.extend(tag.to_le_bytes());
        b.extend(typ.to_le_bytes());
        b.extend(count.to_le_bytes());
        b.extend(value.to_le_bytes());
    }
    b.extend(next.to_le_bytes());
    assert_eq!(b.len() as u32, data_at(entries.len()));
    b.extend(data);
    b
}
/// Offset of the data that follows a directory of `n` entries.
fn data_at(n: usize) -> u32 {
    (8 + 2 + 12 * n + 4) as u32
}
/// A 2-by-2 uint8 grey image [10 20; 30 40] in one uncompressed strip.
fn tiny(next: u32) -> Vec<u8> {
    let at = data_at(7);
    tiff(
        &[
            (256, 3, 1, 2),
            (257, 3, 1, 2),
            (258, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 4, 1, at),
            (278, 3, 1, 2),
            (279, 4, 1, 4),
        ],
        next,
        &[10, 20, 30, 40],
    )
}
fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> String {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    quote(path)
}

#[test]
fn constant_structures_hold_the_tiff_6_numbers() {
    // TIFF 6.0 specification: tag numbers (section 8 and the tag list of
    // appendix A) and the values of Compression, PhotometricInterpretation,
    // PlanarConfiguration, SampleFormat, ExtraSamples, Orientation, ...
    let mut e = Engine::default();
    for (expr, expected) in [
        ("Tiff.TagID.SubFileType", 254.),
        ("Tiff.TagID.ImageWidth", 256.),
        ("Tiff.TagID.ImageLength", 257.),
        ("Tiff.TagID.BitsPerSample", 258.),
        ("Tiff.TagID.Compression", 259.),
        ("Tiff.TagID.Photometric", 262.),
        ("Tiff.TagID.StripOffsets", 273.),
        ("Tiff.TagID.SamplesPerPixel", 277.),
        ("Tiff.TagID.RowsPerStrip", 278.),
        ("Tiff.TagID.PlanarConfiguration", 284.),
        ("Tiff.TagID.ColorMap", 320.),
        ("Tiff.TagID.TileWidth", 322.),
        ("Tiff.TagID.TileLength", 323.),
        ("Tiff.TagID.SubIFD", 330.),
        ("Tiff.TagID.ExtraSamples", 338.),
        ("Tiff.TagID.SampleFormat", 339.),
        ("Tiff.TagID.YCbCrSubSampling", 530.),
        ("Tiff.TagID.Copyright", 33432.),
        ("Tiff.TagID.ICCProfile", 34675.),
        ("Tiff.Compression.None", 1.),
        ("Tiff.Compression.CCITTFax4", 4.),
        ("Tiff.Compression.LZW", 5.),
        ("Tiff.Compression.JPEG", 7.),
        ("Tiff.Compression.AdobeDeflate", 8.),
        ("Tiff.Compression.PackBits", 32773.),
        ("Tiff.Compression.Deflate", 32946.),
        ("Tiff.Photometric.MinIsWhite", 0.),
        ("Tiff.Photometric.MinIsBlack", 1.),
        ("Tiff.Photometric.RGB", 2.),
        ("Tiff.Photometric.Palette", 3.),
        ("Tiff.Photometric.Mask", 4.),
        ("Tiff.Photometric.Separated", 5.),
        ("Tiff.Photometric.YCbCr", 6.),
        ("Tiff.Photometric.CIELab", 8.),
        ("Tiff.PlanarConfiguration.Chunky", 1.),
        ("Tiff.PlanarConfiguration.Separate", 2.),
        ("Tiff.SampleFormat.UInt", 1.),
        ("Tiff.SampleFormat.Int", 2.),
        ("Tiff.SampleFormat.IEEEFP", 3.),
        ("Tiff.ExtraSamples.Unspecified", 0.),
        ("Tiff.ExtraSamples.AssociatedAlpha", 1.),
        ("Tiff.ExtraSamples.UnassociatedAlpha", 2.),
        ("Tiff.Orientation.TopLeft", 1.),
        ("Tiff.Orientation.BottomLeft", 4.),
        ("Tiff.Orientation.LeftBottom", 8.),
        ("Tiff.ResolutionUnit.None", 1.),
        ("Tiff.ResolutionUnit.Inch", 2.),
        ("Tiff.ResolutionUnit.Centimeter", 3.),
        ("Tiff.SubFileType.Default", 0.),
        ("Tiff.SubFileType.ReducedImage", 1.),
        ("Tiff.SubFileType.Page", 2.),
        ("Tiff.SubFileType.Mask", 4.),
        ("Tiff.Thresholding.BiLevel", 1.),
        ("Tiff.Thresholding.ErrorDiffuse", 3.),
        ("Tiff.InkSet.CMYK", 1.),
        ("Tiff.YCbCrPositioning.Cosited", 2.),
        ("Tiff.Group3Options.FillBits", 4.),
        ("Tiff.JPEGColorMode.RGB", 1.),
    ] {
        assert_eq!(nums(&mut e, expr), [expected], "{expr}");
    }
    // Whole structures, as arguments and through fieldnames.
    holds(
        &mut e,
        "isstruct(Tiff.Compression) && isfield(Tiff.Compression,'LZW')",
    );
    holds(
        &mut e,
        "s=Tiff.SampleFormat; isequal(fieldnames(s),{'UInt';'Int';'IEEEFP'})",
    );
    // The reference page of Tiff.getTagNames prints "74x1 cell" and the first names.
    holds(
        &mut e,
        "n=Tiff.getTagNames(); iscellstr(n) && isequal(size(n),[74 1])",
    );
    holds(
        &mut e,
        "n=Tiff.getTagNames(); isequal(n(1:8)',{'SubFileType','ImageWidth','ImageLength','BitsPerSample','Compression','Photometric','Thresholding','FillOrder'})",
    );
    holds(&mut e, "isequal(fieldnames(Tiff.TagID),Tiff.getTagNames())");
    holds(
        &mut e,
        "n=Tiff.getTagNames(); strcmp(n{30},'TransferFunction')",
    );
    error(
        &mut e,
        "Tiff.NoSuchThing",
        "Unrecognized property or method 'NoSuchThing'",
    );
    error(&mut e, "Tiff.Compression.Zip", "Unrecognized field 'Zip'");
    error(
        &mut e,
        "n=Tiff.getTagNames(1);",
        "Tiff.getTagNames: expected no input arguments",
    );
    // As statements, with the result in ans.
    exec(&mut e, "Tiff.getTagNames();");
    holds(&mut e, "isequal(ans,Tiff.getTagNames())");
    exec(&mut e, "Tiff.Compression.LZW;");
    holds(&mut e, "ans==5");
    // A variable named Tiff is an ordinary variable.
    exec(
        &mut e,
        "Tiff.TagID.ImageWidth=7; q=Tiff.TagID.ImageWidth; clear Tiff",
    );
    assert_eq!(nums(&mut e, "q"), [7.]);
}

#[test]
fn opening_properties_handle_semantics_and_close() {
    let mut e = open("gray8_strips.tif");
    let name = text(&mut e, "t.FileName");
    assert!(name.ends_with("gray8_strips.tif"), "{name}");
    assert!(Path::new(&name).is_absolute(), "{name}");
    assert_eq!(text(&mut e, "class(t)"), "Tiff");
    holds(
        &mut e,
        "isa(t,'Tiff') && isa(t,'handle') && ~isa(t,'struct')",
    );
    holds(&mut e, "isobject(t) && ~isstruct(t) && isvalid(t)");
    // Mode 'r' is the default; a string scalar names the file too.
    exec(
        &mut e,
        &format!(
            "u=Tiff(\"{}\",'r'); v=Tiff('{0}',\"r\");",
            file("gray8_strips.tif")
        ),
    );
    holds(
        &mut e,
        "isequal(read(u),read(t)) && isequal(read(v),read(t))",
    );
    // A copy is the same object: one current directory, one open file.
    exec(
        &mut e,
        &format!("a=Tiff('{}'); b=a; c={{a}};", file("multipage_subifd.tif")),
    );
    exec(&mut e, "nextDirectory(b);");
    assert_eq!(
        nums(
            &mut e,
            "[currentDirectory(a) currentDirectory(b) currentDirectory(c{1})]"
        ),
        [2., 2., 2.]
    );
    exec(&mut e, "close(a);");
    error(&mut e, "read(b)", "read: the Tiff object is closed");
    error(
        &mut e,
        "getTag(c{1},'ImageWidth')",
        "getTag: the Tiff object is closed",
    );
    // Closing again is harmless; the name stays readable.
    exec(&mut e, "close(a); close(b);");
    assert!(text(&mut e, "a.FileName").ends_with("multipage_subifd.tif"));
    // A structure that only looks like the object is not one.
    exec(&mut e, "s=struct('FileName',t.FileName);");
    holds(&mut e, "isstruct(s) && strcmp(class(s),'struct')");
    error(
        &mut e,
        "getTag(s,'ImageWidth')",
        "getTag: the first argument must be a Tiff object",
    );
    // delete invalidates the handle.
    exec(&mut e, "delete(u);");
    holds(&mut e, "~isvalid(u)");
    error(&mut e, "read(u)", "Invalid or deleted object");
}

#[test]
fn tags_of_a_stripped_grey_image_match_tifffile() {
    let j = &reference()["gray8_strips"];
    let mut e = open("gray8_strips.tif");
    for (name, id) in [
        ("ImageWidth", 256),
        ("ImageLength", 257),
        ("BitsPerSample", 258),
        ("Compression", 259),
        ("Photometric", 262),
        ("StripOffsets", 273),
        ("SamplesPerPixel", 277),
        ("RowsPerStrip", 278),
        ("StripByteCounts", 279),
        ("ResolutionUnit", 296),
    ] {
        let expected = match &j[id.to_string()] {
            Json::Array(_) => values(&j[id.to_string()]),
            x => vec![x.as_f64().unwrap()],
        };
        // By name, by number and through Tiff.TagID.
        assert_eq!(
            nums(&mut e, &format!("getTag(t,'{name}')")),
            expected,
            "{name}"
        );
        assert_eq!(nums(&mut e, &format!("getTag(t,{id})")), expected, "{id}");
        assert_eq!(
            nums(&mut e, &format!("getTag(t,Tiff.TagID.{name})")),
            expected
        );
        holds(&mut e, &format!("isa(getTag(t,'{name}'),'double')"));
    }
    assert_eq!(nums(&mut e, "getTag(t,'ImageWidth')"), [23.]);
    assert_eq!(nums(&mut e, "getTag(t,\"imagelength\")"), [37.]);
    holds(
        &mut e,
        "isrow(getTag(t,'StripOffsets')) && numel(getTag(t,'StripByteCounts'))==5",
    );
    // Rationals come back as their value (tifffile: 72/1 and 96/1).
    assert_eq!(values(&j["282"]), [72., 1.]);
    assert_eq!(
        nums(&mut e, "[getTag(t,'XResolution') getTag(t,'YResolution')]"),
        [72., 96.]
    );
    assert_eq!(
        nums(
            &mut e,
            "getTag(t,'ResolutionUnit')==Tiff.ResolutionUnit.Centimeter"
        ),
        [1.]
    );
    assert_eq!(
        text(&mut e, "getTag(t,'ImageDescription')"),
        j["270"].as_str().unwrap()
    );
    assert_eq!(
        text(&mut e, "getTag(t,'Software')"),
        j["305"].as_str().unwrap()
    );
    holds(&mut e, "ischar(getTag(t,'Software'))");
    // Tags the file leaves out take their TIFF 6.0 defaults.
    for (name, id, expected) in [
        ("Orientation", 274, 1.),
        ("SampleFormat", 339, 1.),
        ("PlanarConfiguration", 284, 1.),
        ("FillOrder", 266, 1.),
        ("Thresholding", 263, 1.),
        ("SubFileType", 254, 0.),
        ("MinSampleValue", 280, 0.),
        ("MaxSampleValue", 281, 255.),
    ] {
        assert!(j.get(id.to_string()).is_none(), "{name} is in the file");
        assert_eq!(
            nums(&mut e, &format!("getTag(t,'{name}')")),
            [expected],
            "{name}"
        );
    }
    // Bad tags.
    error(
        &mut e,
        "getTag(t,'Artist')",
        "getTag: the Artist tag is not set in the current image directory",
    );
    error(&mut e, "getTag(t,315)", "the Artist tag is not set");
    error(
        &mut e,
        "getTag(t,'TileWidth')",
        "the TileWidth tag is not set",
    );
    error(
        &mut e,
        "getTag(t,'NoSuchTag')",
        "getTag: 'NoSuchTag' is not a recognized TIFF tag name",
    );
    error(&mut e, "getTag(t,50000)", "getTag: tag 50000 is not set");
    error(
        &mut e,
        "getTag(t,Tiff.TagID.JPEGQuality)",
        "is a codec setting, not a tag stored in the file",
    );
    error(
        &mut e,
        "getTag(t,-1)",
        "the tag must be a tag name or a numeric tag identifier",
    );
    error(
        &mut e,
        "getTag(t,[256 257])",
        "the tag must be a tag name or a numeric tag identifier",
    );
    error(&mut e, "getTag(t)", "getTag: expected getTag(t, tagId)");
    error(
        &mut e,
        "getTag(t,'ImageWidth',1)",
        "getTag: expected getTag(t, tagId)",
    );
    // getTagNames through an object lists the same names.
    holds(&mut e, "isequal(getTagNames(t),Tiff.getTagNames())");
}

#[test]
fn strips_of_a_grey_image() {
    let mut e = open("gray8_strips.tif");
    holds(&mut e, "~isTiled(t) && islogical(isTiled(t))");
    assert_eq!(nums(&mut e, "numberOfStrips(t)"), [5.]);
    exec(&mut e, &format!("E={}; A=read(t);", gray8(37, 23)));
    holds(
        &mut e,
        "isa(A,'uint8') && isequal(size(A),[37 23]) && isequal(A,E)",
    );
    // Strips of 8 rows; the last one holds the 5 rows left.
    for (k, first, last) in [(1, 1, 8), (2, 9, 16), (3, 17, 24), (4, 25, 32), (5, 33, 37)] {
        holds(
            &mut e,
            &format!("s=readEncodedStrip(t,{k}); isa(s,'uint8') && isequal(s,E({first}:{last},:))"),
        );
    }
    // computeStrip is one-based and clamps to the image.
    assert_eq!(
        nums(
            &mut e,
            "[computeStrip(t,1) computeStrip(t,8) computeStrip(t,9) computeStrip(t,19) computeStrip(t,37) computeStrip(t,1000)]"
        ),
        [1., 1., 2., 3., 5., 5.]
    );
    // One plane only: the plane argument of a chunky image selects nothing.
    assert_eq!(nums(&mut e, "computeStrip(t,20,1)"), [3.]);
    error(
        &mut e,
        "computeStrip(t,20,2)",
        "computeStrip: plane 2 is out of range",
    );
    error(
        &mut e,
        "computeStrip(t,0)",
        "computeStrip: the row must be a positive integer scalar",
    );
    error(
        &mut e,
        "computeStrip(t,1.5)",
        "the row must be a positive integer scalar",
    );
    // Out-of-range strips.
    error(
        &mut e,
        "readEncodedStrip(t,6)",
        "readEncodedStrip: strip number 6 is out of range: the image has 5 strips",
    );
    error(
        &mut e,
        "readEncodedStrip(t,0)",
        "the strip number must be a positive integer scalar",
    );
    error(
        &mut e,
        "readEncodedStrip(t,2.5)",
        "the strip number must be a positive integer scalar",
    );
    error(
        &mut e,
        "readEncodedStrip(t)",
        "expected readEncodedStrip(t, stripNumber)",
    );
    // Tile functions refuse a stripped image.
    error(
        &mut e,
        "readEncodedTile(t,1)",
        "readEncodedTile: the image is organized in strips, not tiles",
    );
    error(
        &mut e,
        "numberOfTiles(t)",
        "numberOfTiles: the image is organized in strips",
    );
    error(
        &mut e,
        "computeTile(t,[1 1])",
        "computeTile: the image is organized in strips",
    );
    error(
        &mut e,
        "readRGBATile(t,1,1)",
        "readRGBATile: the image is organized in strips",
    );
    error(&mut e, "[a,b]=read(t)", "Too many output arguments");
    error(&mut e, "read(t,1)", "read: expected read(t)");
}

#[test]
fn deflate_with_horizontal_predictor_rgb16_strips() {
    let j = &reference()["rgb16_deflate_pred"];
    let mut e = open("rgb16_deflate_pred.tif");
    exec(&mut e, &format!("E={}; A=read(t);", rgb16(20, 31)));
    holds(
        &mut e,
        "isa(A,'uint16') && isequal(size(A),[20 31 3]) && isequal(A,E)",
    );
    assert_eq!(nums(&mut e, "numberOfStrips(t)"), [3.]);
    holds(
        &mut e,
        "isequal(readEncodedStrip(t,1),E(1:7,:,:)) && isequal(readEncodedStrip(t,2),E(8:14,:,:)) && isequal(readEncodedStrip(t,3),E(15:20,:,:))",
    );
    assert_eq!(
        nums(&mut e, "getTag(t,'Compression')"),
        [j["259"].as_f64().unwrap()]
    );
    holds(
        &mut e,
        "getTag(t,'Compression')==Tiff.Compression.AdobeDeflate && getTag(t,'Photometric')==Tiff.Photometric.RGB",
    );
    // One BitsPerSample value per sample in the file; the common value comes back.
    assert_eq!(values(&j["258"]), [16., 16., 16.]);
    assert_eq!(nums(&mut e, "getTag(t,'BitsPerSample')"), [16.]);
    assert_eq!(nums(&mut e, "getTag(t,'SamplesPerPixel')"), [3.]);
    assert_eq!(
        nums(&mut e, "getTag(t,'StripByteCounts')"),
        values(&j["279"])
    );
    assert_eq!(nums(&mut e, "getTag(t,'MaxSampleValue')"), [65535.]);
}

#[test]
fn separate_planes_int16_tiles() {
    let j = &reference()["int16_tiles_planar"];
    let mut e = open("int16_tiles_planar.tif");
    exec(&mut e, &format!("E={}; A=read(t);", int16_planes(40, 50)));
    holds(
        &mut e,
        "isa(A,'int16') && isequal(size(A),[40 50 3]) && isequal(A,E)",
    );
    holds(&mut e, "isTiled(t)");
    // 4 tiles across, 3 down, 3 planes.
    assert_eq!(nums(&mut e, "numberOfTiles(t)"), [36.]);
    assert_eq!(
        nums(&mut e, "[getTag(t,'TileWidth') getTag(t,'TileLength')]"),
        [16., 16.]
    );
    assert_eq!(nums(&mut e, "getTag(t,'TileOffsets')"), values(&j["324"]));
    assert_eq!(
        nums(&mut e, "getTag(t,'TileByteCounts')"),
        values(&j["325"])
    );
    holds(
        &mut e,
        "getTag(t,'PlanarConfiguration')==Tiff.PlanarConfiguration.Separate && getTag(t,'SampleFormat')==Tiff.SampleFormat.Int",
    );
    assert_eq!(nums(&mut e, "getTag(t,'ExtraSamples')"), values(&j["338"]));
    // A tile of a separate plane is one plane; edge tiles are trimmed.
    for (n, r, c, k) in [
        (1, "1:16", "1:16", 1),
        (2, "1:16", "17:32", 1),
        (4, "1:16", "49:50", 1),
        (9, "33:40", "1:16", 1),
        (12, "33:40", "49:50", 1),
        (13, "1:16", "1:16", 2),
        (24, "33:40", "49:50", 2),
        (30, "17:32", "17:32", 3),
        (36, "33:40", "49:50", 3),
    ] {
        holds(
            &mut e,
            &format!(
                "s=readEncodedTile(t,{n}); isa(s,'int16') && ismatrix(s) && isequal(s,E({r},{c},{k}))"
            ),
        );
    }
    // computeTile: [row col], one-based, clamped, with the plane.
    for (args, expected) in [
        ("[1 1]", 1.),
        ("[16 16]", 1.),
        ("[1 17]", 2.),
        ("[17 1]", 5.),
        ("[40 50]", 12.),
        ("[400 500]", 12.),
        ("[1 1],2", 13.),
        ("[40 50],3", 36.),
        ("[20 20],1", 6.),
    ] {
        assert_eq!(
            nums(&mut e, &format!("computeTile(t,{args})")),
            [expected],
            "{args}"
        );
    }
    error(
        &mut e,
        "computeTile(t,[1 1],4)",
        "computeTile: plane 4 is out of range: the image has 3 samples per pixel",
    );
    error(
        &mut e,
        "computeTile(t,5)",
        "the coordinates must be [row col]",
    );
    error(
        &mut e,
        "computeTile(t,[0 1])",
        "the coordinates must be [row col]",
    );
    error(
        &mut e,
        "readEncodedTile(t,37)",
        "readEncodedTile: tile number 37 is out of range: the image has 36 tiles",
    );
    error(
        &mut e,
        "readEncodedStrip(t,1)",
        "readEncodedStrip: the image is organized in tiles, not strips",
    );
    error(
        &mut e,
        "numberOfStrips(t)",
        "numberOfStrips: the image is organized in tiles",
    );
    error(
        &mut e,
        "computeStrip(t,1)",
        "computeStrip: the image is organized in tiles",
    );
    error(
        &mut e,
        "readRGBAStrip(t,1)",
        "readRGBAStrip: the image is organized in tiles",
    );
    // Signed samples have no RGBA form.
    error(
        &mut e,
        "readRGBAImage(t)",
        "readRGBAImage: the RGBA interface does not support this sample type",
    );
}

#[test]
fn big_endian_float32_tiles() {
    let j = &reference()["float32_tiles_be"];
    let mut e = open("float32_tiles_be.tif");
    exec(&mut e, &format!("E={}; A=read(t);", float32(33, 45)));
    holds(
        &mut e,
        "isa(A,'single') && isequal(size(A),[33 45]) && isequal(A,E)",
    );
    // 32-wide, 16-high tiles: 2 across, 3 down.
    assert_eq!(nums(&mut e, "numberOfTiles(t)"), [6.]);
    assert_eq!(nums(&mut e, "getTag(t,'TileOffsets')"), values(&j["324"]));
    holds(
        &mut e,
        "isequal(readEncodedTile(t,1),E(1:16,1:32)) && isequal(readEncodedTile(t,2),E(1:16,33:45))",
    );
    holds(
        &mut e,
        "isequal(readEncodedTile(t,5),E(33,1:32)) && isequal(readEncodedTile(t,6),E(33,33:45))",
    );
    assert_eq!(
        nums(
            &mut e,
            "[computeTile(t,[33 45]) computeTile(t,[17 32]) computeTile(t,[17 33])]"
        ),
        [6., 3., 4.]
    );
    holds(
        &mut e,
        "getTag(t,'SampleFormat')==Tiff.SampleFormat.IEEEFP && getTag(t,'BitsPerSample')==32",
    );
    error(
        &mut e,
        "readRGBATile(t,1,1)",
        "the RGBA interface does not support this sample type",
    );
}

#[test]
fn directories_and_subdirectories() {
    let j = &reference()["multipage_subifd"];
    assert_eq!(j["pages"].as_f64(), Some(3.));
    let mut e = open("multipage_subifd.tif");
    holds(
        &mut e,
        "currentDirectory(t)==1 && isa(currentDirectory(t),'double') && ~lastDirectory(t)",
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray8(10, 12)));
    assert_eq!(text(&mut e, "getTag(t,'ImageDescription')"), "page one");
    exec(&mut e, "nextDirectory(t);");
    holds(&mut e, "currentDirectory(t)==2 && ~lastDirectory(t)");
    holds(
        &mut e,
        &format!("A=read(t); isa(A,'uint16') && isequal(A,{})", gray16(6, 5)),
    );
    assert_eq!(text(&mut e, "getTag(t,'ImageDescription')"), "page two");
    exec(&mut e, "nextDirectory(t);");
    holds(
        &mut e,
        "currentDirectory(t)==3 && lastDirectory(t) && islogical(lastDirectory(t))",
    );
    holds(&mut e, &format!("isequal(read(t),{})", noise8(4, 4, 3)));
    // Past the end: an error, and the current directory stays.
    error(
        &mut e,
        "nextDirectory(t)",
        "nextDirectory: the current directory is the last one in the file",
    );
    assert_eq!(nums(&mut e, "currentDirectory(t)"), [3.]);
    error(
        &mut e,
        "setDirectory(t,4)",
        "setDirectory: directory 4 does not exist: the file has 3 image directories",
    );
    assert_eq!(nums(&mut e, "currentDirectory(t)"), [3.]);
    error(
        &mut e,
        "setDirectory(t,0)",
        "the directory number must be a positive integer scalar",
    );
    error(
        &mut e,
        "setDirectory(t)",
        "expected setDirectory(t, dirNum)",
    );
    error(
        &mut e,
        "x=setDirectory(t,1)",
        "This command does not return a value",
    );
    // Any order.
    exec(&mut e, "setDirectory(t,2);");
    assert_eq!(
        nums(
            &mut e,
            "[currentDirectory(t) getTag(t,'ImageWidth') getTag(t,'ImageLength') getTag(t,'BitsPerSample')]"
        ),
        [2., 5., 6., 16.]
    );
    exec(&mut e, "setDirectory(t,1);");
    assert_eq!(
        nums(&mut e, "[currentDirectory(t) getTag(t,'ImageWidth')]"),
        [1., 12.]
    );
    // SubIFDs of the first page: offsets as tifffile reports them.
    assert_eq!(nums(&mut e, "getTag(t,'SubIFD')"), values(&j["subifds"]));
    exec(
        &mut e,
        "offsets=getTag(t,'SubIFD'); setSubDirectory(t,offsets(1));",
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray8(5, 6)));
    holds(
        &mut e,
        "getTag(t,'SubFileType')==Tiff.SubFileType.ReducedImage",
    );
    exec(&mut e, "setSubDirectory(t,offsets(2));");
    holds(&mut e, &format!("isequal(read(t),{})", gray8(3, 3)));
    // A bad offset leaves the directory as it was.
    error(
        &mut e,
        "setSubDirectory(t,7)",
        "setSubDirectory: no image directory at offset 7",
    );
    error(
        &mut e,
        "setSubDirectory(t,1e9)",
        "setSubDirectory: the offset 1000000000 lies outside the file",
    );
    error(
        &mut e,
        "setSubDirectory(t,0)",
        "the offset must be a positive integer scalar",
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray8(3, 3)));
    // Directory numbers count along the main chain again.
    exec(&mut e, "setDirectory(t,3);");
    holds(&mut e, "currentDirectory(t)==3 && lastDirectory(t)");
    holds(&mut e, &format!("isequal(read(t),{})", noise8(4, 4, 3)));
    exec(
        &mut e,
        "setDirectory(t,1); setSubDirectory(t,offsets(1)); setDirectory(t,2);",
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray16(6, 5)));
}

#[test]
fn bigtiff_strips() {
    let mut e = open("bigtiff_gray8.tif");
    holds(
        &mut e,
        &format!("A=read(t); isa(A,'uint8') && isequal(A,{})", gray8(9, 11)),
    );
    assert_eq!(
        nums(
            &mut e,
            "[numberOfStrips(t) getTag(t,'RowsPerStrip') getTag(t,'ImageWidth')]"
        ),
        [3., 4., 11.]
    );
    holds(
        &mut e,
        "E=read(t); isequal(readEncodedStrip(t,3),E(9,:)) && lastDirectory(t)",
    );
}

#[test]
fn lzw_packbits_and_the_floating_point_predictor() {
    let j = reference();
    // LZW: 23040 bytes of noise in one strip (12-bit codes, table resets).
    let mut e = open("lzw_rgb8.tif");
    holds(
        &mut e,
        &format!(
            "A=read(t); isa(A,'uint8') && isequal(size(A),[80 96 3]) && isequal(A,{})",
            noise8(80, 96, 3)
        ),
    );
    holds(
        &mut e,
        "getTag(t,'Compression')==Tiff.Compression.LZW && numberOfStrips(t)==1",
    );
    assert_eq!(
        nums(&mut e, "getTag(t,'StripByteCounts')"),
        [j["lzw_rgb8"]["bytecount"].as_f64().unwrap()]
    );
    holds(&mut e, "isequal(readEncodedStrip(t,1),read(t))");
    // LZW with the horizontal predictor on 16-bit samples, strips of 16 rows.
    let mut e = open("lzw_gray16_pred.tif");
    exec(&mut e, &format!("E={}; A=read(t);", gray16(50, 41)));
    holds(&mut e, "isa(A,'uint16') && isequal(A,E)");
    assert_eq!(
        nums(&mut e, "[numberOfStrips(t) getTag(t,'RowsPerStrip')]"),
        [
            j["lzw_gray16_pred"]["strips"].as_f64().unwrap(),
            j["lzw_gray16_pred"]["rowsperstrip"].as_f64().unwrap()
        ]
    );
    holds(
        &mut e,
        "isequal(readEncodedStrip(t,2),E(17:32,:)) && isequal(readEncodedStrip(t,4),E(49:50,:))",
    );
    // PackBits.
    let mut e = open("packbits_gray8.tif");
    exec(&mut e, &format!("E={}; A=read(t);", runs8(50, 70)));
    holds(&mut e, "isa(A,'uint8') && isequal(A,E)");
    holds(&mut e, "getTag(t,'Compression')==Tiff.Compression.PackBits");
    assert_eq!(
        nums(&mut e, "numberOfStrips(t)"),
        [j["packbits_gray8"]["strips"].as_f64().unwrap()]
    );
    holds(&mut e, "isequal(readEncodedStrip(t,3),E(41:50,:))");
    // Deflate with Predictor 3 on float32: exact values.
    let mut e = open("float32_pred3.tif");
    holds(
        &mut e,
        "A=read(t); isa(A,'single') && isequal(size(A),[21 34])",
    );
    assert_eq!(
        nums(&mut e, "read(t)"),
        values(&j["float32_pred3"]["values"])
    );
}

#[test]
fn one_bit_and_palette_images() {
    let j = reference();
    // tifffile stores a logical array as 1 bit per pixel, MinIsWhite.
    let mut e = open("bilevel.tif");
    exec(&mut e, &format!("E={}; A=read(t);", bilevel(13, 19)));
    holds(
        &mut e,
        "islogical(A) && isequal(size(A),[13 19]) && isequal(A,E)",
    );
    holds(
        &mut e,
        "getTag(t,'BitsPerSample')==1 && getTag(t,'Photometric')==Tiff.Photometric.MinIsWhite",
    );
    assert_eq!(nums(&mut e, "getTag(t,'MaxSampleValue')"), [1.]);
    // RGBA: MinIsWhite is inverted, 1 bit scales to 0 and 255.
    exec(&mut e, "[RGB,alpha]=readRGBAImage(t);");
    holds(
        &mut e,
        "isa(RGB,'uint8') && isequal(size(RGB),[13 19 3]) && isequal(RGB(:,:,1),RGB(:,:,2)) && isequal(RGB(:,:,2),RGB(:,:,3))",
    );
    assert_eq!(
        nums(&mut e, "RGB(:,:,1)"),
        values(&j["bilevel"]["rgb_first_plane"])
    );
    holds(
        &mut e,
        "isequal(RGB(:,:,1),uint8(255*(~E))) && all(alpha(:)==255)",
    );
    // Palette: indices as stored, the map scaled to [0, 1].
    let mut e = open("palette8.tif");
    holds(
        &mut e,
        &format!(
            "A=read(t); isa(A,'uint8') && isequal(A,uint8(mod({}*16+{},256)))",
            rows(8, 16),
            cols(8, 16)
        ),
    );
    exec(&mut e, "map=getTag(t,'ColorMap'); k=(0:255)';");
    holds(&mut e, "isa(map,'double') && isequal(size(map),[256 3])");
    holds(
        &mut e,
        "isequal(map,[k*257 (255-k)*257 mod(k*7,256)*257]/65535)",
    );
    exec(&mut e, "[RGB,alpha]=readRGBAImage(t);");
    holds(
        &mut e,
        "isa(RGB,'uint8') && isequal(size(RGB),[8 16 3]) && isa(alpha,'uint8') && isequal(size(alpha),[8 16]) && all(alpha(:)==255)",
    );
    // OpenCV (LibTIFF RGBA interface) output.
    assert_eq!(nums(&mut e, "RGB"), values(&j["palette8"]["rgb"]));
}

#[test]
fn rgba_interface() {
    let j = reference();
    // Unassociated alpha is multiplied into the colours (OpenCV / LibTIFF output).
    let mut e = open("rgba8_unassoc.tif");
    exec(
        &mut e,
        &format!(
            "E={}; A=read(t); [RGB,alpha]=readRGBAImage(t);",
            rgba8(6, 7)
        ),
    );
    holds(
        &mut e,
        "isa(A,'uint8') && isequal(size(A),[6 7 4]) && isequal(A,E)",
    );
    holds(
        &mut e,
        "getTag(t,'ExtraSamples')==Tiff.ExtraSamples.UnassociatedAlpha",
    );
    holds(
        &mut e,
        "isa(RGB,'uint8') && isequal(size(RGB),[6 7 3]) && isa(alpha,'uint8') && isequal(size(alpha),[6 7])",
    );
    assert_eq!(nums(&mut e, "RGB"), values(&j["rgba8_unassoc"]["rgb"]));
    assert_eq!(nums(&mut e, "alpha"), values(&j["rgba8_unassoc"]["alpha"]));
    holds(
        &mut e,
        "isequal(alpha,E(:,:,4)) && isequal(RGB,uint8(floor((double(E(:,:,1:3)).*double(E(:,:,4))+127)/255)))",
    );
    // One output is the colour array.
    holds(&mut e, "isequal(readRGBAImage(t),RGB)");
    // The strip form, by any row of the strip.
    holds(
        &mut e,
        "[S,a]=readRGBAStrip(t,4); isequal(S,RGB) && isequal(a,alpha)",
    );
    error(
        &mut e,
        "readRGBAStrip(t,7)",
        "readRGBAStrip: the row 7 is out of range: ImageLength is 6",
    );
    error(
        &mut e,
        "readRGBAStrip(t)",
        "expected [RGB, alpha] = readRGBAStrip(t, row)",
    );
    error(
        &mut e,
        "[a,b,c]=readRGBAImage(t)",
        "Too many output arguments",
    );
    // Associated alpha: colours as stored (OpenCV returns the stored data too).
    let mut e = open("rgba8_assoc.tif");
    exec(&mut e, "A=read(t); [RGB,alpha]=readRGBAImage(t);");
    holds(&mut e, "isequal(RGB,A(:,:,1:3)) && isequal(alpha,A(:,:,4))");
    // Grey: replicated into three planes, alpha 255; strips by row.
    let mut e = open("gray8_strips.tif");
    exec(&mut e, "A=read(t); [RGB,alpha]=readRGBAImage(t);");
    holds(
        &mut e,
        "isequal(RGB,repmat(A,[1 1 3])) && isequal(size(alpha),[37 23]) && all(alpha(:)==255)",
    );
    holds(
        &mut e,
        "[S,a]=readRGBAStrip(t,12); isequal(S,RGB(9:16,:,:)) && isequal(size(a),[8 23])",
    );
    holds(&mut e, "S=readRGBAStrip(t,37); isequal(S,RGB(33:37,:,:))");
    holds(&mut e, "S=readRGBAStrip(t,1); isequal(S,RGB(1:8,:,:))");
    // 16-bit colour maps to 8 bits as (v + 128) / 257.
    let mut e = open("rgb16_deflate_pred.tif");
    exec(&mut e, "A=read(t); [RGB,alpha]=readRGBAImage(t);");
    assert_eq!(
        nums(&mut e, "RGB"),
        values(&j["rgb16_deflate_pred"]["rgba_rgb"])
    );
    holds(
        &mut e,
        "isequal(RGB,uint8(floor((double(A)+128)/257))) && all(alpha(:)==255)",
    );
    // Orientation BottomLeft: the RGBA image comes back top row first.
    let mut e = open("rgb8_bottomleft.tif");
    holds(
        &mut e,
        "getTag(t,'Orientation')==Tiff.Orientation.BottomLeft",
    );
    holds(
        &mut e,
        &format!("A=read(t); isequal(A,{})", noise8(5, 6, 3)),
    );
    holds(
        &mut e,
        "A=read(t); RGB=readRGBAImage(t); isequal(RGB,A(end:-1:1,:,:))",
    );
    // Tiles: the tile that holds the pixel, trimmed to the image.
    let mut e = open("rgb8_tiles.tif");
    exec(&mut e, &format!("E={}; A=read(t);", noise8(20, 40, 3)));
    holds(&mut e, "isequal(A,E) && isTiled(t) && numberOfTiles(t)==6");
    holds(
        &mut e,
        "isequal(readEncodedTile(t,1),E(1:16,1:16,:)) && isequal(readEncodedTile(t,6),E(17:20,33:40,:))",
    );
    holds(
        &mut e,
        "[S,a]=readRGBATile(t,1,1); isequal(S,E(1:16,1:16,:)) && isequal(size(a),[16 16]) && all(a(:)==255)",
    );
    holds(&mut e, "S=readRGBATile(t,5,20); isequal(S,E(1:16,17:32,:))");
    holds(
        &mut e,
        "S=readRGBATile(t,20,40); isequal(S,E(17:20,33:40,:))",
    );
    assert_eq!(
        nums(&mut e, "readRGBAImage(t)"),
        values(&j["rgb8_tiles"]["rgb"])
    );
    error(
        &mut e,
        "readRGBATile(t,21,1)",
        "readRGBATile: the row 21 is out of range: ImageLength is 20",
    );
    error(
        &mut e,
        "readRGBATile(t,1,41)",
        "readRGBATile: the column 41 is out of range: ImageWidth is 40",
    );
    error(
        &mut e,
        "readRGBATile(t,1)",
        "expected [RGB, alpha] = readRGBATile(t, row, col)",
    );
}

#[test]
fn method_forms_display_and_multiple_outputs() {
    let mut e = open("gray8_strips.tif");
    // object.method(...) is the same call.
    assert_eq!(nums(&mut e, "t.getTag('ImageWidth')"), [23.]);
    assert_eq!(nums(&mut e, "t.getTag(Tiff.TagID.ImageLength)"), [37.]);
    assert_eq!(nums(&mut e, "t.numberOfStrips()"), [5.]);
    exec(
        &mut e,
        "n=t.numberOfStrips(); [RGB,alpha]=t.readRGBAImage(); [S,a]=t.readRGBAStrip(9);",
    );
    holds(
        &mut e,
        "n==5 && isequal(size(RGB),[37 23 3]) && isequal(size(alpha),[37 23]) && isequal(S,RGB(9:16,:,:)) && isequal(size(a),[8 23])",
    );
    assert_eq!(nums(&mut e, "t.computeStrip(20)"), [3.]);
    holds(
        &mut e,
        "isequal(t.read(),read(t)) && isequal(t.readEncodedStrip(2),readEncodedStrip(t,2)) && ~t.isTiled()",
    );
    holds(&mut e, "x=t.currentDirectory(); x==1 && t.lastDirectory()");
    // Constant structures through an object.
    assert_eq!(nums(&mut e, "t.Compression.LZW"), [5.]);
    // disp lists the file, the mode and the main tags of the directory.
    let shown = e.execute("disp(t)").unwrap().output.join("");
    for part in [
        "TIFF File: '",
        "gray8_strips.tif'",
        "Mode: 'r'",
        "Current Image Directory: 1",
        "Number Of Strips: 5",
        "Photometric: Tiff.Photometric.MinIsBlack",
        "ImageLength: 37",
        "ImageWidth: 23",
        "RowsPerStrip: 8",
        "BitsPerSample: 8",
        "Compression: Tiff.Compression.None",
        "SampleFormat: Tiff.SampleFormat.UInt",
        "SamplesPerPixel: 1",
        "PlanarConfiguration: Tiff.PlanarConfiguration.Chunky",
        "ImageDescription: 'matrust tiff object fixture'",
        "Orientation: Tiff.Orientation.TopLeft",
    ] {
        assert!(shown.contains(part), "{part} missing in:\n{shown}");
    }
    // Statement forms without output.
    exec(&mut e, "t.close();");
    error(&mut e, "t.read()", "read: the Tiff object is closed");
    let shown = e.execute("disp(t)").unwrap().output.join("");
    assert!(shown.contains("Status: closed"), "{shown}");
    let mut e = open("multipage_subifd.tif");
    exec(
        &mut e,
        "t.nextDirectory(); t.setDirectory(3); a=t.currentDirectory(); t.setDirectory(1); t.nextDirectory;",
    );
    assert_eq!(nums(&mut e, "[a t.currentDirectory()]"), [3., 2.]);
    // A method statement leaves its value in ans.
    exec(
        &mut e,
        "t.currentDirectory(); b=ans; t.getTag('ImageWidth'); c=ans; t.lastDirectory",
    );
    assert_eq!(nums(&mut e, "[b c ans]"), [2., 5., 0.]);
    // Other objects and values keep their own close and read.
    exec(&mut e, "f=figure('Visible','off'); close(f); x=5;");
    error(
        &mut e,
        "getTag(x,'ImageWidth')",
        "getTag: the first argument must be a Tiff object",
    );
    error(
        &mut e,
        "nextDirectory(1)",
        "nextDirectory: the first argument must be a Tiff object",
    );
    error(
        &mut e,
        "getTagNames()",
        "getTagNames: the first argument must be a Tiff object",
    );
}

#[test]
fn errors_modes_and_bad_files() {
    let mut e = Engine::default();
    error(
        &mut e,
        "t=Tiff()",
        "Tiff: expected Tiff(filename) or Tiff(filename, mode)",
    );
    error(
        &mut e,
        "t=Tiff('a.tif','r',1)",
        "Tiff: expected Tiff(filename) or Tiff(filename, mode)",
    );
    error(
        &mut e,
        "t=Tiff(5)",
        "Tiff: the file name must be a nonempty character vector or string scalar",
    );
    error(&mut e, "t=Tiff('')", "the file name must be a nonempty");
    error(
        &mut e,
        "[a,b]=Tiff('x.tif')",
        "Tiff does not support 2 outputs",
    );
    let dir = tempfile::tempdir().unwrap();
    let missing = quote(dir.path().join("missing.tif"));
    error(
        &mut e,
        &format!("t=Tiff('{missing}')"),
        "Tiff: unable to open file",
    );
    error(
        &mut e,
        &format!("t=Tiff('{missing}','r+')"),
        "Tiff: unable to open file",
    );
    let good = file("gray8_strips.tif");
    error(
        &mut e,
        &format!("t=Tiff('{good}','x')"),
        "Tiff: unknown mode 'x'; the modes are 'r', 'w', 'w8', 'a' and 'r+'",
    );
    error(
        &mut e,
        &format!("t=Tiff('{good}',1)"),
        "Tiff: the mode must be text",
    );
    // Not TIFF files.
    let text_file = write(&dir, "notes.tif", b"plain text, no TIFF header at all");
    error(
        &mut e,
        &format!("t=Tiff('{text_file}')"),
        "is not a TIFF file (no TIFF or BigTIFF header)",
    );
    let short = write(&dir, "short.tif", b"II*");
    error(&mut e, &format!("t=Tiff('{short}')"), "is not a TIFF file");
    let empty = write(&dir, "empty.tif", b"");
    error(&mut e, &format!("t=Tiff('{empty}')"), "is not a TIFF file");
    let no_dir = write(&dir, "nodir.tif", &[b'I', b'I', 42, 0, 0, 0, 0, 0]);
    error(
        &mut e,
        &format!("t=Tiff('{no_dir}')"),
        "has no image directory",
    );
    let outside = write(&dir, "outside.tif", &[b'I', b'I', 42, 0, 200, 0, 0, 0]);
    error(
        &mut e,
        &format!("t=Tiff('{outside}')"),
        "has no image directory",
    );
    let zero_entries = write(
        &dir,
        "zero.tif",
        &[b'I', b'I', 42, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    error(
        &mut e,
        &format!("t=Tiff('{zero_entries}')"),
        "invalid image directory with 0 entries",
    );
    // The hand-made 2-by-2 file reads; a truncated copy of it does not.
    let bytes = tiny(0);
    let ok = write(&dir, "tiny.tif", &bytes);
    exec(&mut e, &format!("t=Tiff('{ok}'); A=read(t); close(t);"));
    assert_eq!(nums(&mut e, "A"), [10., 30., 20., 40.]);
    let cut = write(&dir, "cut.tif", &bytes[..bytes.len() - 2]);
    exec(&mut e, &format!("t=Tiff('{cut}');"));
    assert_eq!(nums(&mut e, "getTag(t,'ImageWidth')"), [2.]);
    error(
        &mut e,
        "read(t)",
        "read: truncated file: a directory, tag value, strip or tile lies outside it",
    );
    exec(&mut e, "close(t);");
    // A directory chain that points back at itself.
    let looped = write(&dir, "loop.tif", &tiny(8));
    exec(&mut e, &format!("t=Tiff('{looped}');"));
    holds(&mut e, "~lastDirectory(t)");
    error(
        &mut e,
        "nextDirectory(t)",
        "nextDirectory: the directory chain of the file loops back on itself",
    );
    error(
        &mut e,
        "setDirectory(t,2)",
        "setDirectory: the directory chain of the file loops back on itself",
    );
    assert_eq!(
        nums(&mut e, "[currentDirectory(t) reshape(read(t)',1,[])]"),
        [1., 10., 20., 30., 40.]
    );
    exec(&mut e, "close(t);");
    // Unsupported storage is named.
    let jpeg = tiff(
        &[
            (256, 3, 1, 2),
            (257, 3, 1, 2),
            (258, 3, 1, 8),
            (259, 3, 1, 7),
            (262, 3, 1, 1),
            (273, 4, 1, data_at(8)),
            (278, 3, 1, 2),
            (279, 4, 1, 4),
        ],
        0,
        &[10, 20, 30, 40],
    );
    let jpeg = write(&dir, "jpeg.tif", &jpeg);
    exec(&mut e, &format!("t=Tiff('{jpeg}');"));
    assert_eq!(nums(&mut e, "getTag(t,'Compression')"), [7.]);
    error(
        &mut e,
        "read(t)",
        "read: compression JPEG (7) is not supported; None, LZW, AdobeDeflate, Deflate and PackBits are",
    );
    exec(&mut e, "close(t);");
    // An image larger than the engine admits fails before any allocation.
    let huge = tiff(
        &[
            (256, 4, 1, 100_000),
            (257, 4, 1, 100_000),
            (258, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 4, 1, data_at(7)),
            (278, 4, 1, 100_000),
            (279, 4, 1, 4),
        ],
        0,
        &[0, 0, 0, 0],
    );
    let huge = write(&dir, "huge.tif", &huge);
    exec(&mut e, &format!("t=Tiff('{huge}');"));
    error(&mut e, "read(t)", "exceeds the");
    error(&mut e, "readEncodedStrip(t,1)", "exceeds the");
    exec(&mut e, "close(t);");

    // Write modes: the object exists, reading is refused, and the file holds
    // a header and no directory until something is written ('a' keeps the
    // BigTIFF file that 'w8' left).
    let target = dir.path().join("new.tif");
    for (mode, header) in [("w", 8), ("w8", 16), ("a", 16)] {
        exec(&mut e, &format!("t=Tiff('{}','{mode}');", quote(&target)));
        assert_eq!(text(&mut e, "class(t)"), "Tiff");
        error(
            &mut e,
            "read(t)",
            &format!("read: the file is open for writing only (mode '{mode}')"),
        );
        error(
            &mut e,
            "getTag(t,'ImageWidth')",
            "getTag: the file is open for writing only",
        );
        error(
            &mut e,
            "readEncodedStrip(t,1)",
            "readEncodedStrip: the file is open for writing only",
        );
        error(
            &mut e,
            "readRGBAImage(t)",
            "readRGBAImage: the file is open for writing only",
        );
        error(
            &mut e,
            "currentDirectory(t)",
            "currentDirectory: the file is open for writing only",
        );
        exec(&mut e, "close(t);");
        assert_eq!(
            std::fs::metadata(&target).unwrap().len(),
            header,
            "mode {mode}"
        );
    }
    // Mode 'a' leaves an existing file as it is until a directory is written.
    let keep = write(&dir, "keep.tif", &tiny(0));
    exec(&mut e, &format!("t=Tiff('{keep}','a'); close(t);"));
    assert_eq!(std::fs::read(dir.path().join("keep.tif")).unwrap(), tiny(0));
    // 'r+' reads and writes; the layout of an image that has data is fixed.
    exec(&mut e, &format!("t=Tiff('{keep}','r+');"));
    assert_eq!(nums(&mut e, "read(t)"), [10., 30., 20., 40.]);
    error(
        &mut e,
        "setTag(t,'ImageWidth',4)",
        "setTag: the ImageWidth tag cannot be changed after image data has been written",
    );
    exec(&mut e, &format!("close(t); t=Tiff('{keep}');"));
    for call in [
        "setTag(t,'ImageWidth',4)",
        "write(t,uint8(1))",
        "writeEncodedStrip(t,1,uint8(1))",
        "writeEncodedTile(t,1,uint8(1))",
        "writeDirectory(t)",
        "rewriteDirectory(t)",
    ] {
        error(&mut e, call, "the file is open for reading only (mode 'r')");
    }
    exec(&mut e, "close(t);");
}

#[test]
fn reads_are_cancellable() {
    // 6000 rows of 8000 uint16 samples in 60 Deflate strips that all point at
    // the same compressed bytes: a 96 MB image from a file of about 1 MB. The
    // strip holds pseudo-random 6-bit bytes, so inflating it is real work; the
    // uncancelled read (printed below) runs several hundred milliseconds.
    use std::io::Write;
    let (width, height, per_strip, strips) = (8000u32, 6000u32, 100u32, 60u32);
    let mut state = 12345u32;
    let strip: Vec<u8> = (0..width * per_strip * 2)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((state >> 16) & 0x3F) as u8
        })
        .collect();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&strip).unwrap();
    let packed = z.finish().unwrap();
    let at = data_at(9);
    let mut data = Vec::new();
    for _ in 0..strips {
        data.extend((at + 8 * strips).to_le_bytes());
    }
    for _ in 0..strips {
        data.extend((packed.len() as u32).to_le_bytes());
    }
    data.extend(&packed);
    let bytes = tiff(
        &[
            (256, 4, 1, width),
            (257, 4, 1, height),
            (258, 3, 1, 16),
            (259, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 4, strips, at),
            (277, 3, 1, 1),
            (278, 4, 1, per_strip),
            (279, 4, strips, at + 4 * strips),
        ],
        0,
        &data,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "noise.tif", &bytes);
    let mut e = Engine::default();
    exec(&mut e, &format!("t=Tiff('{path}');"));
    let begin = Instant::now();
    exec(&mut e, "A=read(t);");
    eprintln!(
        "read, 6000 x 8000 uint16 in 60 Deflate strips, uncancelled: {:?}",
        begin.elapsed()
    );
    // First and last sample of a strip, little-endian.
    let sample = |i: usize| f64::from(u16::from_le_bytes([strip[2 * i], strip[2 * i + 1]]));
    let last = (width * per_strip) as usize - 1;
    assert_eq!(
        nums(
            &mut e,
            "[size(A) double(A(1,1)) double(A(100,8000)) double(A(5901,1)) double(A(6000,8000))]"
        ),
        [
            6000.,
            8000.,
            sample(0),
            sample(last),
            sample(0),
            sample(last)
        ]
    );
    holds(&mut e, "isa(A,'uint16')");
    exec(&mut e, "clear A");
    for code in ["A=read(t);", "A=t.read();"] {
        let cancel = e.cancellation();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cancel.store(true, Ordering::Relaxed);
        });
        let begin = Instant::now();
        let outcome = e.execute(code);
        let elapsed = begin.elapsed();
        timer.join().unwrap();
        e.cancellation().store(false, Ordering::Relaxed);
        let message = match outcome {
            Ok(_) => panic!("{code}: finished in {elapsed:?} before the 20 ms cancel"),
            Err(err) => err.to_string(),
        };
        assert!(message.contains("cancelled"), "{code}: {message}");
        assert!(elapsed < Duration::from_secs(5), "{code}: {elapsed:?}");
    }
    // The RGBA form of this image would not fit the workspace budget: refused at once.
    error(
        &mut e,
        "[RGB,alpha]=readRGBAImage(t)",
        "readRGBAImage: the 6000-by-8000 RGBA image exceeds the workspace memory limit",
    );
    // The object and the engine stay usable.
    assert_eq!(
        nums(
            &mut e,
            "[getTag(t,'ImageWidth') numberOfStrips(t) currentDirectory(t)]"
        ),
        [8000., 60., 1.]
    );
    holds(
        &mut e,
        "s=readEncodedStrip(t,60); isequal(size(s),[100 8000]) && isa(s,'uint16')",
    );
    exec(&mut e, "close(t);");
}

/// zlib stream of `n` zero bytes, written a mebibyte at a time.
fn zlib_zeros(n: usize) -> Vec<u8> {
    use std::io::Write;
    let block = vec![0u8; 1 << 20];
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut left = n;
    while left > 0 {
        let k = left.min(block.len());
        z.write_all(&block[..k]).unwrap();
        left -= k;
    }
    z.finish().unwrap()
}

/// A `height`-by-`width` image of `bits`-bit grey samples behind one tile of
/// `tile` (width, length) pixels stored with `compression`.
fn one_tile(
    (width, height): (u32, u32),
    bits: u32,
    compression: u32,
    predictor: u32,
    tile: (u32, u32),
    data: &[u8],
) -> Vec<u8> {
    tiff(
        &[
            (256, 4, 1, width),
            (257, 4, 1, height),
            (258, 3, 1, bits),
            (259, 3, 1, compression),
            (262, 3, 1, 1),
            (317, 3, 1, predictor),
            (322, 4, 1, tile.0),
            (323, 4, 1, tile.1),
            (324, 4, 1, data_at(10)),
            (325, 4, 1, data.len() as u32),
        ],
        0,
        data,
    )
}

fn with_memory(bytes: usize) -> Engine {
    let mut e = Engine::default();
    let mut limits = e.limits_active();
    limits.memory_bytes = bytes;
    e.limits_set(limits);
    e
}

#[test]
fn a_tile_is_budgeted_at_its_peak_size_before_it_is_decoded() {
    const MIB: usize = 1 << 20;
    let dir = tempfile::tempdir().unwrap();
    // One pixel behind a 32768-by-16384 one-bit tile: 64 MiB of packed bits
    // that expand to 512 MiB at one byte per sample. Twice the packed size
    // would fit the default 256 MiB; the buffers that are alive together do
    // not, and the read is refused before the tile is decoded: the few stored
    // bytes are not a valid stream, and no decoder gets to say so.
    let mut e = Engine::default();
    for (name, compression, data) in [
        ("deflate", 8, &[0x78u8, 0x01, 0xFF, 0xFF][..]),
        ("adobe", 32946, &[0x78, 0x01, 0xFF, 0xFF][..]),
        ("lzw", 5, &[0xFF, 0xFF, 0xFF, 0xFF][..]),
        ("packbits", 32773, &[0x81, 0x00][..]),
        ("none", 1, &[0, 0, 0, 0][..]),
    ] {
        let bytes = one_tile((1, 1), 1, compression, 1, (32768, 16384), data);
        assert!(bytes.len() < 200, "{name}");
        let path = write(&dir, &format!("wide_{name}.tif"), &bytes);
        exec(&mut e, &format!("t=Tiff('{path}');"));
        assert_eq!(
            nums(
                &mut e,
                "[isTiled(t) numberOfTiles(t) getTag(t,'TileWidth') getTag(t,'TileLength')]"
            ),
            [1., 1., 32768., 16384.],
            "{name}"
        );
        let begin = Instant::now();
        for (call, method) in [
            ("A=read(t);", "read"),
            ("A=readEncodedTile(t,1);", "readEncodedTile"),
            ("[RGB,alpha]=readRGBAImage(t);", "readRGBAImage"),
            ("[RGB,alpha]=readRGBATile(t,1,1);", "readRGBATile"),
        ] {
            error(
                &mut e,
                call,
                &format!("{method}: a strip or tile exceeds the workspace memory limit"),
            );
        }
        // Four refusals of a 576 MiB tile: no time to allocate or fill one.
        assert!(begin.elapsed() < Duration::from_secs(2), "{name}");
        exec(&mut e, "close(t);");
    }
    // The limit is the sum of the live buffers, not twice the packed size: a
    // 4096-by-4096 one-bit tile is 2 MiB packed and 16 MiB expanded, with the
    // 2 MiB still alive. 12 MiB holds twice the packed size but not the tile;
    // 32 MiB holds it, and the 2-by-3 image in its corner reads as zeros.
    let packed = zlib_zeros(2 * MIB);
    let bytes = one_tile((3, 2), 1, 8, 1, (4096, 4096), &packed);
    let path = write(&dir, "corner.tif", &bytes);
    let mut small = with_memory(12 * MIB);
    exec(&mut small, &format!("t=Tiff('{path}');"));
    error(
        &mut small,
        "A=read(t);",
        "read: a strip or tile exceeds the workspace memory limit",
    );
    error(
        &mut small,
        "A=readEncodedTile(t,1);",
        "readEncodedTile: a strip or tile exceeds the workspace memory limit",
    );
    exec(&mut small, "close(t);");
    // 18 MiB and a few bytes are needed: 18 MiB is just short, 19 MiB enough.
    let mut short = with_memory(18 * MIB);
    exec(&mut short, &format!("t=Tiff('{path}');"));
    error(
        &mut short,
        "A=read(t);",
        "read: a strip or tile exceeds the workspace memory limit",
    );
    exec(&mut short, "close(t);");
    for limit in [19 * MIB, 32 * MIB] {
        let mut roomy = with_memory(limit);
        exec(&mut roomy, &format!("t=Tiff('{path}'); A=read(t);"));
        holds(
            &mut roomy,
            "isequal(A,false(2,3)) && islogical(A) && isequal(readEncodedTile(t,1),A)",
        );
        exec(&mut roomy, "close(t);");
    }
}

#[test]
fn cached_strip_tables_are_charged_to_the_workspace() {
    // 200000 rows of one pixel, one row per strip, uncompressed, every strip
    // at the same byte; the offsets are SHORTs (400 kB in the file) and the
    // byte counts are left out. The table an object keeps for its strips is
    // 8 bytes per offset and per byte count: 3.2 MB, eight times the file.
    const ROWS: u32 = 200_000;
    const TABLE: usize = ROWS as usize * 16;
    const LIMIT: usize = 16 << 20;
    let at = data_at(6);
    let data: Vec<u8> = (0..ROWS).flat_map(|_| (at as u16).to_le_bytes()).collect();
    let bytes = tiff(
        &[
            (256, 4, 1, 1),
            (257, 4, 1, ROWS),
            (258, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 3, ROWS, at),
            (278, 4, 1, 1),
        ],
        0,
        &data,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "strips.tif", &bytes);
    let mut e = with_memory(LIMIT);
    let empty = e.workspace_bytes();
    exec(&mut e, &format!("t1=Tiff('{path}');"));
    // The object's directory counts from the start.
    let opened = e.workspace_bytes();
    assert!(opened > empty && opened < empty + 8192, "{empty} {opened}");
    exec(&mut e, "n=numberOfStrips(t1);");
    assert_eq!(e.variables["n"].data(), [f64::from(ROWS)]);
    let charged = e.workspace_bytes() - opened;
    assert!(
        (TABLE..TABLE + 1024).contains(&charged),
        "the strip table of {TABLE} bytes is charged as {charged}"
    );
    // The table is cached: other calls charge nothing more.
    exec(&mut e, "n=numberOfStrips(t1); n=computeStrip(t1,5);");
    assert_eq!(e.workspace_bytes(), opened + charged);
    // More objects on the same file: each keeps its own table, until the
    // next one would pass the limit. It is refused then, and stays refused.
    let mut kept = 1;
    for k in 2..=12 {
        exec(&mut e, &format!("t{k}=Tiff('{path}');"));
        match e.execute(&format!("n=numberOfStrips(t{k});")) {
            Ok(_) => {
                assert_eq!(kept, k - 1, "object {k} fits after one that did not");
                kept = k;
            }
            Err(err) => assert!(
                err.contains("numberOfStrips: the offsets and byte counts of the 200000 strips exceed the workspace memory limit"),
                "{err}"
            ),
        }
        let used = e.workspace_bytes();
        assert!(used <= LIMIT, "object {k}: {used} bytes held");
        assert!(used >= kept * TABLE, "object {k}: {used} bytes held");
    }
    assert_eq!(kept, LIMIT / TABLE);
    // The refused objects still answer what needs no table, and read nothing.
    assert_eq!(
        nums(&mut e, "[getTag(t12,'ImageLength') isTiled(t12)]"),
        [f64::from(ROWS), 0.]
    );
    error(&mut e, "A=read(t12);", "exceed the workspace memory limit");
    error(
        &mut e,
        "A=readEncodedStrip(t12,1);",
        "exceed the workspace memory limit",
    );
    // close gives a table back; the object that was refused can then read.
    let full = e.workspace_bytes();
    exec(&mut e, "close(t1);");
    let closed = e.workspace_bytes();
    assert!(
        (TABLE..TABLE + 4096).contains(&(full - closed)),
        "{full} {closed}"
    );
    assert_eq!(
        nums(
            &mut e,
            "[numberOfStrips(t12) double(readEncodedStrip(t12,200000))]"
        ),
        [f64::from(ROWS), f64::from(at as u8)]
    );
    // So does clearing the variables: everything the objects held is released.
    let names: Vec<String> = (1..=12).map(|k| format!("t{k}")).collect();
    exec(&mut e, &format!("clear {} n check_n", names.join(" ")));
    assert_eq!(e.workspace_bytes(), empty);
    exec(&mut e, &format!("t=Tiff('{path}'); n=numberOfStrips(t);"));
    assert_eq!(e.variables["n"].data(), [f64::from(ROWS)]);
    // A copy is the same object: one table, charged once.
    let one = e.workspace_bytes();
    exec(&mut e, "u=t; n=numberOfStrips(u);");
    assert!(e.workspace_bytes() - one < 4096);
    exec(&mut e, "close(t);");
}

#[test]
fn a_single_large_tile_is_cancellable() {
    // One pixel behind a 16384-by-8192 tile of 8-bit samples with horizontal
    // differencing: 128 MiB of zeros in one Deflate stream of about 1.3 MB
    // (fastest level). The read is that one tile, so nothing but the looks at
    // the cancel flag inside the decoder and the predictor pass can end it
    // early (every 64 KiB: image_tiffobj/file.rs has the exact counts).
    let (tile_w, tile_h) = (16384u32, 8192u32);
    let packed = zlib_zeros((tile_w * tile_h) as usize);
    assert!(packed.len() < 4 << 20, "{}", packed.len());
    let bytes = one_tile((1, 1), 8, 8, 2, (tile_w, tile_h), &packed);
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "zeros.tif", &bytes);
    let mut e = Engine::default();
    exec(&mut e, &format!("t=Tiff('{path}');"));
    let begin = Instant::now();
    exec(&mut e, "A=read(t);");
    let uncancelled = begin.elapsed();
    eprintln!("read, one 16384 x 8192 Deflate tile with predictor 2, uncancelled: {uncancelled:?}");
    holds(&mut e, "isequal(A,uint8(0))");
    for code in ["A=read(t);", "A=readEncodedTile(t,1);", "A=t.read();"] {
        let cancel = e.cancellation();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            cancel.store(true, Ordering::Relaxed);
        });
        let begin = Instant::now();
        let outcome = e.execute(code);
        let elapsed = begin.elapsed();
        timer.join().unwrap();
        e.cancellation().store(false, Ordering::Relaxed);
        let message = match outcome {
            Ok(_) => panic!("{code}: finished in {elapsed:?} before the 10 ms cancel"),
            Err(err) => err.to_string(),
        };
        assert!(message.contains("cancelled"), "{code}: {message}");
        assert!(elapsed < Duration::from_secs(5), "{code}: {elapsed:?}");
        eprintln!("{code} cancelled after {elapsed:?}");
    }
    // The object and the engine stay usable.
    assert_eq!(nums(&mut e, "[numberOfTiles(t) double(read(t))]"), [1., 0.]);
    exec(&mut e, "close(t);");
}

// ---------------------------------------------------------------------------
// Write side: Tiff(filename, 'w' | 'w8' | 'a' | 'r+'), setTag, write,
// writeEncodedStrip, writeEncodedTile, writeDirectory, rewriteDirectory.
//
// Reference: tool/refs/image/image_tiffobj.py --written <dir> read back every
// file these tests write (run once with MATRUST_TIFFOBJ_WRITTEN=<dir>, which
// keeps the files): tags with tifffile 2026.10.15, pixels with tifffile
// (uncompressed, Deflate and PackBits files) or LibTIFF 4.7.2 through
// OpenCV 5.1.0 (LZW), compared there with the closed formulas
// this file rebuilds. The results are pinned in fixtures/.../written.json: the
// tag values per directory and, for the files whose bytes do not depend on
// the zlib version, the FNV-1a hash of the file tifffile accepted. Encoder
// formats: TIFF 6.0 sections 9 (PackBits), 13 (LZW), 14 (predictor). Never MATLAB.

fn fnv(bytes: &[u8]) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}
fn written() -> Json {
    serde_json::from_str(&std::fs::read_to_string(Path::new(DIR).join("written.json")).unwrap())
        .unwrap()
}
/// Where the written files go: a kept directory when the reference script
/// is to read them, a temporary one otherwise.
fn target() -> (Option<tempfile::TempDir>, std::path::PathBuf, bool) {
    match std::env::var_os("MATRUST_TIFFOBJ_WRITTEN") {
        Some(dir) => {
            std::fs::create_dir_all(&dir).unwrap();
            (None, dir.into(), true)
        }
        None => {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().to_path_buf();
            (Some(dir), path, false)
        }
    }
}
/// The read side returns for every tag what tifffile read from the same file.
fn same_tags(e: &mut Engine, j: &Json, what: &str) {
    let tags = j.as_object().unwrap_or_else(|| panic!("{what}: no tags"));
    assert!(tags.len() >= 8, "{what}: {} tags", tags.len());
    for (code, v) in tags {
        match v {
            Json::String(s) => assert_eq!(
                text(e, &format!("getTag(t,{code})")),
                *s,
                "{what}: tag {code}"
            ),
            Json::Array(_) => assert_eq!(
                nums(e, &format!("getTag(t,{code})")),
                values(v),
                "{what}: tag {code}"
            ),
            x => assert_eq!(
                nums(e, &format!("getTag(t,{code})")),
                [x.as_f64().unwrap()],
                "{what}: tag {code}"
            ),
        }
    }
}
/// The pinned hash of a file whose bytes are the ones tifffile accepted.
fn same_bytes(dir: &Path, name: &str, j: &Json, kept: bool) {
    if kept {
        return;
    }
    assert_eq!(
        fnv(&std::fs::read(dir.join(name)).unwrap()),
        j[name]["fnv"].as_str().unwrap(),
        "{name}: the file differs from the one the reference script read"
    );
}
fn double64(h: usize, w: usize) -> String {
    let (r, c) = (rows(h, w), cols(h, w));
    format!("({r}*0.5-{c}*0.25+{r}.*{c}/8)")
}
const BASE_TAGS: &str = "setTag(t,'Photometric',Tiff.Photometric.MinIsBlack); setTag(t,'BitsPerSample',8); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',Tiff.PlanarConfiguration.Chunky);";

const TINY_PAGE_TAGS: &str = "setTag(t,struct('ImageLength',4,'ImageWidth',4,'Photometric',1,'BitsPerSample',8,'SamplesPerPixel',1,'PlanarConfiguration',1,'RowsPerStrip',4));";

/// Closed integer pixel formula, as in the tifffile reference above. Each
/// page differs, so checking all pages also catches missing/duplicate links.
fn tiny_pages(e: &mut Engine, path: &Path, mode: &str, pages: usize) -> Duration {
    exec(e, &format!("t=Tiff('{}','{mode}');", quote(path)));
    let statement = if mode == "r+" {
        format!(
            "for k=1:{pages}; setDirectory(t,k); write(t,uint8(mod(reshape(0:15,4,4)+k+31,251))); end; close(t);"
        )
    } else {
        format!(
            "for k=1:{pages}; {TINY_PAGE_TAGS} write(t,uint8(mod(reshape(0:15,4,4)+k,251))); writeDirectory(t); end; close(t);"
        )
    };
    let start = Instant::now();
    exec(e, &statement);
    start.elapsed()
}

fn check_tiny_pages(e: &mut Engine, path: &Path, pages: usize, bias: usize) {
    exec(e, &format!("info=imfinfo('{}');", quote(path)));
    assert_eq!(nums(e, "numel(info)"), [pages as f64]);
    exec(e, &format!("t=Tiff('{}');", quote(path)));
    holds(
        e,
        &format!(
            "ok=true; for k=1:{pages}; ok=ok && isequal(read(t),uint8(mod(reshape(0:15,4,4)+k+{bias},251))); if k<{pages}; nextDirectory(t); end; end; ok && lastDirectory(t)"
        ),
    );
    exec(e, "close(t);");
}

#[test]
fn many_page_writes_scale_linearly() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    // Linear writes give ~2.0 (Linux) and ~2.5 (Windows); the quadratic IFD walk this
    // guards against gave 4.2 every time. A load spike can inflate one attempt, so up to
    // three attempts run and the best ratio counts.
    for mode in ["w", "r+"] {
        let mut best = f64::MAX;
        let mut seen = Vec::new();
        for _ in 0..3 {
            let mut times = [Duration::MAX; 2];
            for (i, pages) in [500, 1000].into_iter().enumerate() {
                let path = dir.path().join(format!("{mode}-{pages}.tif"));
                if mode == "r+" {
                    tiny_pages(&mut e, &path, "w", pages);
                }
                for _ in 0..3 {
                    times[i] = times[i].min(tiny_pages(&mut e, &path, mode, pages));
                }
                check_tiny_pages(&mut e, &path, pages, if mode == "r+" { 31 } else { 0 });
            }
            let ratio = times[1].as_secs_f64() / times[0].as_secs_f64();
            eprintln!(
                "{mode}: 500={:?}, 1000={:?}, ratio={ratio:.3}",
                times[0], times[1]
            );
            seen.push(times);
            best = best.min(ratio);
            if best < 2.8 {
                break;
            }
        }
        assert!(best < 2.8, "{mode}: {seen:?}, best ratio={best:.3}");
    }
}

#[test]
fn cached_walk_preserves_written_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    // Lengths and FNV-1a hashes captured from the pre-cache writer at
    // 50ac382c, using exactly these calls (no timestamps/compression).
    for (mode, size, hash) in [
        ("w", 434, "4aae0f43d37b903f"),
        ("w8", 712, "07da57e192072111"),
        ("r+", 902, "92c019a92106c9c1"),
    ] {
        let path = dir.path().join(format!("{mode}.tif"));
        tiny_pages(&mut e, &path, if mode == "r+" { "w" } else { mode }, 3);
        if mode == "r+" {
            // r+ keeps the page count. Changing a tag appends a replacement
            // IFD and relinks it into the existing multipage file.
            exec(
                &mut e,
                &format!(
                    "t=Tiff('{}','r+'); for k=1:3; setDirectory(t,k); write(t,uint8(mod(reshape(0:15,4,4)+k,251))); setTag(t,'Software','cache regression'); rewriteDirectory(t); end; close(t);",
                    quote(&path)
                ),
            );
        }
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), size, "{mode}");
        assert_eq!(fnv(&bytes), hash, "{mode}: pre-cache bytes changed");
        check_tiny_pages(&mut e, &path, 3, 0);
    }
}

#[test]
fn walk_cache_handles_rewrites_appends_navigation_and_reopen() {
    // TIFF 6.0 / BigTIFF links, and the same closed pixel formula as the
    // tifffile reference. Exercise warmed guards as well as cold ones.
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    for mode in ["w", "w8"] {
        let path = dir.path().join(format!("navigation-{mode}.tif"));
        tiny_pages(&mut e, &path, mode, 3);
        tiny_pages(&mut e, &path, "r+", 3);
        check_tiny_pages(&mut e, &path, 3, 31);
        exec(&mut e, &format!("t=Tiff('{}','r+');", quote(&path)));
        exec(
            &mut e,
            "write(t,uint8(mod(reshape(0:15,4,4)+32,251))); setDirectory(t,2); setTag(t,'Software','replacement'); rewriteDirectory(t); setDirectory(t,3); write(t,uint8(mod(reshape(0:15,4,4)+34,251))); setDirectory(t,1); write(t,uint8(mod(reshape(0:15,4,4)+32,251))); close(t);",
        );
        check_tiny_pages(&mut e, &path, 3, 31);
        // Append mode keeps the existing classic/BigTIFF header. Reopening
        // in r+ must walk the enlarged graph rather than use an old proof.
        exec(
            &mut e,
            &format!(
                "t=Tiff('{}','a'); {TINY_PAGE_TAGS} write(t,uint8(mod(reshape(0:15,4,4)+35,251))); close(t);",
                quote(&path)
            ),
        );
        tiny_pages(&mut e, &path, "r+", 4);
        check_tiny_pages(&mut e, &path, 4, 31);
    }

    let path = dir.path().join("subifds.tif");
    std::fs::copy(Path::new(DIR).join("multipage_subifd.tif"), &path).unwrap();
    exec(
        &mut e,
        &format!(
            "t=Tiff('{}','r+'); offsets=getTag(t,'SubIFD'); write(t,{}); setSubDirectory(t,offsets(1));",
            quote(&path),
            gray8(10, 12)
        ),
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray8(5, 6)));
    error(
        &mut e,
        "write(t,uint8(0))",
        "changing a SubIFD is not supported",
    );
    exec(
        &mut e,
        &format!(
            "setDirectory(t,1); write(t,{}); close(t); t=Tiff('{}');",
            gray8(10, 12),
            quote(&path)
        ),
    );
    holds(&mut e, &format!("isequal(read(t),{})", gray8(10, 12)));
    exec(&mut e, "close(t);");
}

#[test]
fn write_grey_strips_with_text_and_resolution_tags() {
    let (_guard, dir, kept) = target();
    let j = written();
    let name = "w_gray8_strips.tif";
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", gray8(37, 23)));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',37); setTag(t,'ImageWidth',23); {BASE_TAGS} setTag(t,'RowsPerStrip',8); setTag(t,'Compression',Tiff.Compression.None); setTag(t,'ImageDescription','matrust tiff object written'); setTag(t,'Software','matrust'); setTag(t,'Artist','ref'); setTag(t,'XResolution',72); setTag(t,'YResolution',37.5); setTag(t,'ResolutionUnit',Tiff.ResolutionUnit.Centimeter); setTag(t,'Orientation',1); setTag(t,'PageNumber',[0 1]);"
        ),
    );
    // Layout queries work on the tags set so far.
    assert_eq!(
        nums(
            &mut e,
            "[numberOfStrips(t) computeStrip(t,1) computeStrip(t,9) computeStrip(t,37) isTiled(t)]"
        ),
        [5., 1., 2., 5., 0.]
    );
    exec(&mut e, "write(t,A); close(t);");
    same_bytes(&dir, name, &j, kept);
    // Round trip through the read side and through imread.
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(&mut e, "isequal(read(t),A) && isa(read(t),'uint8')");
    holds(&mut e, "isequal(readEncodedStrip(t,5),A(33:37,:))");
    assert_eq!(nums(&mut e, "numberOfStrips(t)"), [5.]);
    assert_eq!(
        nums(&mut e, "getTag(t,'StripByteCounts')"),
        [184., 184., 184., 184., 115.]
    );
    assert_eq!(nums(&mut e, "getTag(t,'YResolution')"), [37.5]);
    assert_eq!(text(&mut e, "getTag(t,'Software')"), "matrust");
    if !kept {
        same_tags(&mut e, &j[name]["pages"][0], name);
    }
    exec(&mut e, "close(t);");
    #[cfg(feature = "plot-export")]
    holds(&mut e, &format!("isequal(imread('{f}'),A)"));
}

#[test]
fn write_rgb16_lzw_predictor_from_a_tag_structure() {
    let (_guard, dir, kept) = target();
    let j = written();
    let name = "w_rgb16_lzw_pred.tif";
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", rgb16(20, 31)));
    exec(
        &mut e,
        &format!(
            "s=struct('ImageLength',20,'ImageWidth',31,'Photometric',Tiff.Photometric.RGB,'BitsPerSample',16,'SamplesPerPixel',3,'PlanarConfiguration',Tiff.PlanarConfiguration.Chunky,'RowsPerStrip',7,'Compression',Tiff.Compression.LZW,'SampleFormat',Tiff.SampleFormat.UInt); t=Tiff('{f}','w'); setTag(t,s); setTag(t,317,2); t.write(A); t.close();"
        ),
    );
    same_bytes(&dir, name, &j, kept);
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(&mut e, "isequal(read(t),A) && isa(read(t),'uint16')");
    holds(&mut e, "isequal(readEncodedStrip(t,3),A(15:20,:,:))");
    assert_eq!(
        nums(
            &mut e,
            "[getTag(t,'Compression') getTag(t,317) numberOfStrips(t)]"
        ),
        [5., 2., 3.]
    );
    if !kept {
        same_tags(&mut e, &j[name]["pages"][0], name);
    }
    exec(&mut e, "close(t);");
    #[cfg(feature = "plot-export")]
    holds(&mut e, &format!("isequal(imread('{f}'),A)"));
    // A tag structure with a bad field changes nothing.
    let scratch = quote(dir.join("scratch.tif"));
    exec(
        &mut e,
        &format!("t=Tiff('{scratch}','w'); setTag(t,'ImageWidth',5);"),
    );
    error(
        &mut e,
        "setTag(t,struct('ImageLength',4,'NoSuchTag',1))",
        "setTag: 'NoSuchTag' is not a recognized TIFF tag name",
    );
    error(
        &mut e,
        "write(t,uint8(1))",
        "write: the ImageLength tag is required",
    );
    // delete closes like close: the incomplete directory is reported.
    error(
        &mut e,
        "delete(t)",
        "delete: the pending image directory was not written to the file",
    );
    holds(&mut e, "~isvalid(t)");
}

#[test]
fn write_int16_separate_planes_in_deflate_tiles() {
    let (_guard, dir, kept) = target();
    let j = written();
    let name = "w_int16_tiles_planar_deflate.tif";
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", int16_planes(40, 50)));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',40); setTag(t,'ImageWidth',50); setTag(t,'Photometric',Tiff.Photometric.RGB); setTag(t,'BitsPerSample',16); setTag(t,'SampleFormat',Tiff.SampleFormat.Int); setTag(t,'SamplesPerPixel',3); setTag(t,'PlanarConfiguration',Tiff.PlanarConfiguration.Separate); setTag(t,'TileWidth',16); setTag(t,'TileLength',16); setTag(t,'Compression',Tiff.Compression.AdobeDeflate);"
        ),
    );
    assert_eq!(
        nums(
            &mut e,
            "[numberOfTiles(t) isTiled(t) computeTile(t,[17 33]) computeTile(t,[40 50],3)]"
        ),
        [36., 1., 7., 36.]
    );
    exec(&mut e, "write(t,A); close(t);");
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(&mut e, "isequal(read(t),A) && isa(read(t),'int16')");
    // Tile 19 is the edge tile at rows 17-32, columns 33-48 of plane 2.
    holds(&mut e, "isequal(readEncodedTile(t,19),A(17:32,33:48,2))");
    assert_eq!(
        nums(&mut e, "[numberOfTiles(t) getTag(t,'Compression')]"),
        [36., 8.]
    );
    if !kept {
        same_tags_but_tables(&mut e, &j[name]["pages"][0], name);
    }
    exec(&mut e, "close(t);");
}

/// As `same_tags`, without the offsets and byte counts of compressed data
/// whose size follows the zlib version.
fn same_tags_but_tables(e: &mut Engine, j: &Json, what: &str) {
    let mut j = j.clone();
    let tags = j.as_object_mut().unwrap();
    for code in ["273", "279", "324", "325"] {
        tags.remove(code);
    }
    same_tags(e, &j, what);
}

#[test]
fn write_bigtiff_packbits_strips_in_any_order() {
    let (_guard, dir, kept) = target();
    let j = written();
    let name = "w8_runs8_packbits.tif";
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", runs8(30, 40)));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w8'); setTag(t,'ImageLength',30); setTag(t,'ImageWidth',40); {BASE_TAGS} setTag(t,'RowsPerStrip',4); setTag(t,'Compression',Tiff.Compression.PackBits);"
        ),
    );
    exec(
        &mut e,
        "for k=numberOfStrips(t):-1:1, writeEncodedStrip(t,k,A((k-1)*4+1:min(k*4,30),:)); end; close(t);",
    );
    same_bytes(&dir, name, &j, kept);
    // A BigTIFF header: version 43, 8-byte offsets.
    let bytes = std::fs::read(dir.join(name)).unwrap();
    assert_eq!(&bytes[..8], [b'I', b'I', 43, 0, 8, 0, 0, 0]);
    // BigTIFF: the directory and the values outside it on 8-byte boundaries.
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let ifd = u64_at(8) as usize;
    assert_eq!(ifd % 8, 0, "directory at {ifd}");
    let size = |typ: u16| match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        _ => 8,
    };
    let mut outside = 0;
    for k in 0..u64_at(ifd) as usize {
        let entry = ifd + 8 + 20 * k;
        let typ = u16::from_le_bytes([bytes[entry + 2], bytes[entry + 3]]);
        if u64_at(entry + 4) * size(typ) > 8 {
            outside += 1;
            let at = u64_at(entry + 12);
            assert_eq!(at % 8, 0, "the value of entry {k} is at {at}");
        }
    }
    assert!(outside >= 2, "{outside} values outside the directory");
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(&mut e, "isequal(read(t),A)");
    assert_eq!(nums(&mut e, "numberOfStrips(t)"), [8.]);
    // The strips were written last to first.
    holds(&mut e, "all(diff(getTag(t,'StripOffsets'))<0)");
    if !kept {
        same_tags(&mut e, &j[name]["pages"][0], name);
    }
    // No imread round trip here: imread reads classic TIFF files only (it
    // does not accept the BigTIFF header).
    exec(&mut e, "close(t);");
}

#[test]
fn write_three_directories_bilevel_double_tile_and_palette() {
    let (_guard, dir, kept) = target();
    let j = written();
    let name = "w_multi.tif";
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(
        &mut e,
        &format!(
            "A={}; D={}; P={}; map=[(0:255)'/255 (255:-1:0)'/255 mod((0:255)'*7,256)/255];",
            bilevel(19, 21),
            double64(5, 7),
            noise8(12, 10, 1)
        ),
    );
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',19); setTag(t,'ImageWidth',21); setTag(t,'Photometric',Tiff.Photometric.MinIsWhite); setTag(t,'BitsPerSample',1); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',5); write(t,A); writeDirectory(t);"
        ),
    );
    // The new directory starts empty.
    error(
        &mut e,
        "writeEncodedTile(t,1,D)",
        "writeEncodedTile: the ImageLength tag is required",
    );
    // One 16-by-16 LZW tile of doubles; the 5-by-7 data are padded.
    exec(
        &mut e,
        "setTag(t,'ImageLength',5); setTag(t,'ImageWidth',7); setTag(t,'Photometric',Tiff.Photometric.MinIsBlack); setTag(t,'BitsPerSample',64); setTag(t,'SampleFormat',Tiff.SampleFormat.IEEEFP); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'TileWidth',16); setTag(t,'TileLength',16); setTag(t,'Compression',Tiff.Compression.LZW); writeEncodedTile(t,1,D); writeDirectory(t);",
    );
    exec(
        &mut e,
        "setTag(t,'ImageLength',12); setTag(t,'ImageWidth',10); setTag(t,'Photometric',Tiff.Photometric.Palette); setTag(t,'BitsPerSample',8); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',12); setTag(t,'ColorMap',map); write(t,P); close(t);",
    );
    same_bytes(&dir, name, &j, kept);
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(
        &mut e,
        "isequal(read(t),A) && islogical(read(t)) && ~lastDirectory(t)",
    );
    if !kept {
        same_tags(&mut e, &j[name]["pages"][0], "w_multi page 1");
    }
    exec(&mut e, "nextDirectory(t);");
    holds(
        &mut e,
        "isequal(read(t),D) && isa(read(t),'double') && isTiled(t)",
    );
    holds(&mut e, "isequal(readEncodedTile(t,1),D)");
    if !kept {
        same_tags(&mut e, &j[name]["pages"][1], "w_multi page 2");
    }
    exec(&mut e, "nextDirectory(t);");
    holds(
        &mut e,
        "isequal(read(t),P) && lastDirectory(t) && currentDirectory(t)==3",
    );
    holds(&mut e, "max(max(abs(getTag(t,'ColorMap')-map)))<1e-15");
    if !kept {
        same_tags(&mut e, &j[name]["pages"][2], "w_multi page 3");
    }
    exec(&mut e, "close(t);");
}

#[test]
fn append_to_a_big_endian_file_and_update_in_place() {
    let (_guard, dir, kept) = target();
    let j = written();
    // Mode 'a': a PackBits uint16 image after the directory of a big-endian file.
    let name = "a_be_append.tif";
    std::fs::copy(Path::new(DIR).join("float32_tiles_be.tif"), dir.join(name)).unwrap();
    let f = quote(dir.join(name));
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", gray16(9, 11)));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','a'); setTag(t,'ImageLength',9); setTag(t,'ImageWidth',11); setTag(t,'Photometric',Tiff.Photometric.MinIsBlack); setTag(t,'BitsPerSample',16); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',4); setTag(t,'Compression',Tiff.Compression.PackBits); write(t,A); close(t);"
        ),
    );
    same_bytes(&dir, name, &j, kept);
    assert_eq!(
        &std::fs::read(dir.join(name)).unwrap()[..4],
        [b'M', b'M', 0, 42]
    );
    exec(
        &mut e,
        &format!("t=Tiff('{f}'); F=read(t); nextDirectory(t);"),
    );
    holds(
        &mut e,
        "isequal(read(t),A) && lastDirectory(t) && isa(F,'single')",
    );
    if !kept {
        same_tags(&mut e, &j[name]["pages"][1], name);
    }
    exec(&mut e, "close(t);");

    // Mode 'r+': new text tags, then one strip replaced where it lies.
    let name = "rplus.tif";
    std::fs::copy(Path::new(DIR).join("gray8_strips.tif"), dir.join(name)).unwrap();
    let f = quote(dir.join(name));
    exec(&mut e, &format!("G={};", gray8(37, 23)));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','r+'); before=getTag(t,'StripOffsets'); setTag(t,'Software','matrust r+'); setTag(t,'Artist','someone'); rewriteDirectory(t);"
        ),
    );
    assert_eq!(text(&mut e, "getTag(t,'Software')"), "matrust r+");
    holds(
        &mut e,
        "isequal(read(t),G) && isequal(getTag(t,'StripOffsets'),before)",
    );
    let size = std::fs::metadata(dir.join(name)).unwrap().len();
    exec(&mut e, "writeEncodedStrip(t,2,255-G(9:16,:)); close(t);");
    // Same size: the strip was overwritten and no directory was added.
    assert_eq!(std::fs::metadata(dir.join(name)).unwrap().len(), size);
    exec(&mut e, &format!("t=Tiff('{f}'); G(9:16,:)=255-G(9:16,:);"));
    holds(
        &mut e,
        "isequal(read(t),G) && isequal(getTag(t,'StripOffsets'),before)",
    );
    assert_eq!(text(&mut e, "getTag(t,'Artist')"), "someone");
    assert_eq!(
        text(&mut e, "getTag(t,'ImageDescription')"),
        "matrust tiff object fixture"
    );
    exec(&mut e, "close(t);");
    // A tag set in mode 'r+' is saved by close as well, and seen by getTag before.
    exec(
        &mut e,
        &format!("t=Tiff('{f}','r+'); setTag(t,'Make','maker');"),
    );
    assert_eq!(text(&mut e, "getTag(t,'Make')"), "maker");
    exec(&mut e, &format!("close(t); t=Tiff('{f}');"));
    assert_eq!(text(&mut e, "getTag(t,'Make')"), "maker");
    holds(&mut e, "isequal(read(t),G)");
    // The file as it is now is the one the reference script read.
    same_bytes(&dir, name, &j, kept);
    if !kept {
        same_tags(&mut e, &j[name]["pages"][0], name);
    }
    exec(&mut e, "close(t);");
}

#[test]
fn write_side_required_tags_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = quote(dir.path().join("e.tif"));
    let mut e = Engine::default();
    // Each required tag is named when it is missing.
    let required = [
        ("ImageLength", "4"),
        ("ImageWidth", "6"),
        ("Photometric", "Tiff.Photometric.MinIsBlack"),
        ("BitsPerSample", "8"),
        ("SamplesPerPixel", "1"),
        ("PlanarConfiguration", "Tiff.PlanarConfiguration.Chunky"),
    ];
    exec(&mut e, &format!("t=Tiff('{f}','w');"));
    for (name, value) in required {
        error(
            &mut e,
            "write(t,zeros(4,6,'uint8'))",
            &format!(
                "write: the {name} tag is required: set it with setTag(t, '{name}', value) before writing image data"
            ),
        );
        exec(&mut e, &format!("setTag(t,'{name}',{value});"));
    }
    error(
        &mut e,
        "write(t,zeros(4,6,'uint8'))",
        "write: the RowsPerStrip tag (strips) or the TileWidth and TileLength tags (tiles) are required",
    );
    exec(&mut e, "setTag(t,'TileWidth',16);");
    error(
        &mut e,
        "numberOfTiles(t)",
        "numberOfTiles: the TileLength tag is required with TileWidth",
    );
    exec(&mut e, "setTag(t,'TileLength',16);");
    error(
        &mut e,
        "writeEncodedStrip(t,1,zeros(4,6,'uint8'))",
        "writeEncodedStrip: the image is organized in tiles (TileWidth, TileLength), not strips",
    );
    error(
        &mut e,
        "writeEncodedTile(t,2,zeros(4,6,'uint8'))",
        "writeEncodedTile: tile number 2 is out of range: the image has 1 tile",
    );
    // Data class and size must match the tags.
    error(
        &mut e,
        "write(t,zeros(4,6))",
        "write: the image data are double but BitsPerSample 8 with SampleFormat UInt stores uint8 data",
    );
    error(
        &mut e,
        "write(t,zeros(4,5,'uint8'))",
        "write: the image data are 4-by-5-by-1 but the tags describe 4-by-6-by-1",
    );
    error(
        &mut e,
        "writeEncodedTile(t,1,zeros(4,6,3,'uint8'))",
        "writeEncodedTile: the tile data have 3 samples per pixel but a tile of this image holds 1",
    );
    // Settings the writer does not support are named.
    exec(&mut e, "setTag(t,'Compression',Tiff.Compression.JPEG);");
    error(
        &mut e,
        "write(t,zeros(4,6,'uint8'))",
        "write: Compression JPEG (7) is not supported for writing; None, LZW, PackBits, Deflate and AdobeDeflate are",
    );
    exec(
        &mut e,
        "setTag(t,'Compression',Tiff.Compression.Deflate); setTag(t,'BitsPerSample',4);",
    );
    error(
        &mut e,
        "write(t,zeros(4,6,'uint8'))",
        "write: BitsPerSample 4 is not supported for writing",
    );
    exec(
        &mut e,
        "setTag(t,'BitsPerSample',8); setTag(t,'SamplesPerPixel',3);",
    );
    error(
        &mut e,
        "write(t,zeros(4,6,3,'uint8'))",
        "SamplesPerPixel must be their sum",
    );
    exec(
        &mut e,
        "setTag(t,'ExtraSamples',[Tiff.ExtraSamples.Unspecified Tiff.ExtraSamples.Unspecified]);",
    );
    exec(&mut e, "write(t,zeros(4,6,3,'uint8'));");
    // Once data are written the layout is fixed; other tags still change.
    error(
        &mut e,
        "setTag(t,'ImageWidth',7)",
        "setTag: the ImageWidth tag cannot be changed after image data has been written",
    );
    exec(
        &mut e,
        "setTag(t,'ImageWidth',6); setTag(t,'Software','x');",
    );
    // Tag values are checked.
    error(
        &mut e,
        "setTag(t,'NoSuchTag',1)",
        "setTag: 'NoSuchTag' is not a recognized TIFF tag name",
    );
    error(
        &mut e,
        "setTag(t,'Orientation',1.5)",
        "setTag: the value of the Orientation tag must be a whole number",
    );
    error(
        &mut e,
        "setTag(t,'Software',5)",
        "setTag: the value of the Software tag must be text",
    );
    error(
        &mut e,
        "setTag(t,'StripOffsets',8)",
        "setTag: the StripOffsets tag is set by the write functions",
    );
    error(
        &mut e,
        "setTag(t,'SubIFD',1)",
        "setTag: writing SubIFDs is not supported yet",
    );
    error(
        &mut e,
        "setTag(t,'JPEGQuality',90)",
        "setTag: setting the JPEGQuality tag is not supported",
    );
    error(
        &mut e,
        "setTag(t,'ImageWidth')",
        "setTag: expected setTag(t, tagId, value) or setTag(t, tagStruct)",
    );
    error(
        &mut e,
        "rewriteDirectory(t,1)",
        "rewriteDirectory: expected rewriteDirectory(t)",
    );
    exec(&mut e, "close(t);");
    error(
        &mut e,
        "setTag(t,'Software','y')",
        "setTag: the Tiff object is closed",
    );
    // The file holds the image: 4-by-6, three samples, one Deflate tile.
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(
        &mut e,
        "isequal(read(t),zeros(4,6,3,'uint8')) && isTiled(t)",
    );
    assert_eq!(nums(&mut e, "getTag(t,'ExtraSamples')"), [0., 0.]);
    exec(&mut e, "close(t);");

    // close reports a directory that cannot be written, and still closes.
    exec(
        &mut e,
        &format!("t=Tiff('{f}','w'); setTag(t,'ImageWidth',3);"),
    );
    error(
        &mut e,
        "close(t)",
        "close: the pending image directory was not written to the file: the ImageLength tag is required",
    );
    error(
        &mut e,
        "writeDirectory(t)",
        "writeDirectory: the Tiff object is closed",
    );
    // Mode 'r+' needs a file and keeps the directories the file has.
    error(
        &mut e,
        &format!("t=Tiff('{}','r+')", quote(dir.path().join("missing.tif"))),
        "Tiff: unable to open file",
    );
    let keep = write(&dir, "keep.tif", &tiny(0));
    exec(&mut e, &format!("t=Tiff('{keep}','r+');"));
    error(
        &mut e,
        "writeDirectory(t)",
        "writeDirectory: mode 'r+' changes the image directories a file has",
    );
    // Larger strip data are cut with a warning; the image keeps its size.
    let warned = e
        .execute("writeEncodedStrip(t,1,uint8([1 2 3; 4 5 6; 7 8 9]))")
        .unwrap()
        .output
        .join("");
    assert!(
        warned.contains(
            "Warning: writeEncodedStrip: the data are 3-by-3 but strip 1 holds 2-by-2 pixels"
        ),
        "{warned}"
    );
    assert_eq!(nums(&mut e, "read(t)"), [1., 4., 2., 5.]);
    exec(&mut e, "close(t);");
    // Mode 'a' refuses a file that is not a TIFF file, and leaves it alone.
    let text_file = write(&dir, "notes.txt", b"plain text, not an image");
    error(
        &mut e,
        &format!("t=Tiff('{text_file}','a')"),
        "is not a TIFF file (no TIFF or BigTIFF header); mode 'a' appends to a TIFF file",
    );
    assert_eq!(
        std::fs::read(dir.path().join("notes.txt")).unwrap(),
        b"plain text, not an image"
    );
    // A cleared object closes: its directory is written.
    let g = quote(dir.path().join("cleared.tif"));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{g}','w'); setTag(t,'ImageLength',2); setTag(t,'ImageWidth',2); {BASE_TAGS} setTag(t,'RowsPerStrip',2); write(t,uint8([1 2; 3 4])); clear t; u=Tiff('{g}');"
        ),
    );
    assert_eq!(nums(&mut e, "read(u)"), [1., 3., 2., 4.]);
    exec(&mut e, "close(u);");
}

#[test]
fn writing_is_cancellable() {
    let dir = tempfile::tempdir().unwrap();
    let f = quote(dir.path().join("big.tif"));
    let mut e = Engine::default();
    // 3000-by-3000 uint16 noise through LZW takes well over 100 ms. The image
    // is built in steps: one statement would pass the 256 MiB evaluation budget.
    exec(
        &mut e,
        &format!(
            "r=(0:2999)'; c=0:2999; A=mod(r*c,8191); A=A+r*7919; A=A+c*104729; A=uint16(mod(A,65536)); clear r c; t=Tiff('{f}','w'); setTag(t,'ImageLength',3000); setTag(t,'ImageWidth',3000); setTag(t,'Photometric',1); setTag(t,'BitsPerSample',16); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',3000); setTag(t,'Compression',Tiff.Compression.LZW);"
        ),
    );
    let cancel = e.cancellation();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        cancel.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let outcome = e.execute("write(t,A);");
    let elapsed = started.elapsed();
    stopper.join().unwrap();
    e.cancellation().store(false, Ordering::Relaxed);
    let message = match outcome {
        Ok(_) => panic!("write: finished in {elapsed:?} before the 20 ms cancel"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains("cancelled"), "{message}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    // The object stays usable: the same write then runs to the end.
    let started = Instant::now();
    exec(&mut e, "write(t,A); close(t);");
    eprintln!(
        "write, 3000 x 3000 uint16 in one LZW strip, uncancelled: {:?}",
        started.elapsed()
    );
    exec(&mut e, &format!("t=Tiff('{f}'); B=read(t); close(t);"));
    holds(&mut e, "isequal(A,B)");
}

/// The workspace memory limit set to `bytes` on a running engine.
fn set_memory(e: &mut Engine, bytes: usize) {
    let mut limits = e.limits_active();
    limits.memory_bytes = bytes;
    e.limits_set(limits);
}

#[test]
fn write_side_memory_is_charged_before_it_is_taken() {
    const MIB: usize = 1 << 20;
    let dir = tempfile::tempdir().unwrap();

    // Mode 'r+': 64 private BYTE tags all pointing at one 16 MiB value. The
    // copies would take 1 GiB; they are charged before any is made.
    let mut entries = vec![
        (256u16, 3u16, 1u32, 2u32),
        (257, 3, 1, 2),
        (258, 3, 1, 8),
        (262, 3, 1, 1),
        (273, 4, 1, 0),
        (278, 3, 1, 2),
        (279, 4, 1, 4),
    ];
    entries.extend((0..64).map(|k| (65000 + k, 1, 16 << 20, 0)));
    let at = data_at(entries.len());
    entries[4].3 = at;
    for x in &mut entries[7..] {
        x.3 = at + 4;
    }
    let mut data = vec![10u8, 20, 30, 40];
    data.resize(4 + (16 << 20), 7);
    let path = write(&dir, "shared.tif", &tiff(&entries, 0, &data));
    drop(data);
    let mut e = with_memory(64 * MIB);
    exec(&mut e, &format!("t=Tiff('{path}','r+');"));
    let started = Instant::now();
    error(
        &mut e,
        "setTag(t,'Software','x')",
        "setTag: the tag values of the image directory take 1073",
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(e.workspace_bytes() <= 64 * MIB);
    holds(&mut e, "isequal(read(t),uint8([10 20;30 40]))");
    exec(&mut e, "close(t);");

    // A detached writer is charged in full: a second 4 MB tag that fits
    // the room left but not with the first one is refused, and the
    // refused tag is not kept. (Byte tags: char arrays stop at 64 Ki.)
    let f = quote(dir.path().join("two.tif"));
    let mut e = Engine::default();
    exec(
        &mut e,
        &format!(
            "s1=ones(1,4e6,'uint8'); s2=2*ones(1,4e6,'uint8'); t=Tiff('{f}','w'); setTag(t,'XMP',s1); clear s1;"
        ),
    );
    let limit = e.workspace_bytes() + 2_000_000;
    set_memory(&mut e, limit);
    for statement in [
        "setTag(t,'Photoshop',s2)",
        "setTag(t,struct('Make','maker','Photoshop',s2))",
    ] {
        error(&mut e, statement, "exceed the workspace memory limit");
        assert!(e.workspace_bytes() <= limit, "{statement}");
    }
    set_memory(&mut e, 1 << 34);
    exec(
        &mut e,
        &format!(
            "setTag(t,'Photoshop',uint8(9)); setTag(t,'ImageLength',2); setTag(t,'ImageWidth',2); {BASE_TAGS} setTag(t,'RowsPerStrip',2); write(t,uint8([1 2; 3 4])); close(t); u=Tiff('{f}');"
        ),
    );
    assert_eq!(nums(&mut e, "getTag(u,'Photoshop')"), [9.]);
    // The 4 MB XMP value (read back as text, too long for a char row).
    let size = std::fs::metadata(dir.path().join("two.tif")).unwrap().len();
    assert!((4_000_000..4_001_000).contains(&size), "{size}");
    assert!(
        e.execute("getTag(u,'Make')").is_err(),
        "the refused Make tag was kept"
    );
    exec(&mut e, "close(u);");

    // Compression: the raw strip and the worst-case compressed one are
    // charged together. 10^6 bytes of noise: 1.9 MB of room hold the raw
    // strip, not raw plus PackBits (>= 1.008 MB), LZW (>= 1.5 MB) or
    // Deflate (>= 1 MB plus the compressor state).
    let mut e = Engine::default();
    exec(&mut e, &format!("A={};", noise8(1000, 1000, 1)));
    for (k, compression) in ["None", "PackBits", "LZW", "Deflate"].iter().enumerate() {
        let f = quote(dir.path().join(format!("c{k}.tif")));
        exec(
            &mut e,
            &format!(
                "t=Tiff('{f}','w'); setTag(t,'ImageLength',1000); setTag(t,'ImageWidth',1000); {BASE_TAGS} setTag(t,'RowsPerStrip',1000); setTag(t,'Compression',Tiff.Compression.{compression});"
            ),
        );
        let base = e.workspace_bytes();
        set_memory(&mut e, base + 1_900_000);
        if *compression == "None" {
            exec(&mut e, "write(t,A);");
        } else {
            error(
                &mut e,
                "write(t,A)",
                "write: a strip or tile of the image exceeds the workspace memory limit",
            );
            set_memory(&mut e, base + 4_000_000);
            exec(&mut e, "write(t,A);");
        }
        set_memory(&mut e, 1 << 34);
        exec(&mut e, &format!("close(t); u=Tiff('{f}');"));
        holds(&mut e, "isequal(read(u),A)");
        exec(&mut e, "close(u);");
    }
}

#[test]
fn write_side_fill_order_counts_and_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    // FillOrder 2 (LSB2MSB): the first pixel is the low-order bit.
    for (fill, byte) in [(1, 0x80u8), (2, 0x01)] {
        let path = dir.path().join(format!("fill{fill}.tif"));
        let f = quote(&path);
        exec(
            &mut e,
            &format!(
                "t=Tiff('{f}','w'); setTag(t,'ImageLength',1); setTag(t,'ImageWidth',8); setTag(t,'Photometric',Tiff.Photometric.MinIsBlack); setTag(t,'BitsPerSample',1); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',1); setTag(t,'FillOrder',{fill}); write(t,logical([1 0 0 0 0 0 0 0])); close(t); u=Tiff('{f}');"
            ),
        );
        holds(&mut e, "isequal(read(u),logical([1 0 0 0 0 0 0 0]))");
        let at = nums(&mut e, "getTag(u,'StripOffsets')")[0] as usize;
        exec(&mut e, "close(u);");
        assert_eq!(std::fs::read(&path).unwrap()[at], byte, "FillOrder {fill}");
    }

    // Strip and tile counts past usize or past the cap are refused.
    let f = quote(dir.path().join("huge.tif"));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',4294967295); setTag(t,'ImageWidth',4294967295); setTag(t,'Photometric',1); setTag(t,'BitsPerSample',8); setTag(t,'SamplesPerPixel',256); setTag(t,'ExtraSamples',zeros(1,255)); setTag(t,'PlanarConfiguration',2); setTag(t,'TileWidth',16); setTag(t,'TileLength',16);"
        ),
    );
    for statement in ["numberOfTiles(t)", "write(t,zeros(2,2,256,'uint8'))"] {
        error(
            &mut e,
            statement,
            "the image would have more strips or tiles than can be counted",
        );
    }
    // Its directory cannot be written, so close(t) errors: a new engine.
    let mut e = Engine::default();
    let f = quote(dir.path().join("huge2.tif"));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',4294967295); setTag(t,'ImageWidth',4294967295); {BASE_TAGS} setTag(t,'TileWidth',16); setTag(t,'TileLength',16);"
        ),
    );
    error(
        &mut e,
        "numberOfTiles(t)",
        "the image would have 72057594037927936 strips or tiles; at most 4194304 are written",
    );
    // A tag value over 16 MiB is refused when it is set.
    exec(&mut e, "s=zeros(1,16777217,'uint8');");
    error(
        &mut e,
        "setTag(t,'XMP',s)",
        "takes 16777217 bytes; a tag value holds at most 16777216 bytes",
    );
    exec(&mut e, "clear s;");
    let mut e = Engine::default();

    // Mode 'r+' on a directory without RowsPerStrip: one strip (TIFF 6.0
    // default 2^32-1), which setTag may restate but not change.
    let at = data_at(6);
    let bytes = tiff(
        &[
            (256, 3, 1, 2),
            (257, 3, 1, 2),
            (258, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 4, 1, at),
            (279, 4, 1, 4),
        ],
        0,
        &[10, 20, 30, 40],
    );
    let path = write(&dir, "no_rows.tif", &bytes);
    exec(&mut e, &format!("t=Tiff('{path}','r+');"));
    error(
        &mut e,
        "setTag(t,'RowsPerStrip',1)",
        "setTag: the RowsPerStrip tag cannot be changed after image data has been written",
    );
    exec(
        &mut e,
        "setTag(t,'RowsPerStrip',4294967295); writeEncodedStrip(t,1,uint8([1 2; 3 4])); close(t);",
    );
    exec(&mut e, &format!("t=Tiff('{path}');"));
    holds(
        &mut e,
        "isequal(read(t),uint8([1 2;3 4])) && numberOfStrips(t)==1",
    );
    exec(&mut e, "close(t);");
}

#[test]
fn write_side_finalization_tags_and_tables_are_admitted() {
    let dir = tempfile::tempdir().unwrap();
    let small = |e: &mut Engine, f: &str| {
        exec(
            e,
            &format!(
                "t=Tiff('{f}','w'); s=ones(1,4e6,'uint8'); setTag(t,'XMP',s); clear s; setTag(t,'ImageLength',2); setTag(t,'ImageWidth',2); {BASE_TAGS} setTag(t,'RowsPerStrip',2); write(t,uint8([1 2;3 4]));"
            ),
        );
    };

    // Writing a directory copies its 4 MB of tag values and serializes
    // them once more: refused when the workspace leaves no room for that.
    for (k, statement) in ["close(t)", "writeDirectory(t)", "rewriteDirectory(t)"]
        .iter()
        .enumerate()
    {
        let mut e = Engine::default();
        let f = quote(dir.path().join(format!("dir{k}.tif")));
        small(&mut e, &f);
        let limit = e.workspace_bytes() + 1_000_000;
        set_memory(&mut e, limit);
        error(
            &mut e,
            statement,
            "writing the image directory would exceed the workspace memory limit",
        );
        assert!(e.workspace_bytes() <= limit, "{statement}");
        set_memory(&mut e, 1 << 34);
        // close(t) closes the object all the same; the others keep it.
        if *statement != "close(t)" {
            exec(&mut e, &format!("{statement}; close(t);"));
            exec(&mut e, &format!("u=Tiff('{f}'); x=read(u); close(u);"));
            holds(&mut e, "isequal(x,uint8([1 2;3 4]))");
        }
    }

    // setTag: a 3 MB uint8 value is converted to doubles (24 MB) first;
    // that is charged before the conversion. Over 16 MiB is refused first.
    let mut e = Engine::default();
    let f = quote(dir.path().join("big_tag.tif"));
    exec(
        &mut e,
        &format!("t=Tiff('{f}','w'); s=ones(1,3e6,'uint8'); h=zeros(1,16777217,'uint8');"),
    );
    let limit = e.workspace_bytes() + 10_000_000;
    set_memory(&mut e, limit);
    error(
        &mut e,
        "setTag(t,'XMP',s)",
        "exceed the workspace memory limit",
    );
    error(
        &mut e,
        "setTag(t,'XMP',h)",
        "takes 16777217 bytes; a tag value holds at most 16777216 bytes",
    );
    assert!(e.workspace_bytes() <= limit);
    set_memory(&mut e, 1 << 34);
    exec(&mut e, "clear h; setTag(t,'XMP',s); clear t s;");

    // FillOrder fixes how 1-bit data were packed: frozen, default included.
    let path = dir.path().join("fill.tif");
    let f = quote(&path);
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w'); setTag(t,'ImageLength',1); setTag(t,'ImageWidth',8); setTag(t,'Photometric',Tiff.Photometric.MinIsBlack); setTag(t,'BitsPerSample',1); setTag(t,'SamplesPerPixel',1); setTag(t,'PlanarConfiguration',1); setTag(t,'RowsPerStrip',1); write(t,logical([1 0 0 0 0 0 0 0]));"
        ),
    );
    error(
        &mut e,
        "setTag(t,'FillOrder',2)",
        "cannot be changed after image data has been written",
    );
    exec(
        &mut e,
        &format!("setTag(t,'FillOrder',1); close(t); u=Tiff('{f}');"),
    );
    holds(&mut e, "isequal(read(u),logical([1 0 0 0 0 0 0 0]))");
    exec(&mut e, "close(u);");

    // The strip tables (200 strips: 6400 bytes) are made while the first
    // 6400-byte strip is alive: 9600 bytes of room hold either, not both.
    let mut e = Engine::default();
    let f = quote(dir.path().join("tables.tif"));
    exec(
        &mut e,
        &format!(
            "A=zeros(200,6400,'uint8'); t=Tiff('{f}','w'); setTag(t,'ImageLength',200); setTag(t,'ImageWidth',6400); {BASE_TAGS} setTag(t,'RowsPerStrip',1);"
        ),
    );
    let base = e.workspace_bytes();
    for statement in ["write(t,A)", "writeEncodedStrip(t,1,A(1,:))"] {
        set_memory(&mut e, base + 9600);
        error(
            &mut e,
            statement,
            "the strip or tile tables of the image exceed the workspace memory limit",
        );
    }
    set_memory(&mut e, base + 20_000);
    exec(&mut e, "write(t,A);");
    set_memory(&mut e, 1 << 34);
    exec(&mut e, &format!("close(t); u=Tiff('{f}');"));
    holds(&mut e, "isequal(read(u),A)");
    exec(&mut e, "close(u);");

    // LZW: 10^4 bytes of noise, at most 15009 compressed, plus the string
    // table (128 KiB) the coder allocates besides its output.
    let mut e = Engine::default();
    let f = quote(dir.path().join("lzw.tif"));
    exec(
        &mut e,
        &format!(
            "A={}; t=Tiff('{f}','w'); setTag(t,'ImageLength',100); setTag(t,'ImageWidth',100); {BASE_TAGS} setTag(t,'RowsPerStrip',100); setTag(t,'Compression',Tiff.Compression.LZW);",
            noise8(100, 100, 1)
        ),
    );
    let base = e.workspace_bytes();
    set_memory(&mut e, base + 100_000);
    error(
        &mut e,
        "write(t,A)",
        "a strip or tile of the image exceeds the workspace memory limit",
    );
    set_memory(&mut e, base + 200_000);
    exec(&mut e, "write(t,A);");
    set_memory(&mut e, 1 << 34);
    exec(&mut e, &format!("close(t); u=Tiff('{f}');"));
    holds(&mut e, "isequal(read(u),A)");
    exec(&mut e, "close(u);");

    // BigTIFF: 8-byte table entries; over 2^21 strips the table would pass
    // the 16 MiB a tag value may hold.
    let f = quote(dir.path().join("many.tif"));
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','w8'); setTag(t,'ImageLength',2097152); setTag(t,'ImageWidth',1); {BASE_TAGS} setTag(t,'RowsPerStrip',1);"
        ),
    );
    assert_eq!(nums(&mut e, "numberOfStrips(t)"), [2097152.]);
    exec(&mut e, "setTag(t,'ImageLength',2097153);");
    error(
        &mut e,
        "numberOfStrips(t)",
        "the image would have 2097153 strips or tiles; a BigTIFF image holds at most 2097152",
    );
    exec(
        &mut e,
        "setTag(t,'ImageLength',1); write(t,uint8(5)); close(t);",
    );
}

#[test]
fn set_tag_charges_double_tags_and_payloads_kept_for_undo() {
    let dir = tempfile::tempdir().unwrap();
    // Review 26b4 item 4: 10^6 SMinSampleValue doubles are alive three
    // times at once (the doubles, their bits, the stored bytes): 24 MB.
    // 20 MB of room is refused, 26 MB is enough.
    let mut e = Engine::default();
    let f = quote(dir.path().join("smin.tif"));
    exec(&mut e, &format!("t=Tiff('{f}','w'); v=(1:1e6)/7;"));
    let base = e.workspace_bytes();
    for tag in ["SMinSampleValue", "SMaxSampleValue"] {
        set_memory(&mut e, base + 20_000_000);
        error(
            &mut e,
            &format!("setTag(t,'{tag}',v)"),
            "exceed the workspace memory limit",
        );
        assert!(e.workspace_bytes() <= base + 20_000_000, "{tag}");
        set_memory(&mut e, base + 26_000_000);
        exec(
            &mut e,
            &format!("setTag(t,'{tag}',v); setTag(t,'{tag}',0);"),
        );
    }
    set_memory(&mut e, 1 << 34);
    exec(&mut e, "clear t v;");

    // Review 26b4 item 5: a structure replaces a 4 MB ICCProfile with one
    // byte, then sets a 4 MB XMP value (36 MB to convert). The replaced
    // profile is kept for the undo: 34 MB of room besides the writer is
    // refused, 37 MB is enough.
    for (room, fits) in [(34_000_000, false), (37_000_000, true)] {
        let mut e = Engine::default();
        let f = quote(dir.path().join(format!("undo{room}.tif")));
        exec(
            &mut e,
            &format!(
                "t=Tiff('{f}','w'); s1=ones(1,4e6,'uint8'); setTag(t,'ICCProfile',s1); clear s1; s2=2*ones(1,4e6,'uint8');"
            ),
        );
        let limit = e.workspace_bytes() + room;
        set_memory(&mut e, limit);
        let statement = "setTag(t,struct('ICCProfile',uint8(1),'XMP',s2))";
        if fits {
            exec(&mut e, &format!("{statement};"));
        } else {
            error(&mut e, statement, "exceed the workspace memory limit");
        }
        assert!(e.workspace_bytes() <= limit, "{room}");
        set_memory(&mut e, 1 << 34);
        exec(&mut e, "clear t s2;");
    }
}

#[test]
fn help_examples_of_the_tiff_page_run() {
    let help = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/assets/help/functions.md"
    ))
    .unwrap()
    .replace("\r\n", "\n");
    let page = help
        .split("\n## ")
        .find(|p| p.starts_with("Tiff\n"))
        .expect("the Tiff help page");
    let mut results = Vec::new();
    for line in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
        let mut e = Engine::default();
        // The generic help suite tests the missing-codec diagnostic.
        // Still verify the written pixels through Tiff in that build.
        #[cfg(not(feature = "plot-export"))]
        let fallback = line.replace("A=imread(f);", "r=Tiff(f,'r'); A=read(r); close(r);");
        #[cfg(not(feature = "plot-export"))]
        let line = fallback.as_str();
        let shown = e
            .execute(line)
            .unwrap_or_else(|err| panic!("{line}: {err}"))
            .output
            .join("");
        results.push(shown);
    }
    assert_eq!(results.len(), 5);
    // The two write-side examples: values read back from the written files.
    for (shown, expected) in [
        (&results[3], "1     4     2     5     3     6"),
        (&results[4], "2    20   109   101"),
    ] {
        assert!(
            shown.split_whitespace().collect::<Vec<_>>()
                == expected.split_whitespace().collect::<Vec<_>>()[..]
                || shown
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .ends_with(&expected.split_whitespace().collect::<Vec<_>>()),
            "{shown}"
        );
    }
}

#[test]
fn short_vector_tags_charge_twelve_bytes_per_element() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    let n = 100_000usize;
    exec(
        &mut e,
        &format!("t = Tiff('out.tif', 'w'); bps = 8 * ones(1, {n}); sf = ones(1, {n});"),
    );

    // 11 B/element passes the old 10 B/element check, but must fail at 12 B/element.
    let tight_limit = e.workspace_bytes() + 11 * n;
    set_memory(&mut e, tight_limit);
    error(
        &mut e,
        "setTag(t, 'BitsPerSample', bps)",
        "exceed the workspace memory limit",
    );
    error(
        &mut e,
        "setTag(t, 'SampleFormat', sf)",
        "exceed the workspace memory limit",
    );

    // With 12 B/element + writer overhead, setTag succeeds.
    let ok_limit = e.workspace_bytes() + 12 * n + 4096;
    set_memory(&mut e, ok_limit);
    exec(&mut e, "setTag(t, 'BitsPerSample', bps);");
    let ok_limit2 = e.workspace_bytes() + 14 * n + 4096;
    set_memory(&mut e, ok_limit2);
    exec(&mut e, "setTag(t, 'SampleFormat', sf);");
    set_memory(&mut e, 1 << 34);
    exec(&mut e, "clear t bps sf;");
}

#[test]
fn methods_on_cell_indexed_tiff_and_videoreader() {
    let mut e = open("gray8_strips.tif");
    // Tiff object stored inside a cell: statement, expression and multi-output forms.
    exec(&mut e, "c = {t};");
    exec(&mut e, "A1 = read(t);");
    exec(&mut e, "A2 = read(c{1});");
    exec(&mut e, "read(c{1}); A3 = ans;");
    exec(&mut e, "[RGB1, a1] = readRGBAImage(t);");
    exec(&mut e, "[RGB2, a2] = readRGBAImage(c{1});");
    exec(&mut e, "readRGBAImage(c{1}); RGB3 = ans;");
    exec(&mut e, "w1 = getTag(t, 'ImageWidth');");
    exec(&mut e, "w2 = getTag(c{1}, 'ImageWidth');");
    exec(&mut e, "getTag(c{1}, 'ImageWidth'); w3 = ans;");
    holds(
        &mut e,
        "isequal(A1, A2) && isequal(A1, A3) && isequal(RGB1, RGB2) && isequal(RGB1, RGB3) && isequal(a1, a2) && w1 == 23 && w2 == 23 && w3 == 23",
    );
    // VideoReader in a cell still routes read(cv{1}) to VideoReader even while a Tiff object is open.
    let dir = tempfile::tempdir().unwrap();
    let avi = quote(dir.path().join("tiny.avi"));
    exec(
        &mut e,
        &format!(
            "vw = VideoWriter('{avi}', 'Uncompressed AVI'); \
             open(vw); \
             F = uint8(cat(3, [10 20; 30 40], [50 60; 70 80], [90 100; 110 120])); \
             writeVideo(vw, F); \
             close(vw); \
             vr = VideoReader('{avi}'); \
             cv = {{vr}}; \
             V1 = read(cv{{1}}); \
             read(cv{{1}}); V2 = ans; \
             close(c{{1}});",
        ),
    );
    holds(&mut e, "isequal(V1, F) && isequal(V2, F)");
    error(&mut e, "read(c{1})", "read: the Tiff object is closed");
}

#[cfg(feature = "plot-export")]
#[test]
fn imread_and_imfinfo_read_bigtiff_w8() {
    let dir = tempfile::tempdir().unwrap();
    let s8 = quote(dir.path().join("u8.tif"));
    let s16 = quote(dir.path().join("u16.tif"));
    let mut e = Engine::default();
    exec(
        &mut e,
        &format!(
            "A8 = uint8([1 2 3 4; 50 100 150 255; 7 8 9 10]); \
             t8 = Tiff('{s8}', 'w8'); \
             setTag(t8, struct('ImageLength', 3, 'ImageWidth', 4, \
                 'Photometric', Tiff.Photometric.MinIsBlack, \
                 'BitsPerSample', 8, 'SamplesPerPixel', 1, \
                 'RowsPerStrip', 3, \
                 'PlanarConfiguration', Tiff.PlanarConfiguration.Chunky, \
                 'Compression', Tiff.Compression.None)); \
             write(t8, A8); close(t8); \
             B8 = imread('{s8}'); \
             i8 = imfinfo('{s8}'); \
             A16 = uint16([0 1000 65535; 123 4567 32768]); \
             t16 = Tiff('{s16}', 'w8'); \
             setTag(t16, struct('ImageLength', 2, 'ImageWidth', 3, \
                 'Photometric', Tiff.Photometric.MinIsBlack, \
                 'BitsPerSample', 16, 'SamplesPerPixel', 1, \
                 'RowsPerStrip', 2, \
                 'PlanarConfiguration', Tiff.PlanarConfiguration.Chunky, \
                 'Compression', Tiff.Compression.None)); \
             write(t16, A16); close(t16); \
             B16 = imread('{s16}'); \
             i16 = imfinfo('{s16}');",
        ),
    );
    holds(
        &mut e,
        "isequal(B8, A8) && isa(B8, 'uint8') && strcmp(i8.Format, 'tif') && i8.Width == 4 && i8.Height == 3 && i8.BitDepth == 8 && isequal(i8.FormatSignature, [73 73 43 0])",
    );
    holds(
        &mut e,
        "isequal(B16, A16) && isa(B16, 'uint16') && strcmp(i16.Format, 'tif') && i16.Width == 3 && i16.Height == 2 && i16.BitDepth == 16 && isequal(i16.FormatSignature, [73 73 43 0])",
    );
}

/// Reference: the same statements in an engine with no Tiff object open. The
/// by-value Tiff dispatch looks at the first argument of `disp`, `read`,
/// `close`, ... while a Tiff object is open; an argument with a side effect
/// must still be evaluated once.
#[test]
fn open_tiff_leaves_other_first_arguments_evaluated_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lines.txt"), "line1\nline2\nline3\n").unwrap();
    let lines = quote(dir.path().join("lines.txt"));
    let run = |e: &mut Engine| -> Vec<String> {
        let mut shown = Vec::new();
        for statement in [
            "rng(0); r1 = rand; r2 = rand; rng(0); disp(rand)".to_string(),
            "r3 = rand; g = @rand; rng(0); disp(g())".to_string(),
            "r4 = rand;".to_string(),
            format!("fid = fopen('{lines}'); disp(fgetl(fid))"),
            "l2 = fgetl(fid); fclose(fid);".to_string(),
        ] {
            let output = e
                .execute(&statement)
                .unwrap_or_else(|err| panic!("{statement}: {err}"))
                .output
                .join("");
            shown.push(output);
        }
        // A failing multi-output call may not consume a second line either.
        exec(e, &format!("fid = fopen('{lines}');"));
        let _ = e.execute("[x1, x2] = read(fgetl(fid));");
        exec(e, "l3 = fgetl(fid); fclose(fid);");
        holds(
            e,
            "r1 ~= r2 && r3 == r2 && r4 == r2 && strcmp(l2, 'line2') && ~strcmp(l3, 'line3')",
        );
        shown
    };
    let mut plain = Engine::default();
    let expected = run(&mut plain);
    assert!(expected[3].contains("line1"), "{expected:?}");
    let mut e = open("gray8_strips.tif");
    assert_eq!(run(&mut e), expected);

    // Plain workspace access still routes by value: literal, variable and
    // `end` subscripts of a cell holding the Tiff object.
    exec(
        &mut e,
        "A = read(t); c = {7, t}; k = 2; read(c{k}); Ak = ans; read(c{end}); Ae = ans; \
         [Rk, ak] = readRGBAImage(c{k}); [R, a] = readRGBAImage(t);",
    );
    holds(
        &mut e,
        "isequal(Ak, A) && isequal(Ae, A) && isequal(Rk, R) && isequal(ak, a)",
    );
}

#[test]
fn r_plus_strip_writes_keep_the_file_structure() {
    // Second review 12-07 (TIFF 6.0 section 2, BigTIFF layout): mode 'r+'
    // rewrites a strip where it lies only when that place is inside the
    // file, after the header and clear of the directory, its values stored
    // apart and the other strips. A crafted StripOffsets elsewhere sends
    // the strip to the end of the file; a valid one stays in place.
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    // A 2-by-2 uint8 image [10 20;30 40] in one 4-byte strip at `strip`,
    // after an 8-byte ImageDescription stored apart.
    let text_at = data_at(8);
    let real = text_at + 8;
    let one_strip = |strip: u32| {
        tiff(
            &[
                (256, 3, 1, 2),
                (257, 3, 1, 2),
                (258, 3, 1, 8),
                (262, 3, 1, 1),
                (270, 2, 8, text_at),
                (273, 4, 1, strip),
                (278, 3, 1, 2),
                (279, 4, 1, 4),
            ],
            0,
            b"crafted\0\x0a\x14\x1e\x28",
        )
    };
    let crafted = [
        ("the header", 2),
        ("the first-directory field", 4),
        ("the directory", 8),
        ("the StripOffsets entry", 8 + 2 + 12 * 5),
        ("the next-directory field", text_at - 4),
        ("the ImageDescription value", text_at + 2),
        ("bytes past the end", real + 2),
        ("1e9 on a small file", 1_000_000_000),
    ];
    for (k, (label, strip)) in crafted.into_iter().enumerate() {
        let path = dir.path().join(format!("crafted{k}.tif"));
        let before = one_strip(strip);
        std::fs::write(&path, &before).unwrap();
        let f = quote(&path);
        exec(
            &mut e,
            &format!("t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2;3 4]));"),
        );
        // Nothing the file held changed: the strip went to its (even) end.
        let after = std::fs::read(&path).unwrap();
        assert_eq!(&after[..before.len()], &before[..], "{label}");
        assert_eq!(&after[before.len()..], [1, 2, 3, 4], "{label}");
        exec(&mut e, "close(t);");
        // Closing links the new directory into the header; the byte order
        // and version stay.
        let after = std::fs::read(&path).unwrap();
        assert!(after.len() < 4096, "{label}: {} bytes", after.len());
        assert_eq!(&after[..4], &before[..4], "{label}");
        exec(&mut e, &format!("t=Tiff('{f}');"));
        holds(
            &mut e,
            &format!(
                "isequal(read(t),uint8([1 2;3 4])) && getTag(t,'StripOffsets')=={} && strcmp(getTag(t,'ImageDescription'),'crafted')",
                before.len()
            ),
        );
        exec(&mut e, "close(t);");
    }

    // A valid strip is rewritten where it lies: same offset, same size, no
    // new directory.
    let path = dir.path().join("valid.tif");
    let before = one_strip(real);
    std::fs::write(&path, &before).unwrap();
    let f = quote(&path);
    exec(
        &mut e,
        &format!("t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2;3 4])); close(t);"),
    );
    let after = std::fs::read(&path).unwrap();
    let real = real as usize;
    assert_eq!(after.len(), before.len());
    assert_eq!(&after[..real], &before[..real]);
    assert_eq!(&after[real..], [1, 2, 3, 4]);
    exec(&mut e, &format!("t=Tiff('{f}');"));
    holds(
        &mut e,
        &format!("isequal(read(t),uint8([1 2;3 4])) && getTag(t,'StripOffsets')=={real}"),
    );
    exec(&mut e, "close(t);");

    // Two 2-byte strips (SHORT tables): side by side both stay in place;
    // sharing one place, the written strip moves and the other keeps its data.
    let at = data_at(7);
    let two_strips = |second: u32| {
        tiff(
            &[
                (256, 3, 1, 2),
                (257, 3, 1, 2),
                (258, 3, 1, 8),
                (262, 3, 1, 1),
                (273, 3, 2, at | second << 16),
                (278, 3, 1, 1),
                (279, 3, 2, 2 | 2 << 16),
            ],
            0,
            &[10, 20, 30, 40],
        )
    };
    let path = dir.path().join("adjacent.tif");
    let before = two_strips(at + 2);
    std::fs::write(&path, &before).unwrap();
    let f = quote(&path);
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2])); writeEncodedStrip(t,2,uint8([3 4])); close(t); t=Tiff('{f}');"
        ),
    );
    assert_eq!(std::fs::metadata(&path).unwrap().len(), before.len() as u64);
    holds(
        &mut e,
        &format!(
            "isequal(read(t),uint8([1 2;3 4])) && isequal(getTag(t,'StripOffsets'),[{at} {}])",
            at + 2
        ),
    );
    exec(&mut e, "close(t);");
    let path = dir.path().join("shared.tif");
    let before = two_strips(at);
    std::fs::write(&path, &before).unwrap();
    let f = quote(&path);
    exec(
        &mut e,
        &format!(
            "t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2])); close(t); t=Tiff('{f}');"
        ),
    );
    holds(
        &mut e,
        &format!(
            "isequal(read(t),uint8([1 2;10 20])) && isequal(getTag(t,'StripOffsets'),[{} {at}])",
            before.len()
        ),
    );
    exec(&mut e, "close(t);");

    // BigTIFF: a strip stored inside the 16-byte header moves to the end.
    let mut big = vec![b'I', b'I', 43, 0, 8, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0, 0];
    let entries: [(u16, u16, u64, u64); 7] = [
        (256, 3, 1, 2),
        (257, 3, 1, 2),
        (258, 3, 1, 8),
        (262, 3, 1, 1),
        (273, 16, 1, 12),
        (278, 3, 1, 2),
        (279, 16, 1, 4),
    ];
    big.extend((entries.len() as u64).to_le_bytes());
    for (tag, typ, count, value) in entries {
        big.extend(tag.to_le_bytes());
        big.extend(typ.to_le_bytes());
        big.extend(count.to_le_bytes());
        big.extend(value.to_le_bytes());
    }
    big.extend(0u64.to_le_bytes());
    big.extend([10, 20, 30, 40]);
    let path = dir.path().join("big.tif");
    std::fs::write(&path, &big).unwrap();
    let f = quote(&path);
    exec(
        &mut e,
        &format!("t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2;3 4]));"),
    );
    let after = std::fs::read(&path).unwrap();
    assert_eq!(&after[..big.len()], &big[..]);
    assert_eq!(&after[big.len()..], [1, 2, 3, 4]);
    exec(&mut e, &format!("close(t); t=Tiff('{f}');"));
    holds(
        &mut e,
        &format!(
            "isequal(read(t),uint8([1 2;3 4])) && getTag(t,'StripOffsets')=={}",
            big.len()
        ),
    );
    exec(&mut e, "close(t);");
}

#[test]
fn r_plus_strip_writes_keep_the_other_directories() {
    // Close review 12-07 item 1 (TIFF 6.0 section 2, SubIFDs of TIFF
    // technical note 1): a crafted StripOffsets of page 1 that points at
    // another page's directory, a SubIFD or another page's value stored
    // apart sends the strip to the end of the file; that structure stays.
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    // A classic little-endian directory: entry count, entries, next field.
    let ifd = |entries: &[(u16, u16, u32, u32)], next: u32| {
        let mut b = (entries.len() as u16).to_le_bytes().to_vec();
        for &(tag, typ, count, value) in entries {
            b.extend(tag.to_le_bytes());
            b.extend(typ.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(value.to_le_bytes());
        }
        b.extend(next.to_le_bytes());
        b
    };
    // The 7 tags of a 2-by-2 uint8 grey image in one 4-byte strip at `at`.
    let page = |at: u32| -> Vec<(u16, u16, u32, u32)> {
        vec![
            (256, 3, 1, 2),
            (257, 3, 1, 2),
            (258, 3, 1, 8),
            (262, 3, 1, 1),
            (273, 4, 1, at),
            (278, 3, 1, 2),
            (279, 4, 1, 4),
        ]
    };
    let header = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
    let pixels = [10u8, 20, 30, 40];
    // Writes page 1 in mode 'r+' and checks that `kept` (a range of the
    // file) did not change and that page 1 reads the new pixels from the
    // end of the old file (or in place, at `stays`).
    fn check(
        e: &mut Engine,
        dir: &tempfile::TempDir,
        name: &str,
        before: Vec<u8>,
        kept: std::ops::Range<usize>,
        stays: Option<usize>,
    ) {
        let path = dir.path().join(name);
        std::fs::write(&path, &before).unwrap();
        let f = quote(&path);
        exec(
            e,
            &format!("t=Tiff('{f}','r+'); writeEncodedStrip(t,1,uint8([1 2;3 4])); close(t);"),
        );
        let after = std::fs::read(&path).unwrap();
        assert_eq!(&after[kept.clone()], &before[kept], "{name}");
        let at = match stays {
            Some(at) => {
                assert_eq!(after.len(), before.len(), "{name}");
                at
            }
            None => before.len(),
        };
        assert_eq!(&after[at..at + 4], [1, 2, 3, 4], "{name}");
        exec(e, &format!("t=Tiff('{f}');"));
        holds(
            e,
            &format!("isequal(read(t),uint8([1 2;3 4])) && getTag(t,'StripOffsets')=={at}"),
        );
    }

    // 1. Page 1's strip at page 2's directory (98..188); page 2's strip at 188.
    let mut b = header.clone();
    b.extend(ifd(&page(98), 98));
    assert_eq!(b.len(), 98);
    b.extend(ifd(&page(188), 0));
    b.extend(pixels);
    check(&mut e, &dir, "page.tif", b, 98..192, None);
    exec(&mut e, "setDirectory(t,2);");
    holds(
        &mut e,
        "isequal(read(t),uint8([10 20;30 40])) && getTag(t,'StripOffsets')==188 && numberOfStrips(t)==1",
    );
    exec(&mut e, "close(t);");

    // 2. Page 1's strip at its SubIFD (110..200); the SubIFD's strip at 200.
    let mut b = header.clone();
    let mut first = page(110);
    first.push((330, 4, 1, 110));
    b.extend(ifd(&first, 0));
    assert_eq!(b.len(), 110);
    b.extend(ifd(&page(200), 0));
    b.extend(pixels);
    check(&mut e, &dir, "subifd.tif", b, 110..204, None);
    exec(&mut e, "close(t);");

    // 3. Page 1's strip at page 2's ImageDescription (8 bytes at 200).
    let mut b = header.clone();
    b.extend(ifd(&page(200), 98));
    let mut second = page(208);
    second.insert(4, (270, 2, 8, 200));
    b.extend(ifd(&second, 0));
    assert_eq!(b.len(), 200);
    b.extend(b"crafted\0");
    b.extend(pixels);
    check(&mut e, &dir, "text.tif", b, 98..212, None);
    exec(&mut e, "setDirectory(t,2);");
    holds(
        &mut e,
        "strcmp(getTag(t,'ImageDescription'),'crafted') && isequal(read(t),uint8([10 20;30 40]))",
    );
    exec(&mut e, "close(t);");

    // 4. Page 1's strip at page 2's strip (188..192) moves too.
    let mut b = header.clone();
    b.extend(ifd(&page(188), 98));
    b.extend(ifd(&page(188), 0));
    b.extend(pixels);
    check(&mut e, &dir, "shared.tif", b, 98..192, None);
    exec(&mut e, "setDirectory(t,2); A = read(t); close(t);");
    holds(&mut e, "isequal(A,uint8([10 20;30 40]))");

    // 5. Valid two-page file: page 1's own strip (188..192) is rewritten in
    // place; page 2 (strip at 192) keeps its directory and pixels.
    let mut b = header.clone();
    b.extend(ifd(&page(188), 98));
    b.extend(ifd(&page(192), 0));
    b.extend(pixels);
    b.extend(pixels);
    check(&mut e, &dir, "valid.tif", b, 0..188, Some(188));
    exec(&mut e, "setDirectory(t,2); A = read(t); close(t);");
    holds(&mut e, "isequal(A,uint8([10 20;30 40]))");
}
