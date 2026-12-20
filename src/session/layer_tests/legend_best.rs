//! Prepared legend-best test that builds its axes through the engine
//! (from the inline test module of src/plot/legend_best.rs, same module name).
mod prepared_tests {
    use crate::plot::{
        LegendBestCache, LegendBestPrepared, LegendBestView, LegendRect, best_legend_location,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn prepared_best_uses_validated_shared_snapshot_with_exact_original_probe_results() {
        let mut engine = crate::Engine::default();
        engine
            .execute("x=1:8193;semilogy(x,x);legend('Signal','Location','best');")
            .unwrap();
        let axes = &engine.figure.as_ref().unwrap().axes;
        let cancel = AtomicBool::new(false);
        let prepared = LegendBestPrepared::new(axes, &cancel).unwrap();
        assert!(
            axes.series[0]
                .points
                .same_storage(&prepared.source.series[0].points)
        );
        let view = LegendBestView {
            bounds: [0., 8200., 0., 4.],
            transforms: axes.axis_transforms(),
            frame: LegendRect::new([0., 0., 800., 600.]),
            extent: [140., 40.],
        };
        let expected = best_legend_location(axes, view, None).unwrap();
        let mut cache = LegendBestCache::default();
        assert_eq!(prepared.resolve(&mut cache, view, false).unwrap(), expected);
        assert_eq!(prepared.resolve(&mut cache, view, false).unwrap(), expected);
        assert!(prepared.matches(axes));
        let mut changed = axes.clone();
        changed.series[0].visible = false;
        assert!(!prepared.matches(&changed));
        changed = axes.clone();
        changed.series[0].points = axes.series[0].points.materialize(&cancel).unwrap().into();
        assert!(!prepared.matches(&changed));
        let invalid_view = LegendBestView {
            bounds: [1., 1., 0., 4.],
            ..view
        };
        assert!(prepared.resolve(&mut cache, invalid_view, false).is_err());
        let mut invalid = axes.clone();
        invalid.xlim = Some([1., 1.]);
        assert!(LegendBestPrepared::new(&invalid, &cancel).is_err());
        assert!(
            LegendBestCache::default()
                .resolve(&invalid, view, false)
                .is_err()
        );
        cancel.store(true, Ordering::Relaxed);
        assert!(LegendBestPrepared::new(axes, &cancel).is_err());
        cancel.store(false, Ordering::Relaxed);
        assert!(LegendBestPrepared::new(axes, &cancel).is_ok());
    }
}
