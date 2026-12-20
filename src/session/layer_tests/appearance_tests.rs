//! Figure appearance tests that run plot, clf and tiledlayout through the engine
//! (from src/plot/appearance_tests.rs).
use crate::plot::{Arrangement, BaseTheme, Figure, FigureAppearance, TileGrid};

#[test]
fn plot_and_clf_keep_figure_intent_and_clf_reset_restores_defaults() {
    let mut engine = crate::Engine::default();
    engine.set_graphics_theme_context(BaseTheme::Dark);
    engine
        .execute("f=figure('Name','persist','Color',[1 1 1],'Theme','dark','Units','inches','Position',[1 2 4 3],'NumberTitle','off');plot([1 2],[3 4]);")
        .unwrap();
    let figure = engine.figure.as_ref().unwrap().clone();
    engine.execute("clf;").unwrap();
    let cleared = engine.figure.as_ref().unwrap();
    assert_eq!(cleared.appearance, figure.appearance);
    assert_eq!(cleared.color, figure.color);
    assert_eq!(cleared.name, figure.name);
    assert_eq!(cleared.position, figure.position);
    assert_eq!(cleared.units, figure.units);
    assert_eq!(cleared.number_title, figure.number_title);
    assert!(cleared.identity.same_object(&figure.identity));
    assert!(cleared.series.is_empty());
    engine.execute("plot([2 4],[6 8]);").unwrap();
    assert_eq!(
        engine.figure.as_ref().unwrap().appearance,
        figure.appearance
    );
    let replotted = engine.figure.as_ref().unwrap().clone();
    assert!(engine.execute("clf('invalid');").is_err());
    assert!(replotted.same_snapshot(engine.figure.as_ref().unwrap()));
    engine.execute("clf('reset');").unwrap();
    let reset = engine.figure.as_ref().unwrap();
    let defaults = Figure::default();
    assert_eq!(reset.appearance, defaults.appearance);
    assert_eq!(reset.color, defaults.color);
    assert_eq!(reset.name, defaults.name);
    assert_eq!(reset.number_title, defaults.number_title);
    assert_eq!(reset.position, figure.position);
    assert_eq!(reset.units, figure.units);
    assert!(reset.identity.same_object(&figure.identity));
    assert!(reset.series.is_empty());
}

#[test]
fn tiled_conversions_keep_figure_properties_and_existing_tiles_keep_shared_samples() {
    let fresh = Figure::tiled_layout(TileGrid::new(Arrangement::Fixed, 1, 2).unwrap()).unwrap();
    assert_eq!(fresh.appearance, Some(FigureAppearance::default()));
    for conversion in ["tiledlayout(1,2);nexttile;", "nexttile;"] {
        for legacy in [false, true] {
            let mut engine = crate::Engine::default();
            engine.execute("f=figure('Name','tiled intent','Color',[0.1 0.2 0.3],'Theme','dark');plot([0 1],[1 2]);").unwrap();
            if legacy {
                engine.figure.as_mut().unwrap().appearance = None;
            }
            let before = engine.figure.as_ref().unwrap().clone();
            engine.execute(conversion).unwrap();
            let converted = engine.figure.as_ref().unwrap();
            assert!(converted.identity.same_object(&before.identity));
            assert_eq!(converted.name, before.name);
            assert_eq!(converted.color, before.color);
            assert_eq!(converted.appearance, before.appearance);
            engine.execute("plot([0 1],[3 4]);").unwrap();
            let points = engine.figure.as_ref().unwrap().series[0].points.clone();
            engine.execute("nexttile(1);").unwrap();
            let selected = engine.figure.as_ref().unwrap();
            assert!(selected.series[0].points.same_storage(&points));
            assert_eq!(selected.name, before.name);
            assert_eq!(selected.color, before.color);
            assert_eq!(selected.appearance, before.appearance);
        }
    }
}
