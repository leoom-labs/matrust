#![cfg(feature = "openexr")]

//! exrinfo / exrread / exrwrite. Reference: tool/refs/image/image_exr.py - fixtures written
//! by the OpenEXR reference library (Python binding 3.5.5), float16/float32 roundings from
//! NumPy casts, YC -> RGB from the OpenEXR TechnicalIntroduction formula. Never MATLAB.
//! Pixel formulas below restate the script (y = row from 0, x = column from 0).
use matrust::Engine;
use serde_json::Value as Json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture(name: &str) -> String {
    quote(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/image/exr")
            .join(name),
    )
}
fn reference() -> Json {
    serde_json::from_str(include_str!("fixtures/image/exr/expected.json")).unwrap()
}
fn quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "''"))
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "matrust-exr-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn file(&self, n: &str) -> String {
        quote(&self.0.join(n))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}\n{err}"));
}
fn values(e: &mut Engine, s: &str) -> Vec<f64> {
    run(e, &format!("actual__=double({s});"));
    e.variables["actual__"].data().to_vec()
}
fn truth(e: &mut Engine, s: &str) {
    assert_eq!(values(e, s), [1.], "{s}");
}
fn error(e: &mut Engine, s: &str) -> String {
    e.execute(s)
        .err()
        .unwrap_or_else(|| panic!("{s} should fail"))
}
fn close(actual: &[f64], expected: &[f64], tol: f64) {
    assert_eq!(actual.len(), expected.len());
    for (j, (a, b)) in actual.iter().zip(expected).enumerate() {
        let same = a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() <= tol;
        assert!(same, "index {j}: {a} != {b}");
    }
}
fn json_values(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|x| match x.as_str() {
            Some("Inf") => f64::INFINITY,
            Some("-Inf") => f64::NEG_INFINITY,
            _ => x.as_f64().unwrap(),
        })
        .collect()
}
/// Column-major H x W x C values from a per-pixel formula.
fn image(h: usize, w: usize, planes: &[&dyn Fn(f64, f64) -> f64]) -> Vec<f64> {
    let mut out = Vec::new();
    for f in planes {
        for x in 0..w {
            for y in 0..h {
                out.push(f(y as f64, x as f64));
            }
        }
    }
    out
}

#[test]
fn exrinfo_fields_of_openexr_fixture() {
    // Reference: rgba_zip.exr written by the OpenEXR library (header values set by the script).
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("info = exrinfo({});", fixture("rgba_zip.exr")),
    );
    assert_eq!(values(&mut e, "numel(info)"), [1.]);
    assert_eq!(values(&mut e, "info.DataWindow"), [2., 3., 7., 6.]);
    assert_eq!(values(&mut e, "info.DisplayWindow"), [0., 0., 9., 9.]);
    truth(
        &mut e,
        "isstring(info.FileName) && endsWith(info.FileName, \"rgba_zip.exr\")",
    );
    truth(&mut e, "info.PartName == \"\"");
    truth(&mut e, "info.PartType == \"Scanline\"");
    truth(&mut e, "info.Compression == \"ZIP\"");
    truth(&mut e, "info.LineOrder == \"TopDown\"");
    truth(&mut e, "isequal(info.Views, \"\")");
    truth(&mut e, "isequal(info.TileInfo, \"\")");
    truth(&mut e, "islogical(info.IsDeepData) && ~info.IsDeepData");
    assert_eq!(values(&mut e, "info.PixelAspectRatio"), [1.5]);
    assert_eq!(values(&mut e, "info.ScreenWindowCenter"), [0.25, -0.5]);
    assert_eq!(values(&mut e, "info.ScreenWindowWidth"), [2.]);
    truth(&mut e, "istable(info.ChannelInfo)");
    truth(
        &mut e,
        "isequal(info.ChannelInfo.Properties.RowNames, {'A';'B';'G';'R';'Z'})",
    );
    truth(
        &mut e,
        "isequal(info.ChannelInfo.PixelType, [\"half\";\"half\";\"half\";\"half\";\"single\"])",
    );
    assert_eq!(values(&mut e, "info.ChannelInfo.XSubSampling'"), [1.; 5]);
    assert_eq!(values(&mut e, "info.ChannelInfo.YSubSampling'"), [1.; 5]);
    truth(&mut e, "info.AttributeInfo.owner == \"matrust-test\"");
    assert_eq!(values(&mut e, "info.AttributeInfo.exposureBias"), [0.5]);
}

#[test]
fn exrinfo_multipart_tiled_fixture() {
    // Reference: multipart.exr (OpenEXR library): tiled PIZ part + scanline RLE bottom-up part.
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("info = exrinfo({});", fixture("multipart.exr")),
    );
    assert_eq!(values(&mut e, "size(info)"), [2., 1.]);
    truth(
        &mut e,
        "info(1).PartName == \"beauty\" && info(2).PartName == \"ids\"",
    );
    truth(
        &mut e,
        "info(1).PartType == \"Tiled\" && info(2).PartType == \"Scanline\"",
    );
    truth(
        &mut e,
        "info(1).Compression == \"PIZ\" && info(2).Compression == \"RLE\"",
    );
    truth(&mut e, "info(2).LineOrder == \"BottomUp\"");
    assert_eq!(
        values(
            &mut e,
            "[info(1).TileInfo.TileWidth info(1).TileInfo.TileHeight]"
        ),
        [4., 2.]
    );
    truth(&mut e, "info(1).TileInfo.LevelMode == \"SingleLevel\"");
    truth(
        &mut e,
        "info(1).TileInfo.LevelRoundingMode == \"RoundDown\"",
    );
    assert_eq!(values(&mut e, "info(1).DataWindow"), [0., 0., 6., 4.]);
    truth(
        &mut e,
        "isequal(info(2).ChannelInfo.PixelType, [\"half\";\"uint32\"])",
    );
}

#[test]
fn exrread_rgba_alpha_and_channels() {
    let (h, w) = (4, 6);
    let r = |y: f64, x: f64| (y * 6. + x) / 8.;
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("[I, a] = exrread({});", fixture("rgba_zip.exr")),
    );
    truth(&mut e, "isa(I, 'single') && isa(a, 'single')");
    assert_eq!(values(&mut e, "size(I)"), [4., 6., 3.]);
    let expected = image(h, w, &[&r, &|y, x| -r(y, x), &|y, x| r(y, x) * 0.25 + 1.]);
    close(&values(&mut e, "I"), &expected, 0.);
    close(
        &values(&mut e, "a"),
        &image(h, w, &[&|_, x| (x + 1.) / 8.]),
        0.,
    );
    // Explicit channels: in the given order; alpha is then empty.
    run(
        &mut e,
        &format!(
            "[J, b] = exrread({}, 'Channels', [\"B\" \"R\"]);",
            fixture("rgba_zip.exr")
        ),
    );
    truth(&mut e, "isempty(b) && isequal(size(J), [4 6 2])");
    close(
        &values(&mut e, "J"),
        &image(h, w, &[&|y, x| r(y, x) * 0.25 + 1., &r]),
        0.,
    );
    run(
        &mut e,
        &format!("Z = exrread({}, Channels=\"Z\");", fixture("rgba_zip.exr")),
    );
    truth(&mut e, "isa(Z, 'single') && isequal(size(Z), [4 6])");
    close(
        &values(&mut e, "Z"),
        &image(h, w, &[&|y, x| 1000.5 + y * 6. + x]),
        0.,
    );
}

#[test]
fn exrread_parts_by_index_and_name() {
    let (h, w) = (5, 7);
    let rb = |y: f64, x: f64| y * 10. + x + 0.125;
    let mut e = Engine::default();
    let f = fixture("multipart.exr");
    run(&mut e, &format!("I = exrread({f});"));
    close(
        &values(&mut e, "I"),
        &image(h, w, &[&rb, &|y, x| 2. * rb(y, x), &|y, x| -rb(y, x)]),
        0.,
    );
    run(
        &mut e,
        &format!("ids = exrread({f}, PartIdentifier=\"ids\", Channels=\"id\");"),
    );
    truth(&mut e, "isa(ids, 'uint32')");
    close(
        &values(&mut e, "ids"),
        &image(h, w, &[&|y, x| 4e9 + y * 100. + x]),
        0.,
    );
    run(&mut e, &format!("Y = exrread({f}, PartIdentifier=2);"));
    truth(&mut e, "isa(Y, 'single')");
    close(
        &values(&mut e, "Y"),
        &image(h, w, &[&|y, x| x / 4. - y]),
        0.,
    );
    let err = error(&mut e, &format!("exrread({f}, PartIdentifier=3)"));
    assert!(err.contains("integer from 1 to 2"), "{err}");
    let err = error(&mut e, &format!("exrread({f}, PartIdentifier=\"nope\")"));
    assert!(err.contains("no part named 'nope'"), "{err}");
    let err = error(
        &mut e,
        &format!("exrread({f}, PartIdentifier=2, Channels=[\"Y\" \"id\"])"),
    );
    assert!(err.contains("mix unsigned-integer"), "{err}");
}

#[test]
fn exrread_luminance_chroma_to_rgb() {
    // Reference: expected.json yc_rgb (NumPy, OpenEXR TechnicalIntroduction YC formula).
    let mut e = Engine::default();
    run(&mut e, &format!("I = exrread({});", fixture("yc.exr")));
    assert_eq!(values(&mut e, "size(I)"), [3., 4., 3.]);
    close(
        &values(&mut e, "I"),
        &json_values(&reference()["yc_rgb"]),
        2e-7,
    );
}

#[test]
fn exrwrite_round_trip_per_output_type() {
    // Reference: NumPy float16 / float32 casts of the same doubles (expected.json).
    let j = reference();
    let input = json_values(&j["half_in"]);
    let list = input
        .iter()
        .map(|v| format!("{v:e}"))
        .collect::<Vec<_>>()
        .join(" ");
    let t = Temp::new();
    let mut e = Engine::default();
    run(&mut e, &format!("x = [{list}];"));
    run(&mut e, &format!("exrwrite(x, {});", t.file("half.exr")));
    run(&mut e, &format!("h = exrread({});", t.file("half.exr")));
    truth(&mut e, "isa(h, 'single')");
    close(&values(&mut e, "h"), &json_values(&j["half_out"]), 0.);
    run(
        &mut e,
        &format!(
            "exrwrite(x, {}, OutputType=\"single\");",
            t.file("single.exr")
        ),
    );
    close(
        &values(&mut e, &format!("exrread({})", t.file("single.exr"))),
        &json_values(&j["single_out"]),
        0.,
    );
    run(
        &mut e,
        &format!("info = exrinfo({});", t.file("single.exr")),
    );
    truth(&mut e, "info.ChannelInfo.PixelType == \"single\"");
    // uint32: round half away from zero, saturate, NaN -> 0 (the numeric conversion rule).
    run(&mut e, "u = [-3 0.5 1.5 2.4999 4294967295.4 5e9 NaN 7];");
    run(
        &mut e,
        &format!(
            "exrwrite(u, {}, OutputType='uint32', Channels='id');",
            t.file("u.exr")
        ),
    );
    run(
        &mut e,
        &format!("v = exrread({}, Channels='id');", t.file("u.exr")),
    );
    truth(&mut e, "isa(v, 'uint32')");
    close(
        &values(&mut e, "v"),
        &[0., 1., 2., 2., 4294967295., 4294967295., 0., 7.],
        0.,
    );
}

#[test]
fn exrwrite_alpha_channels_and_cells() {
    let t = Temp::new();
    let mut e = Engine::default();
    let f = t.file("rgba.exr");
    run(
        &mut e,
        "I = reshape(0:59, 4, 5, 3) / 64; A = reshape(1:20, 4, 5) / 32;",
    );
    run(
        &mut e,
        &format!("exrwrite(I, {f}, Alpha=A, OutputType=\"single\");"),
    );
    run(
        &mut e,
        &format!("[J, B] = exrread({f}); info = exrinfo({f});"),
    );
    truth(&mut e, "isequal(double(J), I) && isequal(double(B), A)");
    truth(
        &mut e,
        "isequal(info.ChannelInfo.Properties.RowNames, {'A';'B';'G';'R'})",
    );
    // A labelled channel subset: no R/G/B/Y, so a default read fails.
    let g = t.file("depth.exr");
    run(
        &mut e,
        &format!("exrwrite(I(:,:,1), {g}, Channels=\"depth\", OutputType=\"single\");"),
    );
    let err = error(&mut e, &format!("exrread({g})"));
    assert!(err.contains("none of the channels R, G, B or Y"), "{err}");
    truth(
        &mut e,
        &format!("isequal(double(exrread({g}, Channels=\"depth\")), I(:,:,1))"),
    );
    // Cell input: each channel its own class and output type.
    let c = t.file("cell.exr");
    run(
        &mut e,
        "ids = uint32(reshape(1:12, 3, 4) * 1000); z = single(reshape(1:12, 3, 4)) / 3;",
    );
    run(
        &mut e,
        &format!(
            "exrwrite({{ids, z}}, {c}, Channels=[\"id\" \"Z\"], OutputType=[\"uint32\" \"single\"]);"
        ),
    );
    run(&mut e, &format!("info = exrinfo({c});"));
    truth(
        &mut e,
        "isequal(info.ChannelInfo.PixelType, [\"single\";\"uint32\"])",
    );
    truth(
        &mut e,
        &format!("isequal(exrread({c}, Channels=\"id\"), ids)"),
    );
    truth(&mut e, &format!("isequal(exrread({c}, Channels=\"Z\"), z)"));
    // Four labelled channels from a numeric array.
    let m = t.file("multi.exr");
    run(
        &mut e,
        &format!("exrwrite(cat(3, I, A), {m}, Channels=[\"R\" \"G\" \"B\" \"A\"]);"),
    );
    run(&mut e, &format!("[K, L] = exrread({m});"));
    truth(
        &mut e,
        "isequal(size(K), [4 5 3]) && max(abs(double(K(:)) - reshape(I, [], 1))) < 1e-3",
    );
    truth(&mut e, "max(abs(double(L(:)) - A(:))) < 1e-3");
}

#[test]
fn exrwrite_tiled_scanline_windows_and_line_order() {
    let t = Temp::new();
    let mut e = Engine::default();
    run(&mut e, "I = single(reshape(1:35, 5, 7)) / 4;");
    let f = t.file("tiled.exr");
    run(
        &mut e,
        &format!(
            "exrwrite(I, {f}, TileDimensions=[3 2], OutputType='single', DataWindow=[10 20 16 24], DisplayWindow=[0 0 99 49]);"
        ),
    );
    run(&mut e, &format!("info = exrinfo({f});"));
    truth(
        &mut e,
        "info.PartType == \"Tiled\" && info.TileInfo.TileWidth == 3 && info.TileInfo.TileHeight == 2",
    );
    assert_eq!(values(&mut e, "info.DataWindow"), [10., 20., 16., 24.]);
    assert_eq!(values(&mut e, "info.DisplayWindow"), [0., 0., 99., 49.]);
    truth(&mut e, &format!("isequal(exrread({f}), I)"));
    let g = t.file("bottom.exr");
    run(
        &mut e,
        &format!("exrwrite(I, {g}, LineOrder=\"BottomUp\", OutputType='single');"),
    );
    run(&mut e, &format!("info = exrinfo({g});"));
    truth(
        &mut e,
        "info.LineOrder == \"BottomUp\" && info.PartType == \"Scanline\"",
    );
    truth(&mut e, &format!("isequal(exrread({g}), I)"));
    let tb = t.file("tiledbottom.exr");
    run(
        &mut e,
        &format!(
            "exrwrite(I, {tb}, LineOrder=\"BottomUp\", TileDimensions=[2 2], OutputType='single');"
        ),
    );
    truth(&mut e, &format!("isequal(exrread({tb}), I)"));
}

#[test]
fn exrwrite_every_documented_compression() {
    // Half data (multiples of 1/64 in [0, 1)): lossless modes must return it exactly; the
    // lossy B44/DWA modes are checked against a loose error bound only.
    let t = Temp::new();
    let mut e = Engine::default();
    run(
        &mut e,
        "I = mod(reshape(0:(32*24*3-1), 32, 24, 3) * 7, 64) / 64;",
    );
    for (mode, lossless) in [
        ("None", true),
        ("RLE", true),
        ("ZIPS", true),
        ("ZIP", true),
        ("PIZ", true),
        ("PXR24", true),
        ("B44", false),
        ("B44A", false),
        ("DWAA", false),
        ("DWAB", false),
    ] {
        for tiles in ["", ", TileDimensions=[8 8]"] {
            let f = t.file(&format!("c_{mode}{}.exr", tiles.len()));
            run(
                &mut e,
                &format!("exrwrite(I, {f}, Compression=\"{mode}\"{tiles});"),
            );
            run(&mut e, &format!("info = exrinfo({f});"));
            truth(&mut e, &format!("info.Compression == \"{mode}\""));
            let err = values(
                &mut e,
                &format!("max(abs(double(exrread({f})) - I), [], 'all')"),
            )[0];
            if lossless {
                assert_eq!(err, 0., "{mode}{tiles}");
            } else {
                assert!(err < 0.5, "{mode}{tiles}: {err}");
            }
        }
    }
}

#[test]
fn exrwrite_append_parts() {
    let t = Temp::new();
    let mut e = Engine::default();
    let f = t.file("parts.exr");
    run(&mut e, "a = single(magic(4)); b = single(magic(4)') * 2;");
    run(&mut e, &format!("exrwrite(a, {f}, OutputType='single');"));
    run(
        &mut e,
        &format!("exrwrite(b, {f}, AppendToFile=true, OutputType='single');"),
    );
    run(&mut e, &format!("info = exrinfo({f});"));
    assert_eq!(values(&mut e, "numel(info)"), [2.]);
    truth(
        &mut e,
        "info(1).PartName == \"Part_0\" && info(2).PartName == \"Part_1\"",
    );
    run(
        &mut e,
        &format!(
            "exrwrite(a + 1, {f}, AppendToFile=1, PartName=\"third\", OutputType='single', Compression='PIZ');"
        ),
    );
    run(&mut e, &format!("info = exrinfo({f});"));
    truth(&mut e, "numel(info) == 3 && info(3).PartName == \"third\"");
    truth(
        &mut e,
        &format!("isequal(exrread({f}, PartIdentifier=\"Part_1\"), b)"),
    );
    truth(
        &mut e,
        &format!("isequal(exrread({f}, PartIdentifier=\"third\"), a + 1)"),
    );
    truth(
        &mut e,
        &format!("isequal(exrread({f}, PartIdentifier=1), a)"),
    );
    // Overwrite (AppendToFile false) replaces the file.
    run(&mut e, &format!("exrwrite(b, {f}, OutputType='single');"));
    truth(&mut e, &format!("numel(exrinfo({f})) == 1"));
}

#[test]
fn exr_error_messages() {
    let t = Temp::new();
    let mut e = Engine::default();
    let missing = t.file("missing.exr");
    let err = error(&mut e, &format!("exrinfo({missing})"));
    assert!(err.contains("unable to find file"), "{err}");
    let err = error(&mut e, &format!("exrread({missing})"));
    assert!(err.contains("unable to find file"), "{err}");
    let err = error(
        &mut e,
        &format!("exrread({}, Channels=\"Q\")", fixture("rgba_zip.exr")),
    );
    assert!(err.contains("channel 'Q' is not in part 1"), "{err}");
    let err = error(&mut e, &format!("exrwrite(ones(2), {})", t.file("x.png")));
    assert!(err.contains("extension .exr"), "{err}");
    let f = t.file("x.exr");
    let err = error(&mut e, &format!("exrwrite(ones(2,2,2), {f})"));
    assert!(err.contains("specify Channels"), "{err}");
    let err = error(
        &mut e,
        &format!(
            "exrwrite(ones(2,2,2), {f}, Channels=[\"a\" \"b\"], OutputType=[\"half\" \"single\"])"
        ),
    );
    assert!(err.contains("same OutputType"), "{err}");
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, DataWindow=[0 0 2 2])"),
    );
    assert!(err.contains("DataWindow"), "{err}");
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, Channels=\"A\", Alpha=ones(2))"),
    );
    assert!(err.contains("Alpha cannot be given"), "{err}");
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, Compression=\"JPEG\")"),
    );
    assert!(err.contains("Compression must be one of"), "{err}");
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, TileDimensions=[3 1])"),
    );
    assert!(err.contains("must not exceed"), "{err}");
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, Channels=[\"a\" \"a\"])"),
    );
    assert!(
        err.contains("Channels has 2 labels") || err.contains("repeated"),
        "{err}"
    );
    let err = error(
        &mut e,
        &format!("exrwrite(ones(2), {f}, Attributes=struct('a', 1))"),
    );
    assert!(err.contains("not supported yet"), "{err}");
    let err = error(&mut e, &format!("x = exrwrite(ones(2), {f})"));
    assert!(!err.is_empty());
    let bad = t.file("bad.exr");
    fs::write(bad.trim_matches('\''), b"not an exr file").unwrap();
    let err = error(&mut e, &format!("exrinfo({bad})"));
    assert!(err.contains("not a readable OpenEXR file"), "{err}");
}

#[test]
fn exrread_decodes_openexr_compressions() {
    // Reference: comp_<mode>.exr written by OpenEXR; expected = OpenEXR's own decode
    // (decoded_<mode> for lossy modes, else the half input comp_input).
    let j = reference();
    let mut e = Engine::default();
    for mode in [
        "None", "RLE", "ZIPS", "ZIP", "PIZ", "PXR24", "B44", "B44A", "DWAA", "DWAB",
    ] {
        let f = fixture(&format!("comp_{mode}.exr"));
        run(&mut e, &format!("info = exrinfo({f});"));
        truth(&mut e, &format!("info.Compression == \"{mode}\""));
        let key = format!("decoded_{mode}");
        let expected = json_values(if j.get(&key).is_some() {
            &j[&key]
        } else {
            &j["comp_input"]
        });
        close(&values(&mut e, &format!("exrread({f})")), &expected, 0.);
    }
}
