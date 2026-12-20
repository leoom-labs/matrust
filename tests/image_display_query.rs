//! imgca, imgcf, imhandles, imattributes and imdisplayrange (headless, on
//! the graphics tree), plus the stage 4 partial fixes: imfuse's RC output
//! for imfuse(A, B), imshowpair's world placement for (A, RA, B, RB) and
//! impixel's world-coordinate forms.
//!
//! Expected values are hand-computed from the definitions on the public
//! MathWorks reference pages (no numeric library is involved): imref2d
//! default limits are 0.5 .. size + 0.5; pixel centres of a grid with
//! extent d start at the lower limit + d / 2; impixel world coordinates map
//! to pixels as axes2pix, (v - first) * (n - 1) / (last - first) + 1,
//! rounded half away from zero; imattributes values are the image's size,
//! class name and smallest / largest value (magic(4) and the literal arrays
//! below are read off by hand).
use matrust::Engine;

fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({expr});"));
    e.variables["zz__"].data().to_vec()
}
fn truth(e: &mut Engine, expr: &str) -> bool {
    run(e, &format!("zz_t__ = logical({expr});"));
    values(e, "all(zz_t__(:))") == [1.]
}
fn text(e: &mut Engine, expr: &str) -> String {
    values(e, &format!("char({expr})"))
        .into_iter()
        .map(|c| char::from_u32(c as u32).unwrap())
        .collect()
}
fn close(got: &[f64], want: &[f64], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: length {got:?}");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() <= 1e-12 || (g.is_nan() && w.is_nan()),
            "{what}[{i}]: got {g}, want {w}"
        );
    }
}
fn error_has(e: &mut Engine, source: &str, part: &str) {
    let err = e.execute(source).unwrap_err().to_string();
    assert!(err.contains(part), "{source}: '{err}' lacks '{part}'");
}
/// The second column of an N-by-2 attribute cell, as strings.
fn attribute_values(e: &mut Engine, cell: &str) -> Vec<String> {
    let n = values(e, &format!("size({cell}, 1)"))[0] as usize;
    (1..=n)
        .map(|i| text(e, &format!("{cell}{{{i}, 2}}")))
        .collect()
}
fn attribute_names(e: &mut Engine, cell: &str) -> Vec<String> {
    let n = values(e, &format!("size({cell}, 1)"))[0] as usize;
    (1..=n)
        .map(|i| text(e, &format!("{cell}{{{i}, 1}}")))
        .collect()
}

#[test]
fn display_query_names_exist() {
    let mut e = Engine::default();
    for name in [
        "imgca",
        "imgcf",
        "imhandles",
        "imattributes",
        "imdisplayrange",
    ] {
        assert_eq!(values(&mut e, &format!("exist('{name}')")), [5.], "{name}");
    }
}

// ------------------------------------------------------------ partial fixes

#[test]
fn imfuse_plain_form_returns_default_reference_of_the_output() {
    let mut e = Engine::default();
    // A 3x4 and B 2x5 pad to 3x5 (imfuse page: zeros at bottom and right).
    run(
        &mut e,
        "A = uint8(magic(4)); A = A(1:3, :); B = uint8([1 2 3 4 5; 6 7 8 9 10]); \
         [C, RC] = imfuse(A, B); D = imfuse(A, B);",
    );
    assert!(truth(&mut e, "isequal(C, D)"));
    assert_eq!(values(&mut e, "size(C)"), [3., 5., 3.]);
    assert_eq!(text(&mut e, "class(RC)"), "imref2d");
    close(&values(&mut e, "RC.ImageSize"), &[3., 5.], "ImageSize");
    close(
        &values(&mut e, "RC.XWorldLimits"),
        &[0.5, 5.5],
        "XWorldLimits",
    );
    close(
        &values(&mut e, "RC.YWorldLimits"),
        &[0.5, 3.5],
        "YWorldLimits",
    );
    // 'montage' places the padded images side by side: 3 x 10.
    run(&mut e, "[C, RC] = imfuse(A, B, 'montage');");
    close(&values(&mut e, "RC.ImageSize"), &[3., 10.], "montage size");
    close(
        &values(&mut e, "RC.XWorldLimits"),
        &[0.5, 10.5],
        "montage x",
    );
    // The RA/RB form is unchanged: RC of the union grid.
    run(
        &mut e,
        "RA = imref2d([2 2], [0 1], [0 1]); RB = imref2d([2 2], [1 2], [0 1]); \
         [C, RC] = imfuse(ones(2), RA, ones(2), RB);",
    );
    close(&values(&mut e, "RC.ImageSize"), &[2., 4.], "union size");
    close(&values(&mut e, "RC.XWorldLimits"), &[0., 2.], "union x");
    error_has(&mut e, "[a, b, c] = imfuse(A, B)", "too many output");
}

#[test]
fn imshowpair_places_the_composite_at_world_coordinates() {
    let mut e = Engine::default();
    // Pixel extent 0.5: union x [0 2] (4 columns), y [0 1] (2 rows); the
    // first and last pixel centres are 0.25 .. 1.75 and 0.25 .. 0.75.
    run(
        &mut e,
        "A = [0 1; 1 0]; B = [1 0; 0 1]; RA = imref2d([2 2], [0 1], [0 1]); \
         RB = imref2d([2 2], [1 2], [0 1]); h = imshowpair(A, RA, B, RB, 'blend'); \
         C = imfuse(A, RA, B, RB, 'blend');",
    );
    assert!(truth(&mut e, "isequal(h.CData, C)"));
    close(&values(&mut e, "get(h, 'XData')"), &[0.25, 1.75], "XData");
    close(&values(&mut e, "get(h, 'YData')"), &[0.25, 0.75], "YData");
    // 'montage' doubles the width: x [0 4], 8 columns.
    run(&mut e, "h = imshowpair(A, RA, B, RB, 'montage');");
    close(
        &values(&mut e, "get(h, 'XData')"),
        &[0.25, 3.75],
        "montage XData",
    );
    close(
        &values(&mut e, "get(h, 'YData')"),
        &[0.25, 0.75],
        "montage YData",
    );
    // Unit references keep pixel coordinates; 'Parent' and 'Scaling' stay.
    run(
        &mut e,
        "figure; ax = gca; h = imshowpair(uint8([1 2]), imref2d([1 2]), uint8([3 4]), imref2d([1 2]), \
         'Parent', ax, 'Scaling', 'none');",
    );
    assert!(truth(&mut e, "isequal(get(h, 'Parent'), ax)"));
    close(&values(&mut e, "get(h, 'XData')"), &[1., 2.], "unit XData");
    close(&values(&mut e, "get(h, 'YData')"), &[1., 1.], "unit YData");
    // Without references nothing moves.
    run(&mut e, "h = imshowpair(A, B);");
    close(&values(&mut e, "get(h, 'XData')"), &[1., 2.], "plain XData");
    error_has(
        &mut e,
        "imshowpair(1, struct(), 2, struct())",
        "imshowpair with spatial referencing objects is not supported yet",
    );
    error_has(&mut e, "imshowpair(A, RA, B)", "imref2d RA and RB");
}

#[test]
fn impixel_world_coordinate_forms() {
    let mut e = Engine::default();
    // magic(4) = [16 2 3 13; 5 11 10 8; 9 7 6 12; 4 14 15 1]. xref [10 40]
    // puts column k at 10 * k: xi 25 is column 2.5, rounded to 3; xi 41 is
    // column 4.1 (4); xi 50 is column 5 (outside, NaN).
    run(
        &mut e,
        "I = uint8(magic(4)); [c, r, P] = impixel([10 40], [1 4], I, [10 25 40 41 50], [1 2 4 4 4]);",
    );
    let nan = f64::NAN;
    close(
        &values(&mut e, "P"),
        &[
            16., 10., 1., 1., nan, 16., 10., 1., 1., nan, 16., 10., 1., 1., nan,
        ],
        "P",
    );
    assert_eq!(values(&mut e, "size(P)"), [5., 3.]);
    assert_eq!(text(&mut e, "class(P)"), "double");
    // c and r are the world coordinates as given, as columns.
    close(&values(&mut e, "c"), &[10., 25., 40., 41., 50.], "c");
    assert_eq!(values(&mut e, "size(c)"), [5., 1.]);
    close(&values(&mut e, "r"), &[1., 2., 4., 4., 4.], "r");
    // RGB with reversed and fractional limits: xref [2 0] has column 1 at
    // x = 2 and column 3 at x = 0, so x = 0.4 is column 2.6 (3).
    run(
        &mut e,
        "R = cat(3, [1 2 3], [4 5 6], [7 8 9]); P = impixel([2 0], [5 5], R, [0.4 2], [5 5]);",
    );
    close(&values(&mut e, "P"), &[3., 1., 6., 4., 9., 7.], "rgb P");
    // Indexed: X is zero-based (uint8); xref [0 1] and yref [0 1] put
    // (1, 1) at row 2, column 2 (index 1 -> map row 2).
    run(
        &mut e,
        "X = uint8([0 1; 2 1]); map = [0 0 0; 0.5 0.5 0.5; 1 0 0]; \
         P = impixel([0 1], [0 1], X, map, [1 0], [1 1]);",
    );
    close(
        &values(&mut e, "P"),
        &[0.5, 1., 0.5, 0., 0.5, 0.],
        "indexed P",
    );
    // The pixel forms are unchanged.
    close(
        &values(&mut e, "impixel(I, [1 4], [1 4])"),
        &[16., 1., 16., 1., 16., 1.],
        "I, c, r",
    );
    close(
        &values(&mut e, "impixel(X, map, 1, 2)"),
        &[1., 0., 0.],
        "X, map, c, r",
    );
    for code in ["impixel", "impixel(I)", "impixel(X, map)"] {
        error_has(&mut e, code, "interactive");
        error_has(&mut e, code, "needs the desktop figure");
    }
    error_has(
        &mut e,
        "impixel([1 2 3], [1 4], I, 1, 1)",
        "xref must be a two-element vector",
    );
    error_has(
        &mut e,
        "impixel([1 4], 5, I, 1, 1)",
        "yref must be a two-element vector",
    );
    error_has(
        &mut e,
        "impixel([1 4], [1 4], X, map, 1, 1, 1)",
        "too many input arguments",
    );
}

// ------------------------------------------------------------ imgca / imgcf

#[test]
fn imgca_and_imgcf_find_the_image_not_the_current_axes() {
    let mut e = Engine::default();
    run(
        &mut e,
        "f1 = figure; subplot(1, 2, 1); h1 = imshow(uint8(magic(4))); a1 = gca; \
         subplot(1, 2, 2); plot(1:3); a2 = gca;",
    );
    assert!(truth(&mut e, "isequal(imgca, a1)"));
    assert!(!truth(&mut e, "isequal(imgca, a2)"));
    assert!(truth(&mut e, "isequal(imgcf, f1)"));
    assert!(truth(&mut e, "isequal(imgca(f1), a1)"));
    // The current figure has no image: the most recent image figure counts.
    run(&mut e, "f2 = figure; plot(1:4);");
    assert!(truth(&mut e, "isequal(imgcf, f1)"));
    assert!(truth(&mut e, "isequal(imgca, a1)"));
    assert!(truth(&mut e, "isempty(imgca(f2))"));
    // An image in the current axes of f1 wins over the earlier one.
    run(
        &mut e,
        "figure(f1); subplot(1, 2, 2); hold on; h2 = image(magic(3)); hold off;",
    );
    assert!(truth(&mut e, "isequal(imgca(f1), a2)"));
    // f2 becomes the image figure once it is current and holds an image.
    run(&mut e, "figure(f2); h3 = imshow(rand(3)); a3 = gca;");
    assert!(truth(&mut e, "isequal(imgcf, f2)"));
    assert!(truth(&mut e, "isequal(imgca, a3)"));
    error_has(&mut e, "imgca(5)", "fig must be a figure");
    error_has(&mut e, "imgca(a1)", "fig must be a figure");
    error_has(&mut e, "imgcf(f1)", "too many input arguments");
    error_has(&mut e, "[a, b] = imgca", "too many output");
}

#[test]
fn imgca_and_imgcf_create_when_no_figure_holds_an_image() {
    let mut e = Engine::default();
    // Reference pages: imgcf creates a new figure, imgca new axes.
    run(&mut e, "f = imgcf;");
    assert_eq!(text(&mut e, "get(f, 'Type')"), "figure");
    assert_eq!(values(&mut e, "numel(get(groot, 'Children'))"), [1.]);
    run(&mut e, "close all; a = imgca;");
    assert_eq!(text(&mut e, "get(a, 'Type')"), "axes");
    assert_eq!(values(&mut e, "numel(get(groot, 'Children'))"), [1.]);
    // A figure without images: imgcf makes another one.
    run(&mut e, "close all; g = figure; plot(1:3); f = imgcf;");
    assert!(!truth(&mut e, "isequal(f, g)"));
    assert_eq!(values(&mut e, "numel(get(groot, 'Children'))"), [2.]);
}

// ---------------------------------------------------------------- imhandles

#[test]
fn imhandles_lists_images_under_a_parent() {
    let mut e = Engine::default();
    run(
        &mut e,
        "f = figure; subplot(1, 2, 1); h1 = imshow(uint8(magic(4))); a1 = gca; \
         subplot(1, 2, 2); h2 = imagesc(magic(3)); hold on; h3 = image(rand(2, 2, 3)); \
         plot(1:2); a2 = gca; hs = imhandles(f);",
    );
    assert_eq!(values(&mut e, "size(hs)"), [3., 1.]);
    assert!(truth(
        &mut e,
        "isequal(hs(1), h3) && isequal(hs(2), h2) && isequal(hs(3), h1)"
    ));
    run(&mut e, "ha = imhandles(a2);");
    assert_eq!(values(&mut e, "size(ha)"), [2., 1.]);
    assert!(truth(&mut e, "isequal(ha(1), h3) && isequal(ha(2), h2)"));
    assert!(truth(&mut e, "isequal(imhandles(a1), h1)"));
    assert!(truth(&mut e, "isequal(imhandles(h3), h3)"));
    run(&mut e, "g = figure; plot(1:3); e0 = imhandles(g);");
    assert!(truth(&mut e, "isempty(e0)"));
    // UI figure and uipanel parents.
    run(
        &mut e,
        "u = uifigure; p = uipanel(u); ax = uiaxes(p); hi = image(ax, magic(3));",
    );
    assert!(truth(&mut e, "isequal(imhandles(p), hi)"));
    assert!(truth(&mut e, "isequal(imhandles(u), hi)"));
    assert!(truth(&mut e, "isequal(imgca(u), ax)"));
    error_has(
        &mut e,
        "imhandles(5)",
        "hparent must be a figure, axes, uipanel or image",
    );
    error_has(
        &mut e,
        "figure(f); l = plot(1:2); imhandles(l)",
        "hparent must be",
    );
    error_has(&mut e, "imhandles()", "not enough input arguments");
    error_has(&mut e, "imhandles(f, f)", "too many input arguments");
}

// ------------------------------------------------------------- imattributes

const NAMES6: [&str; 6] = [
    "Width (columns)",
    "Height (rows)",
    "Class",
    "Image type",
    "Minimum intensity",
    "Maximum intensity",
];

#[test]
fn imattributes_of_arrays_and_image_objects() {
    let mut e = Engine::default();
    // Reference page names; uint8 [0 10; 200 255]: 2 x 2, min 0, max 255.
    run(&mut e, "a = imattributes(uint8([0 10; 200 255]));");
    assert_eq!(values(&mut e, "size(a)"), [6., 2.]);
    assert_eq!(text(&mut e, "class(a)"), "cell");
    assert_eq!(attribute_names(&mut e, "a"), NAMES6);
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["2", "2", "uint8", "intensity", "0", "255"]
    );
    // 3 x 4 double with NaN and fractions: min -1.5, max 3 (NaN ignored).
    run(
        &mut e,
        "a = imattributes([0.25 NaN 1 2; -1.5 3 0 0; 1 1 1 1]);",
    );
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["4", "3", "double", "intensity", "-1.5", "3"]
    );
    // Binary and truecolor arrays: 4 x 2.
    run(&mut e, "a = imattributes(logical([1 0 1]));");
    assert_eq!(attribute_names(&mut e, "a"), &NAMES6[..4]);
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["3", "1", "logical", "binary"]
    );
    run(&mut e, "a = imattributes(rand(5, 2, 3));");
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["2", "5", "double", "truecolor"]
    );
    // Image objects: direct mapping is indexed (zero-based uint8 indices).
    run(
        &mut e,
        "h = imshow(uint8([0 1 1; 2 1 0]), [0 0 0; 0.5 0.5 0.5; 1 0 0]); a = imattributes(h);",
    );
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["3", "2", "uint8", "indexed", "0", "2"]
    );
    run(
        &mut e,
        "h = imshow(int16([-5 7; 100 3])); a = imattributes(h);",
    );
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["2", "2", "int16", "intensity", "-5", "100"]
    );
    run(&mut e, "h = imshow(logical(eye(3))); a = imattributes(h);");
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["3", "3", "logical", "binary"]
    );
    run(
        &mut e,
        "h = image(uint8(cat(3, 1, 2, 3))); a = imattributes(h);",
    );
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["1", "1", "uint8", "truecolor"]
    );
    error_has(&mut e, "imattributes(gca)", "img must be an image object");
    error_has(
        &mut e,
        "imattributes(ones(2, 2, 2))",
        "expected an image object",
    );
    error_has(&mut e, "imattributes({1})", "expected an image object");
    error_has(&mut e, "imattributes(1, 2)", "too many input arguments");
}

#[test]
fn imattributes_without_arguments_uses_the_current_figure() {
    let mut e = Engine::default();
    run(&mut e, "a = imattributes;");
    assert!(truth(&mut e, "isempty(a) && isa(a, 'double')"));
    run(&mut e, "figure; plot(1:3); a = imattributes;");
    assert!(truth(&mut e, "isempty(a)"));
    run(
        &mut e,
        "figure; subplot(1, 2, 1); imshow(uint16([1 2 3; 4 5 6])); subplot(1, 2, 2); plot(1:2); \
         a = imattributes;",
    );
    assert_eq!(
        attribute_values(&mut e, "a"),
        ["3", "2", "uint16", "intensity", "1", "6"]
    );
}

// ----------------------------------------------------------- imdisplayrange

#[test]
fn imdisplayrange_shows_the_clim_of_one_image() {
    let mut e = Engine::default();
    run(
        &mut e,
        "imshow(uint8([0 10; 200 255])); f = gcf; t = imdisplayrange;",
    );
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [0 255]");
    assert_eq!(text(&mut e, "get(t, 'Type')"), "uicontrol");
    assert_eq!(text(&mut e, "get(t, 'Style')"), "text");
    assert!(truth(&mut e, "isequal(get(t, 'Parent'), f)"));
    // Lower-right corner: x = figure width - 160 + 1.
    let width = values(&mut e, "get(f, 'Position')")[2];
    close(
        &values(&mut e, "get(t, 'Position')"),
        &[width - 159., 1., 160., 24.],
        "Position",
    );
    // CLim set by the display range; double [0 1].
    run(
        &mut e,
        "figure; h = imshow(magic(3), [2 8]); t = imdisplayrange(h);",
    );
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [2 8]");
    run(&mut e, "figure; imshow(rand(4)); t = imdisplayrange(gca);");
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [0 1]");
    run(&mut e, "clim([0.25 0.5]); t = imdisplayrange(gcf);");
    assert_eq!(
        text(&mut e, "get(t, 'String')"),
        "Display range: [0.25 0.5]"
    );
    // Not applicable: truecolor, binary, indexed.
    for show in [
        "imshow(rand(2, 2, 3))",
        "imshow(logical(eye(2)))",
        "imshow(uint8([0 1]), gray(2))",
    ] {
        run(&mut e, &format!("figure; {show}; t = imdisplayrange;"));
        assert_eq!(
            text(&mut e, "get(t, 'String')"),
            "Display range: []",
            "{show}"
        );
    }
}

#[test]
fn imdisplayrange_several_images_parents_and_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "f = figure; subplot(1, 2, 1); h1 = imshow(uint8([0 255])); \
         subplot(1, 2, 2); h2 = imshow(magic(3), [1 9]); t = imdisplayrange(f);",
    );
    assert_eq!(
        text(&mut e, "get(t, 'String')"),
        "Display range: [black white]"
    );
    run(&mut e, "t = imdisplayrange(h2);");
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [1 9]");
    assert!(truth(&mut e, "isequal(get(t, 'Parent'), f)"));
    // (hParent, hImage): a uipanel parent.
    run(
        &mut e,
        "u = uifigure; p = uipanel(u); t = imdisplayrange(p, h1);",
    );
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [0 255]");
    assert!(truth(&mut e, "isequal(get(t, 'Parent'), p)"));
    run(&mut e, "t = imdisplayrange(f, [h1 h2]);");
    assert_eq!(
        text(&mut e, "get(t, 'String')"),
        "Display range: [black white]"
    );
    // The statement form sets no ans.
    run(&mut e, "figure(f); clear ans; imdisplayrange;");
    assert!(!e.variables.contains_key("ans"));
    error_has(
        &mut e,
        "figure; plot(1:3); imdisplayrange",
        "must contain an image",
    );
    error_has(&mut e, "imdisplayrange(gca)", "must contain an image");
    error_has(
        &mut e,
        "imdisplayrange(5)",
        "h must be a figure, axes or image",
    );
    error_has(
        &mut e,
        "imdisplayrange(f, 5)",
        "hImage must be image objects",
    );
    error_has(
        &mut e,
        "imdisplayrange(h1, h1)",
        "hParent must be a figure or panel",
    );
    error_has(
        &mut e,
        "imdisplayrange(f, h1, h2)",
        "too many input arguments",
    );
    let mut fresh = Engine::default();
    error_has(&mut fresh, "imdisplayrange", "no current figure");
}

// ------------------------------------------------------------- help pages

#[test]
fn display_query_help_examples_run() {
    let pages = include_str!("../assets/help/functions.md");
    for name in [
        "imgca",
        "imgcf",
        "imhandles",
        "imattributes",
        "imdisplayrange",
        "impixel",
        "imfuse",
        "imshowpair",
    ] {
        let start = pages
            .find(&format!("\n## {name}\n"))
            .unwrap_or_else(|| panic!("no page {name}"));
        let body = &pages[start + 1..];
        let body = &body[..body[3..].find("\n## ").map_or(body.len(), |i| i + 3)];
        let mut ran = 0;
        for line in body.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            let code = line.split("   %").next().unwrap().trim();
            let mut e = Engine::default();
            e.execute(code)
                .unwrap_or_else(|err| panic!("{name}: {code}: {err}"));
            ran += 1;
        }
        assert!(ran > 0, "{name}: no examples");
    }
    // The printed results of the new pages.
    let mut e = Engine::default();
    run(
        &mut e,
        "f = figure; subplot(1,2,1); imshow(magic(4), []); subplot(1,2,2); plot(1:3); x = isequal(imgca, gca);",
    );
    assert_eq!(values(&mut e, "x"), [0.]);
    let mut e = Engine::default();
    run(
        &mut e,
        "f = figure; imshow(magic(4), []); figure; plot(1:3); x = isequal(imgcf, f);",
    );
    assert_eq!(values(&mut e, "x"), [1.]);
    let mut e = Engine::default();
    run(
        &mut e,
        "figure; subplot(1,2,1); imshow(magic(4), []); subplot(1,2,2); imshow(rand(3)); x = numel(imhandles(gcf));",
    );
    assert_eq!(values(&mut e, "x"), [2.]);
    let mut e = Engine::default();
    run(
        &mut e,
        "x = impixel([10 20], [100 300], uint8([1 2;3 4]), 20, 300);",
    );
    assert_eq!(values(&mut e, "x"), [4., 4., 4.]);
    run(
        &mut e,
        "h = imshow(cat(3, [1 0], [0 1], [0 0])); a = imattributes(h);",
    );
    assert_eq!(attribute_values(&mut e, "a")[3], "truecolor");
    run(
        &mut e,
        "imshow(uint8([0 10; 200 255])); t = imdisplayrange;",
    );
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [0 255]");
}

#[test]
fn imdisplayrange_follows_clim_at_statement_completion() {
    let mut e = Engine::default();
    run(
        &mut e,
        "h = imshow(zeros(2)); t = imdisplayrange(h); clim([2 3]);",
    );
    assert_eq!(text(&mut e, "get(t, 'String')"), "Display range: [2 3]");
}

/// Read the renderer's snapshot directly: no interpreter/IPT query can refresh it.
fn assert_display_labels(e: &Engine, expected: &[&str]) {
    let snapshot = matrust::engine::capture_ui_snapshot(e);
    let mut labels: Vec<_> = snapshot
        .nodes
        .values()
        .filter_map(|node| {
            if let matrust::engine::UiWidgetSnapshot::Label { text, .. } = &node.widget
                && text.starts_with("Display range:")
            {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    labels.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(labels, expected);
}

#[test]
fn imdisplayrange_follows_clim_setters_without_a_query() {
    // Reference: MathWorks imdisplayrange/get-started-with-imtool: [cmin cmax]
    // are the grayscale display limits. The constants are literal CLim inputs.
    let mut e = Engine::default();
    run(
        &mut e,
        "img=imshow(uint8([0 255])); ax=gca; t=imdisplayrange(img);",
    );
    for (source, expected) in [
        ("set(ax,'CLim',[10 200]);", "Display range: [10 200]"),
        ("ax.CLim=[20 100];", "Display range: [20 100]"),
        ("caxis([0 1]);", "Display range: [0 1]"),
        ("clim(ax,[2 3]);", "Display range: [2 3]"),
    ] {
        run(&mut e, source);
        assert_display_labels(&e, &[expected]);
    }
    // Also observe the change from the next statement of the very same execute.
    run(&mut e, "set(ax,'CLim',[4 8]); saved=get(t,'String');");
    assert_eq!(text(&mut e, "saved"), "Display range: [4 8]");
}

#[test]
fn imdisplayrange_follows_cdata_class_and_mapping_without_a_query() {
    // Reference: MathWorks imdisplayrange Tips: indexed, binary and truecolor
    // display ranges are empty. Scaled grayscale uses the axes' CLim.
    let mut e = Engine::default();
    run(&mut e, "img=imshow(uint8([0 255])); t=imdisplayrange(img);");
    for (source, expected) in [
        ("img.CData=logical([0 1]);", "Display range: []"),
        ("img.CData=uint16([0 65535]);", "Display range: [0 255]"),
        ("img.CDataMapping='direct';", "Display range: []"),
        (
            "set(img,'CDataMapping','scaled');",
            "Display range: [0 255]",
        ),
        ("img.CData=cat(3,[0 1],[1 0],[0 0]);", "Display range: []"),
        ("set(img,'CData',uint8([0 255]));", "Display range: []"),
        ("img.CDataMapping='scaled';", "Display range: [0 255]"),
    ] {
        run(&mut e, source);
        assert_display_labels(&e, &[expected]);
    }
}

#[test]
fn imdisplayrange_follows_replacement_and_clears_on_image_deletion() {
    // The public imdisplayrange page leaves deletion unspecified: retain the
    // tool with [] and follow a replacement image in its original live axes.
    let mut e = Engine::default();
    run(
        &mut e,
        "img=imshow(uint8([0 255])); ax=gca; t=imdisplayrange(img);",
    );
    run(&mut e, "replacement=imshow(uint16([0 65535]));");
    assert_display_labels(&e, &["Display range: [0 65535]"]);
    run(&mut e, "delete(replacement);");
    assert_display_labels(&e, &["Display range: []"]);
    run(&mut e, "replacement=imshow([0 1]); clim([0.25 0.75]);");
    assert_display_labels(&e, &["Display range: [0.25 0.75]"]);
    run(&mut e, "delete(ax);");
    assert_display_labels(&e, &["Display range: []"]);
    run(&mut e, "ax2=axes('Parent',gcf); imshow(uint8([0 255]));");
    assert_display_labels(&e, &["Display range: []"]);
    run(&mut e, "delete(t); caxis([1 2]);");
    assert_display_labels(&e, &[]);
}

#[test]
fn imdisplayrange_updates_noncurrent_axes_and_surviving_image_targets() {
    // Reference: imdisplayrange(hParent,hImage) follows the supplied images;
    // multiple images show the documented pointer-outside fallback.
    let mut e = Engine::default();
    run(
        &mut e,
        "f=figure; subplot(1,2,1); first=imshow(uint8([0 255])); ax=gca; \
        subplot(1,2,2); second=imshow([0 1]); t=imdisplayrange(f,[first second]);",
    );
    assert_display_labels(&e, &["Display range: [black white]"]);
    run(&mut e, "delete(second);");
    assert_display_labels(&e, &["Display range: [0 255]"]);
    run(&mut e, "set(ax,'CLim',[10 200]);");
    assert_display_labels(&e, &["Display range: [10 200]"]);
    run(&mut e, "delete(first);");
    assert_display_labels(&e, &["Display range: []"]);
}

#[test]
fn display_range_tools_in_separate_engines_keep_their_owners() {
    // Engine isolation: one engine's statement hook must not retire another's tools.
    let mut first = Engine::default();
    run(&mut first, "imshow(uint8([0 255])); t=imdisplayrange;");
    let mut second = Engine::default();
    run(
        &mut second,
        "imshow([0 1]); t=imdisplayrange; caxis([2 3]);",
    );
    assert_display_labels(&second, &["Display range: [2 3]"]);
    run(&mut first, "caxis([10 200]);");
    assert_display_labels(&first, &["Display range: [10 200]"]);
    run(&mut second, "delete(t); caxis([4 5]);");
    run(&mut first, "caxis([20 100]);");
    assert_display_labels(&first, &["Display range: [20 100]"]);
}
