//! EPS tests that build their figure with the engine (from src/export/eps_tests.rs).
use crate::export::eps::tests::text;
use crate::export::export_eps_with_cancel;
use crate::plot::Canvas;
use resvg::usvg;
use std::sync::atomic::AtomicBool;

#[test]
fn outline_text_and_five_ordinary_plot_families_use_real_vector_content() {
    let mut engine = crate::Engine::default();
    engine.execute("plot([1 2 3],[2 3 2],'o-');hold on;stairs([1 2 3],[1 2 1]);stem([1 2 3],[3 4 3]);scatter([1 2 3],[4 3 4]);bar([1 2 3],[1 1 1]);title('Outlined text');xlabel('X axis');ylabel('Y axis');legend('line','stairs','stem','scatter','bar');").unwrap();
    let f = engine.figure.as_ref().unwrap();
    let before = f.clone();
    let svg = f
        .svg_on_canvas_with_cancel(Canvas::default(), &AtomicBool::new(false))
        .unwrap();
    let tree = usvg::Tree::from_str(&svg, &crate::export::svg_render_options()).unwrap();
    let s = text(&tree);
    assert!(s.matches("curveto").count() > 5);
    assert!(s.matches("fill\n").count() > 10);
    assert!(!s.contains("Outlined text"));
    assert!(f.same_snapshot(&before));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vector.eps");
    export_eps_with_cancel(
        f,
        &path,
        Canvas {
            width: 640.,
            height: 480.,
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("%%BoundingBox: 0 0 640 480"));
}
#[test]
fn public_export_cancellation_keeps_destination_and_legacy_svg_canvas_bytes() {
    let mut engine = crate::Engine::default();
    engine.execute("plot([1 2],[3 4]);").unwrap();
    let f = engine.figure.as_ref().unwrap();
    for canvas in [
        Canvas::default(),
        Canvas {
            width: 640.,
            height: 480.,
        },
        Canvas {
            width: 1440.5,
            height: 900.25,
        },
    ] {
        assert_eq!(
            f.svg_on_canvas(canvas).unwrap(),
            f.svg_on_canvas_with_cancel(canvas, &AtomicBool::new(false))
                .unwrap()
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.eps");
    std::fs::write(&path, b"sentinel").unwrap();
    assert!(export_eps_with_cancel(f, &path, Canvas::default(), &AtomicBool::new(true)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn actual_generated_patch_textbox_log_legend_and_tiled_clips_encode() {
    let scripts = [
        "f=figure('Color',[.2 .4 .6]);a=gca;h=plot(a,[1 2],[1 100]);set(a,'YScale','log','YLim',[1 100]);hold(a,'on');patch('Parent',a,'XData',[1;1.5;2],'YData',[2;20;2],'FaceColor',[1 0 0],'EdgeColor','none');legend(a,h,{'line'},'Interpreter','none','Location','eastoutside');annotation(f,'textbox',[.1 .8 .8 .1],'String','Literal <&> text','Interpreter','none','EdgeColor','none');",
        "subplot(2,2,1);plot([1 2],[3 4]);subplot(2,2,2);plot([1 2],[-2 -20]);set(gca,'YScale','log','YLim',[-20 -2]);subplot(2,2,3);scatter([1 2],[5 6]);subplot(2,2,4);stem([1 2],[3 4],'BaseValue',2);",
    ];
    for script in scripts {
        let mut engine = crate::Engine::default();
        engine.execute(script).unwrap();
        let f = engine.figure.as_ref().unwrap();
        let svg = f
            .svg_on_canvas_with_cancel(
                Canvas {
                    width: 640.,
                    height: 480.,
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        let tree = usvg::Tree::from_str(&svg, &crate::export::svg_render_options()).unwrap();
        let encoded = text(&tree);
        assert!(encoded.matches("clip newpath").count() >= 2);
        assert!(encoded.matches("setmatrix").count() >= 1);
    }
}
