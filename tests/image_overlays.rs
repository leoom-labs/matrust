//! visboundaries, viscircles, imcontour, warp, subimage, truesize, montage
//! and imblend. Objects are checked headless through get. Expected numbers:
//! tool/refs/image/image_overlays.py (NumPy/SciPy, run with tool/ref-python.sh)
//! for imblend, montage layouts, warp colouring and imcontour levels;
//! geometry (circle radii, bwboundaries points) is checked against its
//! definition.
use matrust::Engine;
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_overlays.json")).unwrap()
}
fn floats(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}
fn literal(v: &[f64]) -> String {
    let items: Vec<String> = v.iter().map(|x| format!("{x:?}")).collect();
    format!("[{}]", items.join(" "))
}
/// `name = reshape([...], dims)` from a column-major list.
fn define(e: &mut Engine, name: &str, data: &[f64], dims: &str, class: &str) {
    run(
        e,
        &format!("{name} = {class}(reshape({}, {dims}));", literal(data)),
    );
}
fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({expr});"));
    e.variables["zz__"].data().to_vec()
}
fn text(e: &mut Engine, expr: &str) -> String {
    values(e, &format!("char({expr})"))
        .into_iter()
        .map(|c| char::from_u32(c as u32).unwrap())
        .collect()
}
fn close(got: &[f64], want: &[f64], tol: f64, what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: length");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() <= tol || (g.is_nan() && w.is_nan()),
            "{what}[{i}]: got {g}, want {w}"
        );
    }
}
fn error_has(e: &mut Engine, source: &str, part: &str) {
    let err = e.execute(source).unwrap_err().to_string();
    assert!(err.contains(part), "{source}: '{err}' lacks '{part}'");
}

/// NaN-separated runs of a polyline.
fn runs(x: &[f64], y: &[f64]) -> Vec<Vec<(f64, f64)>> {
    let mut out = vec![Vec::new()];
    for (&a, &b) in x.iter().zip(y) {
        if a.is_nan() {
            out.push(Vec::new());
        } else {
            out.last_mut().unwrap().push((a, b));
        }
    }
    out
}

#[test]
fn overlay_names_exist() {
    let mut e = Engine::default();
    for name in [
        "visboundaries",
        "viscircles",
        "imcontour",
        "warp",
        "subimage",
        "truesize",
        "montage",
        "imblend",
    ] {
        assert_eq!(values(&mut e, &format!("exist('{name}')")), [5.], "{name}");
    }
}

#[test]
fn viscircles_draws_red_circles_over_a_white_underline() {
    let mut e = Engine::default();
    run(
        &mut e,
        "imshow(zeros(60)); h = viscircles([10 20; 30 35], [5 8]); n = numel(h);",
    );
    assert_eq!(values(&mut e, "n"), [2.]);
    assert_eq!(text(&mut e, "get(h(1),'Type')"), "line");
    close(
        &values(&mut e, "get(h(1),'Color')"),
        &[1., 0., 0.],
        0.,
        "color",
    );
    close(&values(&mut e, "get(h(1),'LineWidth')"), &[2.], 0., "width");
    close(
        &values(&mut e, "get(h(2),'Color')"),
        &[1., 1., 1.],
        0.,
        "under",
    );
    close(
        &values(&mut e, "get(h(2),'LineWidth')"),
        &[3.],
        0.,
        "under width",
    );
    // The image stays: the circles are an overlay.
    assert_eq!(e.figure.as_ref().unwrap().axes.extras.images.len(), 1);
    let x = values(&mut e, "get(h(1),'XData')");
    let y = values(&mut e, "get(h(1),'YData')");
    let circles = runs(&x, &y);
    assert_eq!(circles.len(), 2);
    for (pts, (cx, cy, r)) in circles.iter().zip([(10., 20., 5.), (30., 35., 8.)]) {
        assert!(pts.len() >= 33);
        assert_eq!(pts.first(), pts.last(), "closed");
        for &(px, py) in pts {
            assert!(((px - cx).hypot(py - cy) - r).abs() < 1e-12);
        }
    }
    run(
        &mut e,
        "g = viscircles(gca, [1 1], 2, 'Color', 'b', 'LineStyle', '--', 'LineWidth', 1, 'EnhanceVisibility', false);",
    );
    assert_eq!(values(&mut e, "numel(g)"), [1.]);
    close(&values(&mut e, "get(g,'Color')"), &[0., 0., 1.], 0., "blue");
    assert_eq!(text(&mut e, "get(g,'LineStyle')"), "--");
    // One radius for every centre; statement form sets no ans.
    run(&mut e, "clear ans; viscircles([5 5; 9 9], 3);");
    assert!(!e.variables.contains_key("ans"));
}

#[test]
fn viscircles_errors() {
    let mut e = Engine::default();
    error_has(&mut e, "viscircles([1 1; 2 2], [1 2 3])", "radii");
    error_has(&mut e, "viscircles([1 1 1], 2)", "N-by-2");
    error_has(&mut e, "viscircles([1 1], -2)", "nonnegative");
    error_has(
        &mut e,
        "viscircles([1 1], 2, 'Colour', 'r')",
        "unknown parameter",
    );
    error_has(&mut e, "viscircles([1 1], 2, 'LineWidth', 0)", "positive");
    error_has(&mut e, "viscircles([1 1], 2, 'Color', 'purple')", "Color");
    error_has(&mut e, "viscircles([1 1])", "centers, radii");
}

#[test]
fn visboundaries_traces_bwboundaries_for_masks_and_cells() {
    let mut e = Engine::default();
    run(
        &mut e,
        "BW = false(8); BW(2:4, 2:5) = true; BW(6:7, 6:7) = true; B = bwboundaries(BW); \
         h = visboundaries(BW, 'EnhanceVisibility', false);",
    );
    assert_eq!(values(&mut e, "numel(h)"), [1.]);
    let x = values(&mut e, "get(h,'XData')");
    let y = values(&mut e, "get(h,'YData')");
    let traced = runs(&x, &y);
    assert_eq!(traced.len(), 2);
    for (k, t) in traced.iter().enumerate() {
        let rows = values(&mut e, &format!("B{{{}}}(:,1)", k + 1));
        let cols = values(&mut e, &format!("B{{{}}}(:,2)", k + 1));
        let want: Vec<(f64, f64)> = cols.into_iter().zip(rows).collect();
        assert_eq!(t, &want, "boundary {k}");
    }
    run(
        &mut e,
        "g = visboundaries(B, 'Color', 'g', 'LineWidth', 4);",
    );
    assert_eq!(values(&mut e, "numel(g)"), [2.]);
    close(
        &values(&mut e, "get(g(1),'Color')"),
        &[0., 1., 0.],
        0.,
        "green",
    );
    close(&values(&mut e, "get(g(2),'LineWidth')"), &[5.], 0., "under");
    // uint8 masks: nonzero is foreground; an empty mask draws nothing visible.
    run(
        &mut e,
        "k = visboundaries(uint8(zeros(4)), 'EnhanceVisibility', 0);",
    );
    assert!(values(&mut e, "get(k,'XData')").iter().all(|v| v.is_nan()));
    error_has(&mut e, "visboundaries({[1 2 3]})", "Q-by-2");
    error_has(&mut e, "visboundaries(true(3,3,2))", "2-D");
    error_has(
        &mut e,
        "visboundaries(true(3), 'LineStyle', '*')",
        "LineStyle",
    );
}

#[test]
fn imcontour_levels_axes_and_contour_matrix() {
    let fx = fixture();
    let mut e = Engine::default();
    run(&mut e, "I = (0:4)' + (0:5); [C0, h] = imcontour(I, 3);");
    assert_eq!(text(&mut e, "get(h,'Type')"), "contour");
    close(
        &values(&mut e, "get(h,'LevelList')"),
        &floats(&fx["contour_levels_3"]),
        1e-12,
        "levels",
    );
    assert_eq!(text(&mut e, "get(gca,'YDir')"), "reverse");
    // Single-output imcontour returns the numeric 2-row contour matrix (same as first output of [C, h]).
    run(&mut e, "C_one = imcontour(I, 3);");
    assert_eq!(text(&mut e, "class(C_one)"), "double");
    assert_eq!(values(&mut e, "size(C_one, 1)"), [2.]);
    close(
        &values(&mut e, "C_one"),
        &values(&mut e, "C0"),
        0.,
        "single C",
    );
    run(
        &mut e,
        "Cs = imcontour([0 1; 0 1], [0.5 0.5]); [Cs2, hs2] = imcontour([0 1; 0 1], [0.5 0.5]);",
    );
    assert_eq!(text(&mut e, "class(Cs)"), "double");
    assert_eq!(values(&mut e, "size(Cs, 1)"), [2.]);
    assert_eq!(text(&mut e, "get(hs2,'Type')"), "contour");
    close(
        &values(&mut e, "Cs"),
        &values(&mut e, "Cs2"),
        0.,
        "single C 0.5",
    );
    // Explicit levels, the contour matrix and uint8 / logical input.
    run(&mut e, "[C, h2] = imcontour(uint8(I), [2 5], 'r');");
    close(&values(&mut e, "get(h2,'LevelList')"), &[2., 5.], 0., "v");
    assert_eq!(values(&mut e, "C(1,1)"), [2.]);
    run(&mut e, "[C1, h1] = imcontour(I, [3 3]);");
    close(
        &values(&mut e, "get(h1,'LevelList')"),
        &[3.],
        0.,
        "single level",
    );
    // x, y spans: contour coordinates fall inside them.
    run(&mut e, "[C2, ~] = imcontour([10 20], [0 1], I, 2);");
    let n = values(&mut e, "C2(2,1)")[0] as usize;
    let xs = values(&mut e, &format!("C2(1,2:{})", n + 1));
    let ys = values(&mut e, &format!("C2(2,2:{})", n + 1));
    assert!(xs.iter().all(|x| (10. ..=20.).contains(x)));
    assert!(ys.iter().all(|y| (0. ..=1.).contains(y)));
    run(&mut e, "imcontour(I > 3);");
    error_has(&mut e, "imcontour(rand(3,3,3))", "grayscale");
    error_has(&mut e, "imcontour(I, 0)", "levels");
    error_has(&mut e, "imcontour(I, 'r', 3)", "LineSpec");
    error_has(&mut e, "imcontour([1 2 3], [1 2], I)", "x must");
}

#[test]
fn warp_maps_gray_indexed_and_rgb_images_onto_surfaces() {
    let fx = fixture();
    let mut e = Engine::default();
    define(&mut e, "W", &floats(&fx["warp_img"]), "3, 4", "uint8");
    run(&mut e, "h = warp(W, 8);");
    assert_eq!(text(&mut e, "get(h,'Type')"), "surface");
    assert_eq!(text(&mut e, "get(h,'EdgeColor')"), "none");
    close(
        &values(&mut e, "get(h,'CData')"),
        &floats(&fx["warp_cdata_8"]),
        0.,
        "cdata",
    );
    close(&values(&mut e, "get(h,'ZData')"), &[0.; 12], 0., "flat");
    close(&values(&mut e, "get(gca,'CLim')"), &[1., 9.], 0., "clim");
    assert_eq!(values(&mut e, "size(colormap)"), [8., 3.]);
    assert_eq!(text(&mut e, "get(gca,'YDir')"), "reverse");
    // Indexed (1-based doubles) on a height map, stretched over a 5x6 grid.
    run(
        &mut e,
        "X = [1 2; 3 1]; map = [1 0 0; 0 1 0; 0 0 1]; Z = magic(6); Z = Z(1:5,:); \
         g = warp(Z, X, map);",
    );
    close(
        &values(&mut e, "get(g,'ZData')"),
        &values(&mut e, "Z"),
        0.,
        "z",
    );
    let c = values(&mut e, "get(g,'CData')");
    assert_eq!(c.len(), 30);
    assert_eq!((c[0], c[29]), (1., 1.));
    assert_eq!(c[4], 3.); // bottom-left vertex samples X(2,1)
    assert_eq!(values(&mut e, "size(colormap)"), [3., 3.]);
    // X, Y, Z, truecolor.
    run(
        &mut e,
        "[x, y] = meshgrid(1:4, 1:3); rgb = cat(3, eye(3,4), zeros(3,4), ones(3,4)); \
         k = warp(x, y, x + y, rgb);",
    );
    close(
        &values(&mut e, "get(k,'XData')"),
        &values(&mut e, "x"),
        0.,
        "x",
    );
    assert!(values(&mut e, "size(colormap,1)")[0] <= 256.);
    // Logical images: two levels.
    run(&mut e, "b = warp(logical([1 0; 0 1]));");
    close(
        &values(&mut e, "get(b,'CData')"),
        &[2., 1., 1., 2.],
        0.,
        "bw",
    );
    error_has(&mut e, "warp(rand(3,3,3), 4)", "truecolor");
    error_has(&mut e, "warp(rand(3), 0)", "n must");
    error_has(&mut e, "warp(1:3, rand(2))", "2-by-2");
}

#[test]
fn subimage_converts_each_image_to_truecolor() {
    let mut e = Engine::default();
    run(
        &mut e,
        "subplot(1,2,1); X = uint8([0 1; 2 1]); map = [1 0 0; 0 1 0; 0 0 1]; h = subimage(X, map); \
         subplot(1,2,2); g = subimage(uint8([0 255; 51 102]));",
    );
    assert_eq!(text(&mut e, "get(h,'Type')"), "image");
    assert_eq!(text(&mut e, "class(get(h,'CData'))"), "double");
    close(
        &values(&mut e, "get(h,'CData')"),
        &[1., 0., 0., 0., 0., 0., 1., 1., 0., 1., 0., 0.],
        0.,
        "indexed",
    );
    close(
        &values(&mut e, "get(g,'CData')"),
        &[0., 0.2, 1., 0.4, 0., 0.2, 1., 0.4, 0., 0.2, 1., 0.4],
        1e-15,
        "gray",
    );
    // Both colourings survive in one figure (no shared colormap).
    run(&mut e, "colormap(jet);");
    close(
        &values(&mut e, "get(h,'CData')"),
        &[1., 0., 0., 0., 0., 0., 1., 1., 0., 1., 0., 0.],
        0.,
        "kept",
    );
    run(
        &mut e,
        "figure; k = subimage([10 20], [5 6], [0 1; 1 0] > 0);",
    );
    close(&values(&mut e, "get(k,'XData')"), &[10., 20.], 0., "x");
    close(&values(&mut e, "get(k,'YData')"), &[5., 6.], 0., "y");
    run(
        &mut e,
        "r = subimage(uint8(cat(3, 255*eye(2), zeros(2), zeros(2))));",
    );
    assert_eq!(text(&mut e, "class(get(r,'CData'))"), "uint8");
    // Double gray is clipped to [0, 1].
    run(&mut e, "d = subimage([-1 2]);");
    close(
        &values(&mut e, "get(d,'CData')"),
        &[0., 1., 0., 1., 0., 1.],
        0.,
        "clip",
    );
    error_has(&mut e, "subimage(1:3, [1 2])", "c-by-3");
    error_has(&mut e, "subimage(rand(2,2,3), gray(4))", "indexed");
}

#[test]
fn truesize_sizes_the_figure_to_the_image_pixels() {
    let mut e = Engine::default();
    run(
        &mut e,
        "figure(1); imshow(rand(100, 200), 'Border', 'loose'); truesize; \
         ap = get(gca, 'Position'); fp = get(gcf, 'Position');",
    );
    let ap = values(&mut e, "ap");
    let fp = values(&mut e, "fp");
    assert!((fp[2] * ap[2] - 200.).abs() < 1e-6, "{fp:?} {ap:?}");
    assert!((fp[3] * ap[3] - 100.).abs() < 1e-6, "{fp:?} {ap:?}");
    // Given size, on another figure: the current figure stays current.
    run(
        &mut e,
        "f1 = gcf; figure(2); plot(1:3); truesize(f1, [300 400]); \
         fp = get(f1, 'Position');",
    );
    assert_eq!(values(&mut e, "get(gcf,'Number')"), [2.]);
    let fp = values(&mut e, "fp");
    assert!((fp[2] * ap[2] - 400.).abs() < 1e-6);
    assert!((fp[3] * ap[3] - 300.).abs() < 1e-6);
    // Images under 32 pixels keep the figure size (the imshow guard).
    run(
        &mut e,
        "figure(3); imshow(rand(10)); before = get(gcf,'Position'); truesize; after = get(gcf,'Position');",
    );
    assert_eq!(values(&mut e, "before"), values(&mut e, "after"));
    run(&mut e, "figure(4); plot(1:3);");
    error_has(&mut e, "truesize", "no image");
    error_has(&mut e, "truesize([0 5])", "at least 1");
    error_has(&mut e, "x = truesize", "");
}

#[test]
fn montage_layouts_borders_and_background() {
    let fx = fixture();
    let mut e = Engine::default();
    define(
        &mut e,
        "F",
        &floats(&fx["montage_frames"]),
        "2, 3, 3",
        "uint8",
    );
    run(
        &mut e,
        "h = montage(F, 'BorderSize', 1, 'BackgroundColor', 'w', 'Size', [1 NaN]); B = get(h, 'CData');",
    );
    assert_eq!(text(&mut e, "get(h,'Type')"), "image");
    assert_eq!(text(&mut e, "class(B)"), "uint8");
    assert_eq!(values(&mut e, "size(B)"), [4., 15., 3.]);
    close(
        &values(&mut e, "B"),
        &floats(&fx["montage_border_white"]),
        0.,
        "border",
    );
    define(
        &mut e,
        "G",
        &floats(&fx["montage_five"]),
        "2, 3, 5",
        "uint8",
    );
    run(&mut e, "g = montage(G); M = get(g, 'CData');");
    let grid = floats(&fx["montage_five_grid"]);
    assert_eq!(values(&mut e, "size(M)"), [grid[0] * 2., grid[1] * 3.]);
    close(
        &values(&mut e, "M"),
        &floats(&fx["montage_five_out"]),
        0.,
        "five",
    );
    // Indices and Size; m-by-n-by-1-by-k input.
    run(
        &mut e,
        "k = montage(reshape(G, 2, 3, 1, 5), 'Indices', [3 1], 'Size', [1 2]); K = get(k,'CData');",
    );
    close(
        &values(&mut e, "K"),
        &values(&mut e, "[G(:,:,3) G(:,:,1)]"),
        0.,
        "indices",
    );
    // DisplayRange sets the gray display limits.
    run(&mut e, "d = montage(G, 'DisplayRange', [10 200]);");
    close(
        &values(&mut e, "get(gca,'CLim')"),
        &[10., 200.],
        0.,
        "range",
    );
}

#[test]
fn montage_lists_files_colormaps_and_thumbnails() {
    let mut e = Engine::default();
    // Mixed classes and colour: im2double and RGB.
    run(
        &mut e,
        "a = uint8([0 255; 255 0]); c = cat(3, ones(2), zeros(2), zeros(2)); \
         h = montage({a, c}); B = get(h, 'CData');",
    );
    assert_eq!(text(&mut e, "class(B)"), "double");
    assert_eq!(values(&mut e, "size(B)"), [2., 4., 3.]);
    close(
        &values(&mut e, "B(:,:,1)"),
        &[0., 1., 1., 0., 1., 1., 1., 1.],
        0.,
        "red",
    );
    close(
        &values(&mut e, "B(:,:,2)"),
        &[0., 1., 1., 0., 0., 0., 0., 0.],
        0.,
        "green",
    );
    // A colormap turns gray frames into indexed RGB (integers from 0).
    run(
        &mut e,
        "m = montage(uint8([0 1; 1 0]), [0 0 0; 1 1 0]); C = get(m, 'CData');",
    );
    close(
        &values(&mut e, "C"),
        &[0., 1., 1., 0., 0., 1., 1., 0., 0., 0., 0., 0.],
        0.,
        "map",
    );
    // Thumbnails keep the aspect ratio and are centred.
    run(
        &mut e,
        "t = montage({ones(2, 4)}, 'ThumbnailSize', [4 4], 'ThumbnailInterpolation', 'nearest'); \
         T = get(t, 'CData');",
    );
    close(
        &values(&mut e, "T"),
        &[
            0., 1., 1., 0., 0., 1., 1., 0., 0., 1., 1., 0., 0., 1., 1., 0.,
        ],
        0.,
        "thumb",
    );
    // Files.
    run(
        &mut e,
        "f1 = [tempname '.png']; f2 = [tempname '.png']; imwrite(uint8(magic(4)), f1); \
         imwrite(uint8(2*magic(4)), f2); p = montage({f1, f2}); P = get(p, 'CData'); \
         q = montage(string({f1, f2})); Q = get(q, 'CData'); delete(f1); delete(f2);",
    );
    close(
        &values(&mut e, "P"),
        &values(&mut e, "[magic(4) 2*magic(4)]"),
        0.,
        "files",
    );
    close(
        &values(&mut e, "Q"),
        &values(&mut e, "P"),
        0.,
        "string files",
    );
    // Parent.
    run(
        &mut e,
        "figure; a1 = subplot(1,2,1); a2 = subplot(1,2,2); r = montage(true(2,2,2), 'Parent', a1);",
    );
    assert_eq!(text(&mut e, "class(get(r,'CData'))"), "logical");
    assert_eq!(values(&mut e, "get(r,'Parent') == a1"), [1.]);
    error_has(&mut e, "montage(G)", "");
    error_has(&mut e, "montage(ones(2,2,3), 'Indices', 4)", "exceeds");
    error_has(&mut e, "montage(ones(2,2,3), 'Size', [0 2])", "Size");
    error_has(
        &mut e,
        "montage(ones(2,2,3), 'BorderSize', -1)",
        "BorderSize",
    );
    error_has(
        &mut e,
        "montage(ones(2,2,3), 'Border', 1)",
        "unknown parameter",
    );
    error_has(&mut e, "montage({'a', 1})", "");
}

#[test]
fn montage_and_warp_reject_empty_frames_and_textures() {
    let mut e = Engine::default();
    for source in [
        "montage({[], 1})",
        "montage({zeros(0, 3), 1})",
        "montage({1, zeros(0, 3)})",
        "montage(zeros(0, 3, 2))",
        "warp(zeros(2), [])",
        "warp(zeros(2), zeros(0, 3))",
        "warp(zeros(2), zeros(3, 0))",
        "warp(zeros(0, 3))",
    ] {
        error_has(&mut e, source, "empty");
    }
}

#[test]
fn imblend_modes_match_numpy() {
    let fx = fixture();
    let mut e = Engine::default();
    define(&mut e, "fg", &floats(&fx["blend_fg"]), "4, 5", "double");
    define(&mut e, "bg", &floats(&fx["blend_bg"]), "6, 7", "double");
    define(
        &mut e,
        "mask",
        &floats(&fx["blend_mask"]),
        "4, 5",
        "logical",
    );
    let loc = literal(&floats(&fx["blend_loc"]));
    for mode in [
        "Alpha",
        "Min",
        "Max",
        "Average",
        "Overlay",
        "Poisson",
        "PoissonMixGradients",
    ] {
        let tol = if mode.starts_with("Poisson") {
            1e-9
        } else {
            1e-15
        };
        close(
            &values(
                &mut e,
                &format!("imblend(fg, bg, mask, 'Mode', \"{mode}\", 'Location', {loc})"),
            ),
            &floats(&fx[&format!("blend_{mode}")]),
            tol,
            mode,
        );
    }
    close(
        &values(&mut e, "imblend(fg, bg, ForegroundOpacity=0.4)"),
        &floats(&fx["blend_alpha_04_nomask"]),
        1e-15,
        "alpha 0.4",
    );
    // uint8 background: output in its class.
    define(&mut e, "b8", &floats(&fx["u8_bg"]), "3, 4", "uint8");
    define(&mut e, "fd", &floats(&fx["u8_fg"]), "3, 4", "double");
    run(&mut e, "o8 = imblend(fd, b8);");
    assert_eq!(text(&mut e, "class(o8)"), "uint8");
    close(&values(&mut e, "o8"), &floats(&fx["u8_alpha"]), 0., "uint8");
    // RGB background, gray uint8 foreground at [2 2].
    define(&mut e, "bc", &floats(&fx["rgb_bg"]), "3, 3, 3", "double");
    define(&mut e, "f8", &floats(&fx["rgb_fg"]), "2, 2", "uint8");
    close(
        &values(
            &mut e,
            "imblend(f8, bc, 'Mode', 'Average', 'Location', [2 2])",
        ),
        &floats(&fx["rgb_average"]),
        1e-15,
        "rgb",
    );
}

#[test]
fn imblend_guided_location_and_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "f = ones(6); b = zeros(8); m = false(6); m(2:5, 2:5) = true; \
         g = imblend(f, b, m, 'Mode', 'Guided', 'FilterSize', [3 3]);",
    );
    let g = values(&mut e, "g");
    assert!(g.iter().all(|v| (0. ..=1.).contains(v)));
    assert!(values(&mut e, "g(4,4)")[0] > 0.5);
    assert_eq!(values(&mut e, "g(8,8)"), [0.]);
    // Integer, negative and fractional locations.
    run(
        &mut e,
        "s = imblend(1, zeros(3), 'ForegroundOpacity', 1, 'Location', [3 2]);",
    );
    close(&values(&mut e, "find(s)'"), &[8.], 0., "shift");
    run(
        &mut e,
        "n = imblend(ones(2), zeros(3), 'ForegroundOpacity', 1, 'Location', [0 0]);",
    );
    close(&values(&mut e, "find(n)'"), &[1.], 0., "negative");
    run(
        &mut e,
        "q = imblend([0 1], zeros(1, 4), 'ForegroundOpacity', 1, 'Location', [1.5 1]);",
    );
    close(
        &values(&mut e, "q"),
        &[0., 0.5, 1., 0.],
        1e-15,
        "fractional",
    );
    // A scalar mask and an int16 background.
    run(&mut e, "z = imblend(ones(2), int16(zeros(2)), 0);");
    close(&values(&mut e, "z"), &[0.; 4], 0., "mask off");
    error_has(&mut e, "imblend(true(2), ones(2))", "fg must be");
    error_has(
        &mut e,
        "imblend(ones(2), ones(2), 'Mode', 'Screen')",
        "Mode must",
    );
    error_has(
        &mut e,
        "imblend(ones(2), ones(2), 'Mode', 'Min', 'ForegroundOpacity', 0.5)",
        "only with Mode",
    );
    error_has(
        &mut e,
        "imblend(ones(2), ones(2), 'ForegroundOpacity', 0)",
        "(0, 1]",
    );
    error_has(
        &mut e,
        "imblend(ones(2), ones(2), true(3))",
        "size of the foreground",
    );
    error_has(
        &mut e,
        "imblend(ones(2), ones(2), 'FilterSize', [3 3])",
        "Guided",
    );
    error_has(&mut e, "imblend(ones(2))", "imblend(fg, bg");
}

#[test]
fn image_commands_parent_name_value() {
    let mut e = Engine::default();
    // MATLAB/Octave docs: image/imagesc/imshow accept 'Parent', ax (case-insensitive).
    run(
        &mut e,
        "I = uint8(reshape(1:24, 4, 6)); \
         f = figure; a1 = subplot(1,2,1); a2 = subplot(1,2,2); \
         h1 = imshow(I, 'Parent', a1); \
         ok_p1 = isequal(h1.Parent, a1); \
         n1 = numel(a1.Children); \
         ok_c1 = isequal(a1.Children(1), h1); \
         n2_before = numel(a2.Children);",
    );
    assert_eq!(values(&mut e, "ok_p1"), vec![1.]);
    assert_eq!(values(&mut e, "n1"), vec![1.]);
    assert_eq!(values(&mut e, "ok_c1"), vec![1.]);
    assert_eq!(values(&mut e, "n2_before"), vec![0.]);

    run(
        &mut e,
        "h2 = image(I, 'Parent', a2); \
         ok_p2 = isequal(h2.Parent, a2); \
         n2 = numel(a2.Children); \
         ok_c2 = isequal(a2.Children(1), h2);",
    );
    assert_eq!(values(&mut e, "ok_p2"), vec![1.]);
    assert_eq!(values(&mut e, "n2"), vec![1.]);
    assert_eq!(values(&mut e, "ok_c2"), vec![1.]);

    run(
        &mut e,
        "f2 = figure; b1 = subplot(1,2,1); b2 = subplot(1,2,2); \
         h3 = imagesc(I, 'parent', b1); \
         ok_p3 = isequal(h3.Parent, b1); \
         nb1 = numel(b1.Children); \
         nb2_before = numel(b2.Children); \
         h4 = image(I, 'XData', [1 10], 'Parent', b2, 'YData', [1 5]); \
         ok_p4 = isequal(h4.Parent, b2); \
         xd4 = h4.XData; yd4 = h4.YData;",
    );
    assert_eq!(values(&mut e, "ok_p3"), vec![1.]);
    assert_eq!(values(&mut e, "nb1"), vec![1.]);
    assert_eq!(values(&mut e, "nb2_before"), vec![0.]);
    assert_eq!(values(&mut e, "ok_p4"), vec![1.]);
    assert_eq!(values(&mut e, "xd4"), vec![1., 10.]);
    assert_eq!(values(&mut e, "yd4"), vec![1., 5.]);

    error_has(
        &mut e,
        "imshow(I, 'Parent', 42)",
        "imshow: Parent must be an axes handle",
    );
    error_has(
        &mut e,
        "image(I, 'Parent', f)",
        "image: Parent must be an axes handle",
    );
    error_has(
        &mut e,
        "imagesc(I, 'parent', 'notaxes')",
        "imagesc: Parent must be an axes handle",
    );
    error_has(&mut e, "imshow(I, 'Bogus', 1)", "Parent");
    error_has(&mut e, "image(I, 'Bogus', 1)", "Parent");
}

#[test]
fn help_examples_run() {
    let help = include_str!("../assets/help/functions.md");
    let mut ran = 0;
    for name in [
        "visboundaries",
        "viscircles",
        "imcontour",
        "warp",
        "subimage",
        "truesize",
        "montage",
        "imblend",
    ] {
        let start = help
            .find(&format!("\n## {name}\n"))
            .unwrap_or_else(|| panic!("no help page for {name}"));
        let page = &help[start + 1..];
        let page = &page[..page[3..].find("\n## ").map_or(page.len(), |i| i + 3)];
        for line in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            let (code, want) = line.split_once("   % ").unwrap();
            let mut e = Engine::default();
            let (setup, last) = code.rsplit_once("; ").unwrap_or(("", code));
            if !setup.is_empty() {
                run(&mut e, &format!("{setup};"));
            }
            run(&mut e, &format!("zz__ = {last};"));
            let want: Vec<f64> = want
                .trim_matches(|c| c == '[' || c == ']')
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect();
            close(&values(&mut e, "zz__"), &want, 1e-4, code);
            ran += 1;
        }
    }
    assert!(ran >= 8);
}
