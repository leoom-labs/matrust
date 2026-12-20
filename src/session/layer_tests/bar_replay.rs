//! Bar replay tests that build their figure with the engine (from src/files/bar_replay.rs).
use crate::files::plot_script::bar_replay::{
    Candidates, Plan, emit_inline_group_blocks, matches_factors,
};
use std::cell::Cell;
use std::fmt::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
#[test]
fn inline_blocks_cancel_between_chunks_without_publishing_and_retry_exactly() {
    struct StopAfterBlock<'a> {
        text: String,
        stop: &'a AtomicBool,
    }
    impl Write for StopAfterBlock<'_> {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.text.push_str(value);
            if self.text.ends_with("];\n") {
                self.stop.store(true, Ordering::Relaxed);
            }
            Ok(())
        }
    }
    let mut engine = crate::Engine::default();
    engine.execute("bar(1:256,-(1:256));").unwrap();
    let figure = engine.figure.unwrap();
    let before = figure.clone();
    let stop = AtomicBool::new(false);
    let mut output = StopAfterBlock {
        text: String::new(),
        stop: &stop,
    };
    assert!(
        emit_inline_group_blocks(&mut output, &figure.axes, 0..1, 1, "mr_group_y", &stop).is_err()
    );
    assert!(output.text.contains("mr_bar_values_1"));
    assert!(!output.text.contains("mr_bar_values_2"));
    assert!(!output.text.contains("mr_group_y ="));
    assert!(figure.same_snapshot(&before));
    assert!(
        figure.series[0]
            .points
            .same_storage(&before.series[0].points)
    );
    stop.store(false, Ordering::Relaxed);
    let mut retry = String::new();
    emit_inline_group_blocks(&mut retry, &figure.axes, 0..1, 1, "mr_group_y", &stop).unwrap();
    let mut replay = crate::Engine::default();
    replay.execute(&retry).unwrap();
    let values = replay.workspace();
    let actual = values["mr_group_y"].as_numeric().unwrap();
    assert_eq!((actual.rows(), actual.cols()), (256, 1));
    for (index, point) in figure.series[0].points.iter().enumerate() {
        assert_eq!(actual.get(index, 0).to_bits(), point[1].to_bits());
    }
    assert!(!values.keys().any(|name| name.starts_with("mr_bar_values_")));
}

#[test]
fn exact_batch_planning_cancels_mid_scan_without_changing_sources_and_retries() {
    let mut engine = crate::Engine::default();
    engine
        .execute("bar(1:5000,[ones(5000,1) 2*ones(5000,1)]);")
        .unwrap();
    let figure = engine.figure.unwrap();
    let before = figure.clone();
    let visits = Cell::new(0usize);
    let result = Plan::new_checked(&figure, &|| {
        visits.set(visits.get() + 1);
        if visits.get() == 4 {
            Err("planned cancellation".into())
        } else {
            Ok(())
        }
    });
    assert!(matches!(result,Err(ref e) if e=="planned cancellation"));
    assert_eq!(visits.get(), 4);
    assert!(figure.same_snapshot(&before));
    for (a, b) in figure.series.iter().zip(&before.series) {
        assert!(a.points.same_storage(&b.points));
    }
    let plan = Plan::new(&figure, &AtomicBool::new(false)).unwrap();
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.groups[0].range, 0..2);
}
#[test]
fn factor_candidates_are_bounded_and_require_exact_forward_bits() {
    let mut engine = crate::Engine::default();
    engine
        .execute("bar([1 3 7],[2 3;4 5;6 7],'GroupWidth',.5,'BarWidth',.25);")
        .unwrap();
    let figure = engine.figure.unwrap();
    let original = figure.clone();
    let visits = Cell::new(0usize);
    let plan = Plan::new_checked(&figure, &|| {
        visits.set(visits.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.groups[0].range, 0..2);
    assert_ne!(plan.groups[0].bar_width.to_bits(), 1f64.to_bits());
    assert!(
        visits.get() > 10,
        "must exercise recovered factors, not just the legacy path"
    );
    // Cancel in the final candidate search, before a plan can be published.
    let failure = visits.get() - 2;
    visits.set(0);
    let result = Plan::new_checked(&figure, &|| {
        visits.set(visits.get() + 1);
        if visits.get() == failure {
            Err("factor cancellation".into())
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(ref error) if error == "factor cancellation"));
    assert_eq!(visits.get(), failure);
    assert!(figure.same_snapshot(&original));
    assert_eq!(
        Plan::new(&figure, &AtomicBool::new(false)).unwrap().groups[0].range,
        0..2
    );

    let mut incompatible = figure.clone();
    incompatible.series[1].bar_offset = incompatible.series[1].bar_offset.next_up();
    // Equal spacings require exactly opposite offsets; one ULP is not tolerated.
    assert!(
        Plan::new(&incompatible, &AtomicBool::new(false))
            .unwrap()
            .groups
            .is_empty()
    );
    assert!(figure.same_snapshot(&original));

    let mut candidates = Candidates::new();
    for seed in [0., f64::from_bits(1), 0.25, 0.5, 1., f64::INFINITY] {
        candidates.around(seed);
    }
    assert!(candidates.len <= 30);
    assert!(
        candidates
            .iter()
            .all(|value| value.is_finite() && value > 0. && value <= 1.)
    );
    assert!(candidates.iter().any(|value| value.to_bits() == 1));
    assert!(!candidates.iter().any(|value| value == 0.));
}

#[test]
fn subnormal_single_bar_width_is_exact_but_nonzero_offset_is_not_invented() {
    let mut engine = crate::Engine::default();
    engine.execute("bar([0 1],[2 3]);").unwrap();
    let mut figure = engine.figure.unwrap();
    figure.series[0].bar_width = f64::from_bits(1);
    let before = figure.clone();
    let plan = Plan::new(&figure, &AtomicBool::new(false)).unwrap();
    assert_eq!(plan.groups.len(), 1);
    let group = &plan.groups[0];
    let spacing = [Some(1.); crate::plot::MAX_SERIES];
    assert!(matches_factors(
        &figure,
        &spacing,
        group.range.clone(),
        group.group_width,
        group.bar_width
    ));
    assert!(figure.same_snapshot(&before));
    figure.series[0].bar_offset = f64::from_bits(1);
    assert!(
        Plan::new(&figure, &AtomicBool::new(false))
            .unwrap()
            .groups
            .is_empty()
    );
    figure.series[0].bar_offset = 0.;
    figure.series[0].bar_width = 2.;
    assert!(
        Plan::new(&figure, &AtomicBool::new(false))
            .unwrap()
            .groups
            .is_empty()
    );
}
