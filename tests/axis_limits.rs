//! Automatic axis limits: they go on to the next axis number, or follow the
//! data as `axis tight` and `axis padded` ask. Contract: the public MathWorks
//! pages of `xlim`, `axis` and the Axes properties `XLimitMethod`, `XLimMode`.
use matrust::{Array, Engine, files, plot::LimitMethod};

fn run(e: &mut Engine, code: &str) {
    if let Err(error) = e.execute(code) {
        panic!("{code}: {error}");
    }
}
/// Shown limits of the current axes after `code` in a new figure.
fn limits(code: &str) -> [f64; 4] {
    let mut e = Engine::default();
    run(&mut e, code);
    shown(&e)
}
fn shown(e: &Engine) -> [f64; 4] {
    let (x, y) = e.figure.as_ref().unwrap().bounds();
    [x[0], x[1], y[0], y[1]]
}
fn text(e: &mut Engine, code: &str) -> String {
    run(e, &format!("answer = {code};"));
    match &e.workspace()["answer"] {
        Array::Character(text) => String::from_utf16_lossy(text.units()),
        other => panic!("{code} returned {other:?}"),
    }
}
fn close(got: [f64; 4], want: [f64; 4], code: &str) {
    for (a, b) in got.iter().zip(want) {
        assert!((a - b).abs() <= 1e-9 * b.abs().max(1.), "{code}: {got:?}");
    }
}

#[test]
fn automatic_limits_end_at_axis_numbers() {
    for (code, want) in [
        ("plot([0 9.7],[2 48])", [0., 10., 0., 50.]),
        ("plot(1:10)", [1., 10., 1., 10.]),
        ("x=linspace(0,2*pi,100);plot(x,sin(x))", [0., 7., -1., 1.]),
        ("plot([0 0.3],[0 0.6])", [0., 0.3, 0., 0.6]),
        ("plot([1e6 1.2e6],[0 3.3e-9])", [1e6, 1.2e6, 0., 3.5e-9]),
        ("plot([-3.2 4.1],[-0.4 0.4])", [-4., 5., -0.4, 0.4]),
        ("bar([3 7 2])", [0.5, 3.5, 0., 7.]),
        ("stem([1 2 3])", [1., 3., 0., 3.]),
        // No range: one unit to each side.
        ("plot([1 2 3],[5 5 5])", [1., 3., 4., 6.]),
        ("plot(3,4,'o')", [2., 4., 3., 5.]),
    ] {
        assert_eq!(limits(code), want, "{code}");
    }
}

#[test]
fn logarithmic_limits_end_at_whole_decades() {
    for (code, want) in [
        ("loglog([1.2 900],[0.03 7])", [1., 1000., 0.01, 10.]),
        ("semilogy(1:3,[1 30 21000])", [1., 3., 1., 1e5]),
        ("semilogx([10 1000],[0 1])", [10., 1000., 0., 1.]),
    ] {
        assert_eq!(limits(code), want, "{code}");
    }
}

#[test]
fn time_limits_end_at_a_round_time() {
    let mut e = Engine::default();
    let mut limit = |code: &str| {
        run(&mut e, code);
        text(&mut e, "char(strjoin(string(xlim),' | '))")
    };
    assert_eq!(
        limit("plot(datetime(2026,12,28,8,10,0)+minutes([0 400]),[0 1])"),
        "28-Dec-2026 08:00:00 | 28-Dec-2026 15:00:00"
    );
    assert_eq!(
        limit("plot(datetime(2026,1,1)+days([0 200]),[0 1])"),
        "01-Jan-2026 | 01-Aug-2026"
    );
    assert_eq!(
        limit("plot(datetime(2020,3,1)+days([0 1500]),[0 1])"),
        "01-Jan-2020 | 01-Jan-2025"
    );
    assert_eq!(limit("plot(minutes([0 8.4]),[0 1])"), "0 min | 10 min");
}

#[test]
fn tight_and_padded_limits_follow_the_data() {
    let mut e = Engine::default();
    run(&mut e, "plot([0 10],[2 48]);hold on;axis tight");
    assert_eq!(shown(&e), [0., 10., 2., 48.]);
    // The choice stays when more data arrive.
    run(&mut e, "plot([3 12.5],[1 2])");
    assert_eq!(shown(&e), [0., 12.5, 1., 48.]);
    run(&mut e, "axis padded");
    close(shown(&e), [-0.875, 13.375, -2.29, 51.29], "padded");
    run(&mut e, "axis auto");
    assert_eq!(shown(&e), [0., 14., 0., 50.]);
    // A new plot starts with the default again.
    run(&mut e, "axis tight;hold off;plot([0 9.7],[2 48])");
    assert_eq!(shown(&e), [0., 10., 0., 50.]);
}

#[test]
fn limit_words_set_and_answer_one_axis() {
    let mut e = Engine::default();
    run(&mut e, "plot([0 9.7],[2 48]);xlim tight");
    assert_eq!(shown(&e), [0., 9.7, 0., 50.]);
    assert_eq!(text(&mut e, "xlim('method')"), "tight");
    assert_eq!(text(&mut e, "ylim('method')"), "tickaligned");
    assert_eq!(text(&mut e, "xlim('mode')"), "auto");
    run(&mut e, "ylim manual;xlim('tickaligned')");
    assert_eq!(text(&mut e, "ylim('mode')"), "manual");
    assert_eq!(shown(&e), [0., 10., 0., 50.]);
    // Beside one fixed end the other is the end of the data.
    run(&mut e, "xlim([-1 inf]);ylim([-inf 60])");
    assert_eq!(shown(&e), [-1., 9.7, 2., 60.]);
    let error = e.execute("xlim('wide')").unwrap_err().to_string();
    assert!(error.contains("tickaligned"), "{error}");
}

#[test]
fn axes_properties_hold_mode_and_method() {
    let mut e = Engine::default();
    run(&mut e, "plot([0 9.7],[2 48]);a=gca;");
    assert_eq!(text(&mut e, "a.XLimitMethod"), "tickaligned");
    assert_eq!(text(&mut e, "a.XLimMode"), "auto");
    run(&mut e, "a.XLimitMethod='tight';set(a,'YLimMode','manual')");
    assert_eq!(shown(&e), [0., 9.7, 0., 50.]);
    assert_eq!(text(&mut e, "get(a,'YLimMode')"), "manual");
    run(&mut e, "a.YLim=[0 1];a.YLimMode='auto'");
    assert_eq!(shown(&e), [0., 9.7, 0., 50.]);
    run(&mut e, "surf(peaks(49));z1=zlim;axis tight;z2=zlim;");
    assert_eq!(shown(&e), [1., 49., 1., 49.]);
    run(
        &mut e,
        "ok=isequal(z1,[-8 10])&&all(abs(z2-[-6.5466 8.0752])<1e-4);",
    );
    assert!(matches!(&e.workspace()["ok"], Array::Logical(v) if v.data() == [1]));
}

#[test]
fn both_sides_of_yyaxis_have_their_own_limits() {
    let mut e = Engine::default();
    run(
        &mut e,
        "yyaxis left;plot([0 9.7],[2 48]);yyaxis right;plot([0 9.7],[0.2 0.77]);r1=ylim;ylim tight;r2=ylim;yyaxis left;l=ylim;ok=isequal(r1,[0.2 0.8])&&isequal(r2,[0.2 0.77])&&isequal(l,[0 50]);",
    );
    assert!(matches!(&e.workspace()["ok"], Array::Logical(v) if v.data() == [1]));
}

#[test]
fn charts_that_fill_their_axes_end_at_the_data() {
    for (code, want) in [
        ("imagesc(magic(4))", [0.5, 4.5, 0.5, 4.5]),
        ("pcolor(magic(5))", [1., 5., 1., 5.]),
        // Contour lines end before the grid; the axes show all of it.
        ("contour(peaks(30))", [1., 30., 1., 30.]),
        ("contourf(peaks(30))", [1., 30., 1., 30.]),
        (
            "contour(0:0.3:2.9,(0:9)/7,magic(10))",
            [0., 2.7, 0., 9. / 7.],
        ),
    ] {
        close(limits(code), want, code);
    }
}

#[test]
fn a_figure_file_keeps_the_method_and_the_contour_grid() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("limits.mrfig");
    for (code, want) in [
        ("plot([0 9.7],[2 48]);axis tight", [0., 9.7, 2., 48.]),
        ("contour(peaks(30))", [1., 30., 1., 30.]),
    ] {
        let mut e = Engine::default();
        run(&mut e, code);
        files::save_figure(&path, e.figure.as_ref().unwrap()).unwrap();
        let opened = files::load_figure(&path).unwrap();
        assert_eq!(opened.extras.limit_methods[0], LimitMethod::Tight);
        let (x, y) = opened.bounds();
        close([x[0], x[1], y[0], y[1]], want, code);
    }
}

#[test]
fn a_reconstruction_script_shows_the_same_limits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("limits_again.m");
    let go = std::sync::atomic::AtomicBool::new(false);
    for code in [
        "plot([0 9.7],[2 48])",
        "plot([0 9.7],[2 48]);axis tight",
        "plot([0 9.7],[2 48]);xlim padded",
        "contour(0:0.3:2.9,(0:9)/7,magic(10))",
    ] {
        let mut e = Engine::default();
        run(&mut e, code);
        files::write_matlab_plot_reconstruction_with_cancel(&path, e.figure.as_ref().unwrap(), &go)
            .unwrap();
        let mut again = Engine::default();
        again
            .execute_document(&std::fs::read_to_string(&path).unwrap(), &path)
            .unwrap();
        close(shown(&again), shown(&e), code);
        assert_eq!(
            again.figure.as_ref().unwrap().extras.limit_methods,
            e.figure.as_ref().unwrap().extras.limit_methods,
            "{code}"
        );
    }
}

#[test]
fn exported_contour_bands_have_no_seams() {
    let mut e = Engine::default();
    run(&mut e, "contourf(peaks(30),'LineColor','none')");
    let svg = e.figure.as_ref().unwrap().svg();
    // Neighbouring faces of one colour overlap by a thin outline. A patch of a
    // single face stays bare: the outlines of its neighbours cover its edges,
    // as long as no two bare faces share a colour.
    let attribute = |polygon: &str, name: &str| {
        let rest = polygon.split_once(&format!(" {name}=\"")).unwrap().1;
        rest.split('"').next().unwrap().to_owned()
    };
    let faces: Vec<_> = svg
        .split("<polygon")
        .skip(1)
        .map(|p| (attribute(p, "fill"), attribute(p, "stroke")))
        .collect();
    assert!(faces.len() > 20, "{}", faces.len());
    for (fill, stroke) in &faces {
        if stroke == "none" {
            let bare = faces
                .iter()
                .filter(|face| *face == &(fill.clone(), stroke.clone()));
            assert_eq!(bare.count(), 1, "{fill}");
        } else {
            assert_eq!(stroke, fill);
        }
    }
}

#[test]
fn points_on_the_frame_are_exported_in_full() {
    // The points reach both ends of both automatic axes.
    let clipped = |script: &str| {
        let mut e = Engine::default();
        run(&mut e, script);
        let svg = e.figure.as_ref().unwrap().svg();
        svg.contains("<g clip-path=\"url(#axes)\">")
    };
    assert!(!clipped("plot(0:5:10,[0 5 10],'o')"));
    assert!(!clipped("scatter([0 5 10],[0 5 10],200)"));
    assert!(!clipped("semilogy([1 2 3],[1 10 100],'o')"));
    assert!(!clipped(
        "plot(0:5:10,[0 5 10],'o'); xlim([0 10]); ylim([-1 10])"
    ));
    // What goes on beyond the frame is still cut there.
    assert!(clipped("plot(0:5:10,[0 5 10],'o'); xlim([0 9])"));
    assert!(clipped("plot(0:5:10,[0 5 10]); ylim([1 10])"));
}
