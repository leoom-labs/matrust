//! Look of figures that real use showed to be wrong: numbers on the
//! axes, width of a legend, the box of `axis image` and `spy`.
use matrust::{
    Engine,
    plot::{Figure, axis_numbers, number_step},
};

fn figure(source: &str) -> Figure {
    let mut engine = Engine::default();
    engine
        .execute(source)
        .unwrap_or_else(|error| panic!("{source}: {error}"));
    engine.figure.expect("a figure")
}
/// The texts of an exported figure in the order of the file.
fn texts(svg: &str) -> Vec<String> {
    svg.split("<text")
        .skip(1)
        .filter_map(|part| {
            let body = part.split_once('>')?.1.split("</text>").next()?;
            let mut text = String::new();
            let mut tag = false;
            for c in body.chars() {
                match c {
                    '<' => tag = true,
                    '>' => tag = false,
                    c if !tag => text.push(c),
                    _ => {}
                }
            }
            Some(text)
        })
        .collect()
}

#[test]
fn steps_are_one_two_or_five_times_a_power_of_ten() {
    let any = |_: f64| true;
    for (span, step) in [
        (2., 0.2),
        (10., 1.),
        (1., 0.1),
        (500., 50.),
        (500.00000001, 50.),
        (37., 5.),
        (0.3, 0.05),
        (7e6, 1e6),
    ] {
        assert_eq!(number_step(span, any), Some(step), "span {span}");
    }
    // Room for five numbers only: the next step that fits.
    assert_eq!(number_step(10., |step| 10. / step <= 5.), Some(2.));
    assert_eq!(number_step(0., any), None);
    assert_eq!(number_step(f64::NAN, any), None);
    assert_eq!(number_step(1., |_| false), None);
}

#[test]
fn both_ends_of_an_axis_get_their_number() {
    assert_eq!(axis_numbers([24., 26.], 0.5), [24., 24.5, 25., 25.5, 26.]);
    // 3 * 0.1 lies above 0.3 and still counts.
    assert_eq!(axis_numbers([0., 0.3], 0.1).len(), 4);
    assert_eq!(axis_numbers([0.1, 0.9], 0.5), [0.5]);
    assert!(axis_numbers([0., 1.], 1e-6).is_empty());
}

#[test]
fn exported_figures_number_the_axes_like_the_window() {
    let svg = figure("plot([0 5 10],[24 25 26]);axis([0 10 24 26]);").svg();
    let texts = texts(&svg);
    let numbers: Vec<f64> = texts.iter().filter_map(|t| t.parse().ok()).collect();
    for wanted in [0., 1., 5., 9., 10., 24., 25., 26.] {
        assert!(numbers.contains(&wanted), "{wanted} is missing: {texts:?}");
    }
}

#[test]
fn an_exported_legend_is_as_wide_as_its_longest_entry() {
    let widest_box = |names: &str| {
        let svg = figure(&format!("plot([0 1],[0 1;1 0]);legend({names});")).svg();
        // The box of the legend is the only white rectangle with rounded or
        // drawn border inside the axes: the narrowest rectangle with a stroke.
        svg.split("<rect")
            .skip(1)
            .filter_map(|part| {
                let tag = part.split('>').next()?;
                if !tag.contains("stroke=") {
                    return None;
                }
                let width = tag.split("width=\"").nth(1)?.split('"').next()?;
                width.parse::<f64>().ok()
            })
            .fold(f64::INFINITY, f64::min)
    };
    let (short, long) = (
        widest_box("'a','b'"),
        widest_box("'Measured current','Filtered'"),
    );
    assert!(short < 100., "{short}");
    assert!(long > short + 40., "{short} {long}");
}

#[test]
fn axis_image_and_spy_leave_no_empty_strips() {
    let image = figure("plot([0 4],[0 2]);axis image;");
    let shape = image.axes.plot_box_aspect().expect("a shaped box");
    let (x, y) = image.axes.bounds();
    assert!((shape[0] / shape[1] - (x[1] - x[0]) / (y[1] - y[0])).abs() < 1e-12);
    // `axis equal` keeps the whole box and `axis normal` frees it again.
    for source in [
        "plot([0 4],[0 2]);axis equal;",
        "plot([0 4],[0 2]);axis image;axis equal;",
        "plot([0 4],[0 2]);axis image;axis normal;",
        "plot([0 4],[0 2]);",
    ] {
        assert_eq!(figure(source).axes.plot_box_aspect(), None, "{source}");
    }
    let spy = figure("spy(ones(3,9));");
    let shape = spy.axes.plot_box_aspect().expect("a shaped box");
    assert!((shape[0] / shape[1] - 10. / 4.).abs() < 1e-12, "{shape:?}");
}

#[test]
fn a_saved_figure_keeps_axis_equal_and_axis_image() {
    let folder = tempfile::tempdir().unwrap();
    for (command, equal, tight) in [
        ("axis equal", true, false),
        ("axis image", true, true),
        ("axis normal", false, false),
    ] {
        let mut engine = Engine::default();
        engine.set_file_directory(folder.path()).unwrap();
        engine
            .execute(&format!(
                "plot([0 4],[0 2]);{command};savefig('kept.mrfig');close all;openfig('kept.mrfig');"
            ))
            .unwrap();
        let extras = &engine.figure.as_ref().unwrap().axes.extras;
        assert_eq!(
            (extras.equal_aspect, extras.tight_plot_box),
            (equal, tight),
            "{command}"
        );
    }
}

/// usvg took a serif font for Arial on computers that do not have it.
#[cfg(feature = "plot-export")]
#[test]
fn arial_is_replaced_by_a_font_with_its_shapes() {
    use resvg::usvg;
    let options = matrust::export::svg_render_options();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="30"><text x="5" y="20" font-family="Arial">Volt</text></svg>"#;
    let tree = usvg::Tree::from_str(svg, &options).unwrap();
    let names = |face: &usvg::fontdb::FaceInfo| -> Vec<String> {
        face.families.iter().map(|(name, _)| name.clone()).collect()
    };
    let similar = [
        "Arial",
        "Liberation Sans",
        "Arimo",
        "Helvetica",
        "Nimbus Sans",
        "DejaVu Sans",
    ];
    let known: Vec<_> = options.fontdb.faces().flat_map(names).collect();
    let Some(best) = similar.iter().find(|name| known.iter().any(|k| k == *name)) else {
        eprintln!("this computer has no font like Arial");
        return;
    };
    fn first_text(group: &usvg::Group) -> Option<&usvg::Text> {
        group.children().iter().find_map(|node| match node {
            usvg::Node::Text(text) => Some(&**text),
            usvg::Node::Group(group) => first_text(group),
            _ => None,
        })
    }
    let text = first_text(tree.root()).expect("the text");
    let glyph = &text.layouted()[0].positioned_glyphs[0];
    let chosen = names(tree.fontdb().face(glyph.font).unwrap());
    assert!(
        chosen.iter().any(|name| name == best),
        "{chosen:?}, not {best}"
    );
}

/// The labels of the active legend, joined with "|".
fn legend_text(engine: &Engine) -> String {
    let axes = &engine.figure.as_ref().unwrap().axes;
    let labels: Vec<_> = axes
        .legend_entries()
        .map(|(_, entry)| entry.label.to_string())
        .collect();
    labels.join("|")
}

/// Fault 18: `legend` ignored the lines of `xline` and `yline`.
#[test]
fn a_legend_lists_constant_lines_in_the_order_of_creation() {
    let mut e = Engine::default();
    let output = e
        .execute("plot([1 2],[3 4]);yline(3.5,'r--');hold on;plot([1 2],[4 3]);legend('Speed','Limit','Return');")
        .unwrap()
        .output;
    assert!(output.is_empty(), "{output:?}");
    assert_eq!(legend_text(&e), "Speed|Limit|Return");
    let svg = e.figure.as_ref().unwrap().svg();
    let entry = &svg[svg.find("<title>Limit</title>").unwrap()..];
    let entry = &entry[..entry.find("</g></g>").unwrap()];
    assert!(entry.contains("stroke-dasharray=\"8 5\""), "{entry}");
    // Fewer labels name the first objects only, more labels are one too many.
    e.execute("legend('Speed');").unwrap();
    assert_eq!(legend_text(&e), "Speed");
    let output = e.execute("legend('a','b','c','d');").unwrap().output;
    assert!(output.join("").contains("Ignoring extra legend entries"));
}

#[test]
fn a_constant_line_without_a_name_is_listed_by_number() {
    let mut e = Engine::default();
    e.execute("plot([1 2],[3 4]);yline(3.5,'r--','Limit');legend('Location','best');")
        .unwrap();
    assert_eq!(legend_text(&e), "data1|data2");
    e.execute("xline(1.5);").unwrap();
    assert_eq!(legend_text(&e), "data1|data2|data3");
    // An empty label leaves a line out, also later.
    e.execute("legend('Speed','','Start');legend('show');")
        .unwrap();
    assert_eq!(legend_text(&e), "Speed|Start");
}

#[test]
fn a_constant_line_enters_and_leaves_the_legend_with_its_handle() {
    let mut e = Engine::default();
    e.execute("p=plot([1 2],[3 4]);y=yline(3.5);x=xline(1.5);legend([y p],'Limit','Speed');")
        .unwrap();
    assert_eq!(legend_text(&e), "Limit|Speed");
    e.execute("delete(y);").unwrap();
    assert_eq!(legend_text(&e), "Speed");
    // With a name of its own a line joins a legend that is already there.
    e.execute("yline(3.2,'DisplayName','Alarm');").unwrap();
    assert!(
        e.figure
            .as_ref()
            .unwrap()
            .svg()
            .contains("<title>Alarm</title>")
    );
    let axes = &mut e.figure.as_mut().unwrap().axes;
    let mut visible = axes.legend_visibility();
    assert_eq!(visible, [true; 3]);
    visible[2] = false;
    axes.set_legend_visibility(&visible);
    assert!(axes.series[0].visible && !axes.extras.constant_lines[1].visible);
}

#[test]
fn a_saved_figure_and_its_script_keep_a_constant_line_in_the_legend() {
    let folder = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(folder.path()).unwrap();
    e.execute("plot([1 2],[3 4]);yline(3.5,'r--');hold on;plot([1 2],[4 3]);legend('Speed','Limit','Return');savefig('kept.mrfig');")
        .unwrap();
    let svg = e.figure.as_ref().unwrap().svg();
    let script = matrust::files::matlab_plot_script(
        e.figure.as_ref().unwrap(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    e.execute("close all;openfig('kept.mrfig');").unwrap();
    assert_eq!(legend_text(&e), "Speed|Limit|Return");
    assert!(e.figure.as_ref().unwrap().svg() == svg);
    let mut again = Engine::default();
    again
        .execute(&script)
        .unwrap_or_else(|error| panic!("{error}: {script}"));
    assert_eq!(legend_text(&again), "Speed|Limit|Return");
}
