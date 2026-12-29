//! Graphics objects: dot syntax on handles, gca/gcf, text, colormap,
//! colorbar, clim, yyaxis and drawnow. Expected behaviour follows the
//! published MathWorks graphics documentation (behaviour only); colormap
//! values follow their closed-form definitions and the CC0 viridis table.
use matrust::engine::GraphicsFrame;
use matrust::{Engine, HostIo};
use std::sync::{Arc, Mutex};

fn values(e: &mut Engine, name: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({name});")).unwrap();
    e.variables["zz__"].data().to_vec()
}
fn text(e: &mut Engine, name: &str) -> String {
    values(e, name)
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}
fn svg(e: &Engine) -> String {
    e.figure.as_ref().unwrap().svg()
}

#[test]
fn dot_reads_and_writes_agree_with_get_and_set() {
    let mut e = Engine::default();
    e.execute("h = plot(1:4, [2 4 6 8]); ax = gca; f = gcf;")
        .unwrap();
    e.execute("a = ax.XLim; b = get(ax, 'XLim');").unwrap();
    assert_eq!(values(&mut e, "a"), values(&mut e, "b"));
    e.execute("ax.XLim = [1 10]; c = get(ax, 'XLim'); d = ax.xlim;")
        .unwrap();
    assert_eq!(values(&mut e, "c"), [1., 10.]);
    assert_eq!(values(&mut e, "d"), [1., 10.]);
    e.execute("set(ax, 'YLim', [-1 9]); y = ax.YLim;").unwrap();
    assert_eq!(values(&mut e, "y"), [-1., 9.]);
    // Indexed assignment through a property and nested handles.
    e.execute("ax.XLim(2) = 5; x2 = get(ax, 'XLim'); px = h.Parent.XLim;")
        .unwrap();
    assert_eq!(values(&mut e, "x2"), [1., 5.]);
    assert_eq!(values(&mut e, "px"), [1., 5.]);
    e.execute("ax.XScale = 'log'; s = get(ax, 'XScale');")
        .unwrap();
    assert_eq!(text(&mut e, "s"), "log");
    e.execute("ax.XScale = 'linear'; ax.FontSize = 14; fs = get(ax, 'FontSize');")
        .unwrap();
    assert_eq!(values(&mut e, "fs"), [14.]);
    e.execute("f.Color = [0.2 0.4 0.6]; fc = get(f, 'Color');")
        .unwrap();
    assert!(
        values(&mut e, "fc")
            .iter()
            .zip([0.2, 0.4, 0.6])
            .all(|(a, b)| (a - b).abs() < 0.01)
    );
    e.execute("ax.Title.String = 'Hello'; t = get(get(ax, 'Title'), 'String');")
        .unwrap();
    assert_eq!(text(&mut e, "t"), "Hello");
    assert_eq!(e.figure.as_ref().unwrap().axes.title, "Hello");
    e.execute("title('Second'); t2 = ax.Title.String;").unwrap();
    assert_eq!(text(&mut e, "t2"), "Second");
    // Series data.
    e.execute("h.YData = [1 1 1 1]; yd = get(h, 'YData'); xd = h.XData;")
        .unwrap();
    assert_eq!(values(&mut e, "yd"), [1.; 4]);
    assert_eq!(values(&mut e, "xd"), [1., 2., 3., 4.]);
    e.execute("set(h, 'XData', [1 2], 'YData', [5 6]); n = numel(h.XData);")
        .unwrap();
    assert_eq!(values(&mut e, "n"), [2.]);
    e.execute("co = ax.ColorOrder; ax.ColorOrder = [1 0 0; 0 0 1]; co2 = get(ax, 'ColorOrder');")
        .unwrap();
    assert_eq!(values(&mut e, "co").len(), 21);
    assert_eq!(values(&mut e, "co2"), [1., 0., 0., 0., 0., 1.]);
}

#[test]
fn property_names_are_case_insensitive_and_unknown_names_are_rejected() {
    let mut e = Engine::default();
    e.execute("plot(1:3); ax = gca; a = ax.xlim; b = ax.XLIM;")
        .unwrap();
    assert_eq!(values(&mut e, "a"), values(&mut e, "b"));
    let error = e.execute("q = ax.NoSuchThing;").unwrap_err();
    assert!(
        error.contains("Unrecognized property 'NoSuchThing' for class 'Axes'"),
        "{error}"
    );
    let error = e.execute("ax.Bogus = 3;").unwrap_err();
    assert!(
        error.contains("Unrecognized property 'Bogus' for class 'Axes'"),
        "{error}"
    );
    let error = e.execute("h = plot(1:3); h.Wobble = 1;").unwrap_err();
    assert!(error.contains("for class 'Line'"), "{error}");
}

#[test]
fn handle_arrays_give_comma_separated_lists() {
    let mut e = Engine::default();
    e.execute("h = plot([1 2; 3 4]); w = [h.LineWidth];")
        .unwrap_err(); // implicit LineWidth has no stored value yet
    e.execute("h = plot([1 2; 3 4]); set(h(1), 'LineWidth', 2); set(h(2), 'LineWidth', 3); w = [h.LineWidth]; c = {h.Type};")
        .unwrap();
    assert_eq!(values(&mut e, "w"), [2., 3.]);
    e.execute("h(2).LineWidth = 4; w2 = [h.LineWidth];")
        .unwrap();
    assert_eq!(values(&mut e, "w2"), [2., 4.]);
    assert!(
        e.execute("h.LineWidth = 1;")
            .unwrap_err()
            .contains("one graphics handle")
    );
}

#[test]
fn gca_and_gcf_create_a_figure_when_none_is_open() {
    let mut e = Engine::default();
    assert!(e.figure.is_none());
    e.execute("ax = gca; ok = isgraphics(ax); ok2 = ishandle(ax); t = ax.Type; f = ax.Parent; n = f.Number;")
        .unwrap();
    assert!(e.figure.is_some());
    assert_eq!(values(&mut e, "ok"), [1.]);
    assert_eq!(values(&mut e, "ok2"), [1.]);
    assert_eq!(text(&mut e, "t"), "axes");
    assert_eq!(values(&mut e, "n"), [1.]);
    e.execute("close all; g = gcf; m = g.Number; live = ishandle(1); dead = ishandle(ax);")
        .unwrap();
    assert_eq!(values(&mut e, "m"), [1.]);
    assert_eq!(values(&mut e, "live"), [1.]);
    assert_eq!(values(&mut e, "dead"), [0.]);
}

#[test]
fn text_objects_have_properties_and_draw_in_svg() {
    let mut e = Engine::default();
    e.execute("plot(0:10, 0:10); t = text(5, 5, 'Peak & <top>', 'Color', [1 0 0], 'FontSize', 15, 'HorizontalAlignment', 'center');")
        .unwrap();
    e.execute("p = t.Position; c = t.Color; s = t.String; fs = t.FontSize; ha = t.HorizontalAlignment; ty = t.Type;")
        .unwrap();
    assert_eq!(values(&mut e, "p"), [5., 5., 0.]);
    assert_eq!(values(&mut e, "c"), [1., 0., 0.]);
    assert_eq!(values(&mut e, "fs"), [15.]);
    assert_eq!(text(&mut e, "s"), "Peak & <top>");
    assert_eq!(text(&mut e, "ha"), "center");
    assert_eq!(text(&mut e, "ty"), "text");
    e.execute(
        "t.Rotation = 45; r = get(t, 'Rotation'); set(t, 'String', 'moved', 'Position', [2 3]);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "r"), [45.]);
    let image = svg(&e);
    assert!(image.contains("data-matrust-text=\"true\""), "{image}");
    assert!(image.contains(">moved</text>"));
    assert!(image.contains("rotate(-45"));
    assert!(image.contains("fill=\"#ff0000\""));
    assert!(image.contains("font-size=\"20\""));
    assert!(image.contains("text-anchor=\"middle\" dominant-baseline=\"central\""));
    e.execute(
        "u = text([1 2], [3 4], {'a', 'b'}); k = numel(u); kids = numel(get(gca, 'Children'));",
    )
    .unwrap();
    assert_eq!(values(&mut e, "k"), [2.]);
    assert_eq!(values(&mut e, "kids"), [4.]);
    assert!(e.execute("text(1, 2, 'x', 'Bogus', 1)").is_err());
    // A replacing plot removes the axes' text objects.
    e.execute("plot(1:3); alive = isgraphics(t);").unwrap();
    assert_eq!(values(&mut e, "alive"), [0.]);
    assert!(!svg(&e).contains("data-matrust-text"));
}

#[test]
fn colormap_names_matrices_and_functions() {
    let mut e = Engine::default();
    e.execute("m = colormap; s = size(m);").unwrap();
    assert_eq!(values(&mut e, "s"), [256., 3.]);
    // Default: viridis end rows (CC0 table).
    let m = values(&mut e, "m");
    assert_eq!([m[0], m[256], m[512]], [0.267004, 0.004874, 0.329415]);
    e.execute("colormap hot; h = colormap; last = h(end, :);")
        .unwrap();
    assert_eq!(values(&mut e, "last"), [1., 1., 1.]);
    e.execute(
        "colormap(gray(3)); g = colormap; f = gcf; fg = f.Colormap; ag = get(gca, 'Colormap');",
    )
    .unwrap();
    assert_eq!(values(&mut e, "g"), [0., 0.5, 1., 0., 0.5, 1., 0., 0.5, 1.]);
    assert_eq!(values(&mut e, "fg"), values(&mut e, "g"));
    assert_eq!(values(&mut e, "ag"), values(&mut e, "g"));
    e.execute("j = jet(9); c = cool(2); hs = hsv(6); cp = copper(5); b = bone(4); p = isequal(parula(5), viridis(5));")
        .unwrap();
    let j = values(&mut e, "j");
    assert_eq!([j[4], j[13], j[22]], [0.5, 1., 0.5]);
    assert_eq!(values(&mut e, "c"), [0., 1., 1., 0., 1., 1.]);
    let hs = values(&mut e, "hs");
    assert_eq!([hs[2], hs[8], hs[14]], [0., 1., 0.]);
    assert_eq!(values(&mut e, "p"), [1.]);
    let cp = values(&mut e, "cp");
    assert_eq!([cp[4], cp[9], cp[14]], [1., 0.7812, 0.4975]);
    assert_eq!(values(&mut e, "b")[3], 1.);
    assert!(
        e.execute("colormap('nonesuch')")
            .unwrap_err()
            .contains("Unknown colormap")
    );
    assert!(e.execute("colormap([2 0 0])").is_err());
    e.execute("colormap default; d = colormap; same = isequal(d, viridis);")
        .unwrap();
    assert_eq!(values(&mut e, "same"), [1.]);
}

#[test]
fn colorbar_limits_label_and_svg() {
    let mut e = Engine::default();
    e.execute("plot(1:3); cb = colorbar; cb.Label.String = 'Depth'; lim = cb.Limits; ty = cb.Type; loc = cb.Location;")
        .unwrap();
    assert_eq!(values(&mut e, "lim"), [0., 1.]);
    assert_eq!(text(&mut e, "ty"), "colorbar");
    assert_eq!(text(&mut e, "loc"), "eastoutside");
    e.execute("clim([-2 6]); l2 = cb.Limits; c = clim; caxis([0 4]); c2 = caxis;")
        .unwrap();
    assert_eq!(values(&mut e, "l2"), [-2., 6.]);
    assert_eq!(values(&mut e, "c"), [-2., 6.]);
    assert_eq!(values(&mut e, "c2"), [0., 4.]);
    e.execute("cb.Limits = [1 3]; c3 = get(gca, 'CLim'); lab = cb.Label.String;")
        .unwrap();
    assert_eq!(values(&mut e, "c3"), [1., 3.]);
    assert_eq!(text(&mut e, "lab"), "Depth");
    let image = svg(&e);
    assert!(
        image.contains("data-matrust-colorbar=\"eastoutside\""),
        "{image}"
    );
    assert!(image.contains(">Depth</text>"));
    // viridis bottom row.
    assert!(image.contains("fill=\"#440154\""));
    e.execute("colorbar('southoutside'); o = cb.Orientation;")
        .unwrap();
    assert_eq!(text(&mut e, "o"), "horizontal");
    assert!(svg(&e).contains("data-matrust-colorbar=\"southoutside\""));
    e.execute("colorbar off; gone = isgraphics(cb);").unwrap();
    assert_eq!(values(&mut e, "gone"), [0.]);
    assert!(!svg(&e).contains("data-matrust-colorbar"));
}

#[test]
fn colorbar_title_supports_dot_chaining_get_set_independence_and_svg_geometry() {
    let mut e = Engine::default();
    e.execute(
        "plot(1:3); title('Axes Title'); h = colorbar; h.Label.String = 'Side Label'; h.Title.String = \"f value\";",
    )
    .unwrap();
    e.execute(
        "tt = h.Title.String; tl = h.Label.String; ta = gca().Title.String; ty = h.Title.Type; same_parent = isequal(h.Title.Parent, h); gt = get(get(h, 'title'), 'string');",
    )
    .unwrap();
    assert_eq!(text(&mut e, "tt"), "f value");
    assert_eq!(text(&mut e, "tl"), "Side Label");
    assert_eq!(text(&mut e, "ta"), "Axes Title");
    assert_eq!(text(&mut e, "ty"), "text");
    assert_eq!(values(&mut e, "same_parent"), [1.]);
    assert_eq!(text(&mut e, "gt"), "f value");

    let image = svg(&e);
    let cb_start = image
        .find("data-matrust-colorbar=\"eastoutside\"")
        .expect("vertical colorbar group");
    let cb_end = cb_start + image[cb_start..].find("</g>").expect("colorbar group end");
    let cb_group = &image[cb_start..cb_end];

    let mut outlines = cb_group
        .split('<')
        .filter_map(|tag| {
            tag.strip_prefix("rect ")?
                .split_once('>')
                .map(|(attrs, _)| attrs)
        })
        .filter(|attrs| attrs.contains("fill=\"none\"") && attrs.contains("stroke=\""));
    let rect_tag = outlines.next().expect("stroked colorbar outline rect");
    assert!(outlines.next().is_none(), "ambiguous colorbar outline");
    let parse_attr = |s: &str, name: &str| -> f64 {
        let pat = format!("{name}=\"");
        let i = s.find(&pat).expect(name) + pat.len();
        let j = i + s[i..].find('"').expect("closing quote");
        s[i..j].parse().expect("float attr")
    };
    let bar_x = parse_attr(rect_tag, "x");
    let bar_y = parse_attr(rect_tag, "y");

    let title_text_end = cb_group
        .find(">f value</text>")
        .expect("colorbar title in colorbar group");
    let title_tag_start = cb_group[..title_text_end]
        .rfind("<text ")
        .expect("title text start");
    let title_tag = &cb_group[title_tag_start..title_text_end];
    assert!(title_tag.contains("text-anchor=\"middle\""), "{title_tag}");
    let title_x = parse_attr(title_tag, "x");
    let title_y = parse_attr(title_tag, "y");
    assert!(
        (title_x - (bar_x + parse_attr(rect_tag, "width") / 2.)).abs() < 0.1,
        "title_x={title_x} bar_x={bar_x}"
    );
    assert!(title_y < bar_y, "title_y={title_y} bar_y={bar_y}");
    assert!(cb_group.contains(">Side Label</text>"), "{cb_group}");
    assert!(image.contains(">Axes Title<"), "{image}");

    // Repeat write via set() changes only ColorBar Title; repeated colorbar preserves it.
    e.execute(
        "set(h.Title, 'String', 'Updated Value'); h2 = colorbar; tt2 = h2.Title.String; tl2 = h2.Label.String; ta2 = gca().Title.String;",
    )
    .unwrap();
    assert_eq!(text(&mut e, "tt2"), "Updated Value");
    assert_eq!(text(&mut e, "tl2"), "Side Label");
    assert_eq!(text(&mut e, "ta2"), "Axes Title");

    // Second figure has an independent colorbar title; figure 1 stays unchanged.
    e.execute(
        "figure; plot(1:3); h_other = colorbar; h_other.Title.String = 'Other'; tt1 = h.Title.String; tt_other = h_other.Title.String;",
    )
    .unwrap();
    assert_eq!(text(&mut e, "tt1"), "Updated Value");
    assert_eq!(text(&mut e, "tt_other"), "Other");

    // Validation bound (> 4096 bytes) still rejects oversized titles.
    e.execute("long_title = repmat('a', 1, 5000);").unwrap();
    assert!(e.execute("h_other.Title.String = long_title;").is_err());
}

#[test]
fn yyaxis_keeps_two_sides_with_own_limits_colours_and_one_legend() {
    let mut e = Engine::default();
    e.execute("x = 1:10; yyaxis left; a = plot(x, x.^2); yyaxis right; b = plot(x, 1000 + x); ylim([1000 1020]); ylabel('Right side');")
        .unwrap();
    e.execute("r = ylim(); ax = gca; loc = ax.YAxisLocation; rc = ax.YColor; yyaxis left; l = ylim(); lc = ax.YColor; n = numel(ax.Children);")
        .unwrap();
    assert_eq!(values(&mut e, "r"), [1000., 1020.]);
    assert_eq!(text(&mut e, "loc"), "right");
    let l = values(&mut e, "l");
    assert!(l[0] <= 1. && l[1] >= 100. && l[1] < 1000., "{l:?}");
    let rc = values(&mut e, "rc");
    assert!((rc[0] - 221. / 255.).abs() < 1e-12, "{rc:?}");
    assert!((values(&mut e, "lc")[2] - 190. / 255.).abs() < 1e-12);
    assert_eq!(values(&mut e, "n"), [2.]);
    // Series take their side colour.
    e.execute("ca = a.Color; cbr = b.Color;").unwrap();
    // gem palette (series_palette.rs LIGHT), same as ColorOrder.
    assert_eq!(values(&mut e, "ca"), [17. / 255., 113. / 255., 190. / 255.]);
    assert_eq!(values(&mut e, "cbr"), [221. / 255., 84. / 255., 0.]);
    // A replacing plot on the left keeps the right side.
    e.execute("c = plot(x, -x); alive = [isgraphics(a) isgraphics(b) isgraphics(c)];")
        .unwrap();
    assert_eq!(values(&mut e, "alive"), [0., 1., 1.]);
    e.execute("legend('left', 'right');").unwrap();
    let image = svg(&e);
    assert!(
        image.contains("data-matrust-right-axis=\"true\""),
        "{image}"
    );
    assert!(image.contains(">1020</text>"));
    assert!(image.contains(">Right side</text>"));
    assert!(image.contains(">left<") && image.contains(">right<"));
    assert!(e.execute("yyaxis middle").is_err());
}

#[derive(Default)]
struct Frames(Arc<Mutex<Vec<GraphicsFrame>>>);
impl HostIo for Frames {
    fn read_line(&mut self, _prompt: &str) -> Option<String> {
        None
    }
    fn draw_frame(&mut self, frame: GraphicsFrame) {
        self.0.lock().unwrap().push(frame);
    }
}

#[test]
fn drawnow_in_a_loop_sends_one_frame_per_update() {
    let mut e = Engine::default();
    let frames = Arc::new(Mutex::new(Vec::new()));
    e.set_host_io(Some(Box::new(Frames(frames.clone()))));
    // No figure open: nothing to draw.
    e.execute("drawnow").unwrap();
    assert!(frames.lock().unwrap().is_empty());
    e.execute("x = linspace(0, 2*pi, 50); h = plot(x, sin(x)); for k = 1:50; h.YData = sin(x + k/5); drawnow; end")
        .unwrap();
    let frames = frames.lock().unwrap();
    assert_eq!(frames.len(), 50);
    // Each frame carries that iteration's data.
    let y = |f: &GraphicsFrame| {
        f.figure.as_ref().unwrap().axes.series[0]
            .points
            .get(0)
            .unwrap()[1]
    };
    assert!((y(&frames[0]) - (1_f64 / 5.).sin()).abs() < 1e-12);
    assert!((y(&frames[49]) - (10_f64).sin()).abs() < 1e-12);
    assert_eq!(frames[49].current, 1);
}

#[test]
fn pause_flushes_a_frame_and_drawnow_without_host_is_a_no_op() {
    let mut e = Engine::default();
    e.execute("plot(1:3); drawnow; drawnow limitrate").unwrap();
    assert!(e.execute("drawnow sideways").is_err());
    let frames = Arc::new(Mutex::new(Vec::new()));
    e.set_host_io(Some(Box::new(Frames(frames.clone()))));
    e.execute("pause(0.01)").unwrap();
    assert_eq!(frames.lock().unwrap().len(), 1);
}

/// Tick-label font size of the colorbar drawn in SVG (pixels = points * 4/3).
fn colorbar_svg_font(e: &Engine) -> String {
    let image = svg(e);
    let start = image.find("data-matrust-colorbar").expect("colorbar drawn");
    let group = &image[start..start + image[start..].find("</g>").unwrap()];
    let at = group.find("font-size=\"").unwrap() + "font-size=\"".len();
    group[at..at + group[at..].find('"').unwrap()].to_owned()
}

#[test]
fn colorbar_font_size_reads_back_as_set_and_matches_the_drawing() {
    let mut e = Engine::default();
    e.execute("plot(1:3); ax = gca; cb = colorbar; d = cb.FontSize;")
        .unwrap();
    // No explicit size: 90 % of the axes font size (10 pt), drawn at 9 pt.
    assert_eq!(values(&mut e, "d"), [9.]);
    assert_eq!(colorbar_svg_font(&e), "12");
    // An explicit size reads back unchanged (was 15 * 0.9 = 13.5) and is drawn.
    e.execute("cb.FontSize = 15; a = cb.FontSize; b = get(cb, 'FontSize');")
        .unwrap();
    assert_eq!(values(&mut e, "a"), [15.]);
    assert_eq!(values(&mut e, "b"), [15.]);
    assert_eq!(colorbar_svg_font(&e), "20");
    // A later axes FontSize leaves the explicit colorbar size alone.
    e.execute("ax.FontSize = 20; c = cb.FontSize;").unwrap();
    assert_eq!(values(&mut e, "c"), [15.]);
    assert_eq!(colorbar_svg_font(&e), "20");
    // Without an explicit size the colorbar follows 90 % of the axes size.
    e.execute("figure; plot(1:3); ax2 = gca; ax2.FontSize = 20; cb2 = colorbar; f = cb2.FontSize;")
        .unwrap();
    assert_eq!(values(&mut e, "f"), [18.]);
    assert_eq!(colorbar_svg_font(&e), "24");
}

#[test]
fn every_color_order_assignment_recolours_automatic_series_only() {
    let mut e = Engine::default();
    e.execute(
        "a = plot(1:3); hold on; b = plot(2:4, 'k'); ax = gca; \
         ax.ColorOrder = [1 0 0; 0 1 0; 0 0 1]; c = plot(3:5);",
    )
    .unwrap();
    e.execute("ca = a.Color; cb = b.Color; cc = c.Color;")
        .unwrap();
    assert_eq!(values(&mut e, "ca"), [1., 0., 0.]);
    assert_eq!(values(&mut e, "cb"), [0., 0., 0.]);
    // Plotted after the first ColorOrder: third row.
    assert_eq!(values(&mut e, "cc"), [0., 0., 1.]);
    // A second assignment recolours both automatic series (the one present
    // at the first assignment and the one plotted after it).
    e.execute(
        "ax.ColorOrder = [0 1 1; 1 0 1; 1 1 0]; ca = a.Color; cb = b.Color; cc = get(c, 'Color');",
    )
    .unwrap();
    assert_eq!(values(&mut e, "ca"), [0., 1., 1.]);
    assert_eq!(values(&mut e, "cb"), [0., 0., 0.]);
    assert_eq!(values(&mut e, "cc"), [1., 1., 0.]);
    let image = svg(&e);
    assert!(
        image.contains("#00ffff") && image.contains("#ffff00"),
        "{image}"
    );
    assert!(!image.contains("#ff0000") && !image.contains("#0000ff"));
    // And a third, through set.
    e.execute("set(ax, 'ColorOrder', [0.5 0.5 0.5]); ca = a.Color; cb = b.Color; cc = c.Color;")
        .unwrap();
    for name in ["ca", "cc"] {
        assert!(
            values(&mut e, name)
                .iter()
                .all(|v| (v - 128. / 255.).abs() < 1e-12),
            "{name}"
        );
    }
    assert_eq!(values(&mut e, "cb"), [0., 0., 0.]);
}

/// GNU Octave 10.3 output of tool/refs/graphics/colormaps_r3.m: name, n, map
/// in column-major order.
const OCTAVE_COLORMAPS_R3: &str = "\
winter 1 0 0 1\n\
winter 4 0 0 0 0 0 0.33333333333333331 0.66666666666666663 1 1 0.83333333333333337 0.66666666666666674 0.5\n\
spring 1 1 0 1\n\
spring 4 1 1 1 1 0 0.33333333333333331 0.66666666666666663 1 1 0.66666666666666674 0.33333333333333337 0\n\
summer 1 0 0.5 0.40000000000000002\n\
summer 4 0 0.33333333333333331 0.66666666666666663 1 0.5 0.66666666666666663 0.83333333333333326 1 0.40000000000000002 0.40000000000000002 0.40000000000000002 0.40000000000000002\n\
autumn 1 1 0 0\n\
autumn 4 1 1 1 1 0 0.33333333333333331 0.66666666666666663 1 0 0 0 0\n\
pink 1 0.57735026918962573 0.57735026918962573 0.57735026918962573\n\
pink 2 0.57735026918962573 1 0.57735026918962573 1 0.40824829046386302 1\n\
pink 3 0.57735026918962573 0.81649658092772603 1 0 0.81649658092772603 1 0 0.57735026918962573 1\n\
pink 10 0.33333333333333331 0.54433105395181736 0.69388866648871095 0.7453559924999299 0.79349204761587222 0.83887049280786108 0.88191710368819676 0.92295820699089726 0.96225044864937626 1 0 0.27216552697590868 0.38490017945975052 0.57735026918962584 0.72008229982309557 0.83887049280786108 0.88191710368819676 0.92295820699089726 0.96225044864937626 1 0 0.27216552697590868 0.38490017945975052 0.47140452079103168 0.54433105395181736 0.6085806194501846 0.72648315725677892 0.82775913476396323 0.91792842454768364 1\n\
pink 64 0.11785113019775792 0.19585655046433437 0.2506605031325993 0.29546842014263941 0.33432392491786583 0.36911161759471384 0.40089186286863659 0.43033148291193524 0.45788217333292708 0.48386670078337085 0.50852520448634952 0.53204208768553551 0.55456260470724361 0.57620359423608425 0.59706070167235215 0.61721339984836765 0.63672857672895478 0.65566316039120265 0.67406607937581264 0.69197975319800997 0.70944124373120454 0.72648315725677892 0.7431343601588325 0.75942055326385305 0.76635604473481334 0.77322933071864131 0.78004205557495965 0.7867957924694432 0.79349204761587222 0.8001322641986387 0.80671782600463882 0.81325006079044437 0.81973024340795908 0.82615959870940348 0.8325393042503717 0.83887049280786108 0.84515425472851657 0.85139164012088164 0.85758366090413318 0.86373129272462168 0.86983547675049244 0.87589712135373932 0.88191710368819676 0.88789627117123782 0.89383544287625949 0.89973541084243736 0.90559694130767687 0.91142077587019632 0.91720763258372484 0.92295820699089726 0.92867317309905228 0.93435318430231351 0.93999887425351925 0.94561085768930031 0.95118973121134176 0.95673607402664362 0.96225044864937626 0.9677334015667417 0.97318546387106863 0.97860715186021285 0.98399896760818206 0.9893613995077728 0.9946949227868761 1 0 0.10286889997472794 0.14547859349066158 0.17817416127494959 0.20573779994945587 0.23002185311411807 0.25197631533948484 0.27216552697590868 0.29095718698132317 0.30860669992418382 0.32530002431617772 0.34117754381277265 0.35634832254989918 0.37089909350945788 0.38490017945975052 0.39840953644479787 0.41147559989891175 0.42413934018690119 0.43643578047198472 0.44839513942303283 0.46004370622823615 0.47140452079103168 0.48249790963716394 0.49334191326730326 0.51754916950676566 0.54067369302384438 0.56284895113959466 0.58418305458977604 0.60476502936325671 0.62466922463944086 0.64395849220469148 0.6626865315920033 0.68089965385828966 0.69863813100577188 0.71593724415352045 0.73282810879293991 0.74933833246934356 0.76549254469187089 0.78131282816150882 0.79681907288959575 0.81202926941800224 0.82695975347197748 0.84162541153017323 0.85603985468214783 0.87021556655528309 0.88416402988700671 0.89789583539346662 0.91142077587019632 0.91720763258372484 0.92295820699089726 0.92867317309905228 0.93435318430231351 0.93999887425351925 0.94561085768930031 0.95118973121134176 0.95673607402664362 0.96225044864937626 0.9677334015667417 0.97318546387106863 0.97860715186021285 0.98399896760818206 0.9893613995077728 0.9946949227868761 1 0 0.10286889997472794 0.14547859349066158 0.17817416127494959 0.20573779994945587 0.23002185311411807 0.25197631533948484 0.27216552697590868 0.29095718698132317 0.30860669992418382 0.32530002431617772 0.34117754381277265 0.35634832254989918 0.37089909350945788 0.38490017945975052 0.39840953644479787 0.41147559989891175 0.42413934018690119 0.43643578047198472 0.44839513942303283 0.46004370622823615 0.47140452079103168 0.48249790963716394 0.49334191326730326 0.50395263067896967 0.51434449987363973 0.5245305283129621 0.53452248382484879 0.54433105395181736 0.55396597989254437 0.56343616981901101 0.57274979532281634 0.58191437396264634 0.59093684028527882 0.59982360722829153 0.6085806194501846 0.61721339984836765 0.62572709029927054 0.63412648747422784 0.64241607443962101 0.65060004863235543 0.65868234670623582 0.66666666666666663 0.67455648764685006 0.68235508762554531 0.69006555934235425 0.69769082462971144 0.70523364734993843 0.72716562162264053 0.74845519918374881 0.76915572487015205 0.78931354544051313 0.80896923113998409 0.82815853605850176 0.84691316246821002 0.86526137593056163 0.88322850531025809 0.90083735297107681 0.91810853411962168 0.93506075970421532 0.95171107393681631 0.96807505502895397 0.98416698587417373 1\n\
white 3 1 1 1 1 1 1 1 1 1\n\
colorcube 8 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.7142857142857143 0.8571428571428571 1 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.7142857142857143 0.8571428571428571 1 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.7142857142857143 0.8571428571428571 1\n\
colorcube 9 1 0 1 1 0 0 0 0.5 1 1 1 0 0 1 0 0 0.5 1 0 1 1 0 0 1 0 0.5 1\n\
colorcube 27 0.5 0.5 1 1 0 0 0.5 0.5 0.5 1 1 0.33333333333333331 0.66666666666666663 1 0 0 0 0 0 0 0 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989 0.5 1 0.5 1 0.5 1 0 0.5 1 0 0.5 0 0 0 0.33333333333333331 0.66666666666666663 1 0 0 0 0 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989 0 0 0 0 1 1 1 1 1 1 1 0 0 0 0 0 0 0.33333333333333331 0.66666666666666663 1 0 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989\n\
colorcube 30 0.5 0.5 1 1 0 0 0.5 0.5 1 1 1 0 0 0.5 0.5 0.5 1 1 0.5 1 0 0 0 0 0 0.20000000000000001 0.40000000000000002 0.60000000000000009 0.80000000000000004 1 0.5 1 0.5 1 0.5 1 0 1 0 0.5 1 0.5 1 0 0.5 1 0 0.5 0 0 0.5 1 0 0 0 0.20000000000000001 0.40000000000000002 0.60000000000000009 0.80000000000000004 1 0 0 0 0 0.5 0.5 0.5 0.5 0.5 0.5 0.5 1 1 1 1 1 1 1 0 0 0 0 0.5 1 0 0.20000000000000001 0.40000000000000002 0.60000000000000009 0.80000000000000004 1\n\
colorcube 64 0.33333333333333331 0.33333333333333331 0.33333333333333331 0.66666666666666674 0.66666666666666674 0.66666666666666674 1 1 1 0 0 0 0.33333333333333331 0.33333333333333331 0.33333333333333331 0.33333333333333331 0.66666666666666674 0.66666666666666674 0.66666666666666674 0.66666666666666674 1 1 1 1 0 0 0 0.33333333333333331 0.33333333333333331 0.33333333333333331 0.33333333333333331 0.66666666666666674 0.66666666666666674 0.66666666666666674 0.66666666666666674 1 1 1 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989 0 0 0 0 0 0 0 0 0 0 0 0 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.71428571428571419 0.85714285714285698 1 0.33333333333333331 0.66666666666666674 1 0.33333333333333331 0.66666666666666674 1 0.33333333333333331 0.66666666666666674 1 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 1 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 1 0 0.33333333333333331 0.66666666666666674 0 0 0 0 0 0 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989 0 0 0 0 0 0 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.71428571428571419 0.85714285714285698 1 0 0 0 0 0 0 0 0 0 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 1 1 1 1 1 1 1 1 1 1 1 1 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0.16666666666666666 0.33333333333333331 0.5 0.66666666666666663 0.83333333333333326 0.99999999999999989 0 0.14285714285714285 0.2857142857142857 0.42857142857142855 0.5714285714285714 0.71428571428571419 0.85714285714285698 1\n\
prism 7 1 1 1 0 0 0.66666666666666663 1 0 0.5 1 1 0 0 0 0 0 0 0 1 1 0\n\
flag 5 1 1 0 0 1 0 1 0 0 0 0 1 1 0 0\n\
";

#[test]
fn round_3_colormaps_match_octave_and_every_call_form() {
    let mut e = Engine::default();
    for line in OCTAVE_COLORMAPS_R3.lines().filter(|l| !l.trim().is_empty()) {
        let mut words = line.split_whitespace();
        let (name, n) = (words.next().unwrap(), words.next().unwrap());
        let expected: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
        let got = values(&mut e, &format!("{name}({n})"));
        assert_eq!(got.len(), expected.len(), "{name}({n})");
        for (g, x) in got.iter().zip(&expected) {
            assert!(
                (g - x).abs() < 1e-12,
                "{name}({n}): {got:?} vs {expected:?}"
            );
        }
    }
    // lines repeats the default axes ColorOrder (MatRust's, not Octave's).
    e.execute("m = lines(9); c = get(groot,'DefaultAxesColorOrder'); one = lines(1);")
        .unwrap();
    assert_eq!(values(&mut e, "m(1:7,:)"), values(&mut e, "c"));
    assert_eq!(values(&mut e, "m(8:9,:)"), values(&mut e, "c(1:2,:)"));
    assert_eq!(values(&mut e, "one"), values(&mut e, "c(1,:)"));
    // turbo: first, middle and last entries of Google's published table.
    e.execute("m = turbo; ends = [m(1,:) m(128,:) m(256,:)];")
        .unwrap();
    let published = [
        0.18995, 0.07176, 0.23217, 0.63323, 0.99195, 0.23937, 0.4796, 0.01583, 0.01055,
    ];
    for (got, want) in values(&mut e, "ends").iter().zip(published) {
        assert!((got - want).abs() < 1e-9, "{got} {want}");
    }
    for name in [
        "turbo",
        "winter",
        "spring",
        "summer",
        "autumn",
        "pink",
        "lines",
        "white",
        "colorcube",
        "prism",
        "flag",
    ] {
        assert_eq!(
            values(&mut e, &format!("size({name})")),
            [256., 3.],
            "{name}"
        );
        assert_eq!(
            values(&mut e, &format!("size({name}(0))")),
            [0., 3.],
            "{name}"
        );
        e.execute(&format!("figure; colormap({name}(4)); a = colormap;"))
            .unwrap();
        assert_eq!(
            values(&mut e, "a"),
            values(&mut e, &format!("{name}(4)")),
            "{name}"
        );
        e.execute(&format!(
            "colormap('{name}'); b = colormap; colormap {name}; c = colormap; close all;"
        ))
        .unwrap();
        assert_eq!(
            values(&mut e, "b"),
            values(&mut e, &format!("{name}(256)")),
            "{name}"
        );
        assert_eq!(values(&mut e, "c"), values(&mut e, "b"), "{name}");
    }
}

#[test]
fn text_and_line_parent_leave_current_axes_unchanged() {
    let mut e = matrust::Engine::default();
    e.execute("figure;subplot(1,2,1);a=gca;subplot(1,2,2);b=gca;t=text(1,2,'hello','Parent',a);h=line([1 2],[3 4],'Parent',a);assert(isequal(get(t,'Parent'),a));assert(isequal(get(h,'Parent'),a));assert(isequal(gca,b));").unwrap();
    assert!(e.execute("text(1,2,'bad','Parent',3)").is_err());
}

#[test]
fn ylabel_targets_colorbar_label() {
    let mut e = Engine::default();
    e.execute("figure;cb=colorbar;h=ylabel(cb,'Intensity');s=get(get(cb,'Label'),'String');assert(isequal(h,get(cb,'Label')));").unwrap();
    assert_eq!(text(&mut e, "s"), "Intensity");
}

#[test]
fn axes_direction_reverses_x_in_svg() {
    let mut e = Engine::default();
    e.execute("plot([0 1],[0 1]);a=gca;set(a,'XTick',[0 1],'XDir','ReVeRsE','YDir','reverse');d=get(a,'XDir');y=get(a,'YDir');").unwrap();
    assert_eq!(text(&mut e, "d"), "reverse");
    assert_eq!(text(&mut e, "y"), "reverse");
    let svg = svg(&e);
    let x_for = |label: &str| -> f64 {
        let end = svg.find(&format!(">{label}</text>")).unwrap();
        let start = svg[..end].rfind("<text ").unwrap();
        let tag = &svg[start..end];
        let x = tag
            .split("x=\"")
            .nth(1)
            .unwrap()
            .split('\"')
            .next()
            .unwrap();
        x.parse().unwrap()
    };
    assert!(x_for("0") > x_for("1"));
    assert!(e.execute("set(a,'XDir','sideways')").is_err());
}

#[test]
fn figure_prefixes_and_callbacks_round_trip() {
    let mut e = Engine::default();
    e.execute("f=figure;set(f,'pos',[1 2 300 200]);p=get(f,'poS');a=gca;set(a,'xgri','on');x=get(a,'xgri');").unwrap();
    assert_eq!(values(&mut e, "p"), [1., 2., 300., 200.]);
    assert_eq!(text(&mut e, "x"), "on");
    let error = e
        .execute("set(f,'window','normal')")
        .unwrap_err()
        .to_string();
    assert!(error.contains("Ambiguous") && error.contains("WindowState"));
    for prop in [
        "SizeChangedFcn",
        "ResizeFcn",
        "KeyPressFcn",
        "KeyReleaseFcn",
        "WindowButtonDownFcn",
        "WindowButtonUpFcn",
        "WindowButtonMotionFcn",
        "WindowScrollWheelFcn",
        "CloseRequestFcn",
        "ButtonDownFcn",
        "DeleteFcn",
        "CreateFcn",
    ] {
        e.execute(&format!("set(f,'{prop}',@sin);v=get(f,'{prop}');assert(isa(v,'function_handle'));set(f,'{prop}',{{@sin,3}});v=get(f,'{prop}');assert(iscell(v));set(f,'{prop}','abc');v=get(f,'{prop}');assert(strcmp(v,'abc'));set(f,'{prop}',[]);")).unwrap();
    }
}

#[test]
fn label_rotation_round_trips() {
    let mut e = Engine::default();
    e.execute("plot(1:3);h=ylabel('Y','Rotation',45);r=get(h,'Rotation');t=title('T','Rotation',30);q=get(t,'Rotation');").unwrap();
    assert_eq!(values(&mut e, "r"), [45.]);
    assert_eq!(values(&mut e, "q"), [30.]);
}

#[test]
fn constant_lines_and_rectangles_print_no_answer() {
    let mut e = Engine::default();
    let result = e
        .execute("plot(1:3)\nhold on\nyline(2)\nxline([1 2])\nrectangle('Position',[1 1 1 1])\nh = yline(1);")
        .unwrap();
    assert!(result.output.is_empty(), "{:?}", result.output);
    assert!(e.array("ans").is_none() && e.array("h").is_some());
}
