//! MAT v7.3 test that loads through the engine (from src/files/mat_v73.rs).
use crate::Complex64;
use crate::files::mat_catalog::v73::tests::{
    Layout, SingleProbe, assert_single, distinct, wire_dataset, wire_file,
};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn corpus_single_read_tiles_cancel_after_one_tile_publishes_nothing_and_retry_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    // Binary64 values that single precision cannot hold: the double control.
    let double = [(0.1_f64, 1. + 2f64.powi(-40)), (-1. / 3., f64::MAX)];
    let values = distinct(14);
    let cases: [(Layout, &[usize]); 2] = [
        (Layout::Contiguous, &[4, 3, 4, 3]),
        (Layout::Deflated(&[2, 3]), &[3, 3, 3, 3, 1, 1]),
    ];
    for (case, (layout, predicted)) in cases.into_iter().enumerate() {
        let path = dir.path().join(format!("cancel{case}.mat"));
        wire_file(&path, |file| {
            wire_dataset(
                file,
                "A",
                "double",
                &[2, 1],
                Layout::Contiguous,
                false,
                &double,
            );
            wire_dataset(file, "Z", "single", &[2, 7], layout, true, &values);
        });
        let catalog = crate::files::inspect_workspace(&path, &cancel).unwrap();
        let selected = BTreeSet::from(["A".to_owned(), "Z".to_owned()]);
        let probe = SingleProbe::bound(Some(4));
        probe.cancel_after(1);
        // A is complete and Z has one tile when the request arrives: the
        // call fails as a whole and returns neither variable.
        let error = crate::files::load_selected_arrays(&catalog, &selected, &cancel).unwrap_err();
        assert!(error.to_lowercase().contains("cancel"), "{error}");
        assert!(cancel.load(Ordering::Relaxed));
        assert_eq!(probe.transfers(), predicted[..1], "case {case}");
        cancel.store(false, Ordering::Relaxed);
        probe.cancel_after(0);
        let retry = crate::files::load_selected_arrays(&catalog, &selected, &cancel).unwrap();
        assert_eq!(probe.transfers(), predicted, "case {case}");
        assert_single(&retry["Z"], &[7, 2], &values);
        // The double path is untouched: no single transfers, full precision.
        let a = retry["A"].as_complex().unwrap();
        assert!(!a.is_single());
        assert_eq!(retry["A"].class(), "double");
        assert_eq!(
            a.data(),
            &[
                Complex64::new(double[0].0, double[0].1),
                Complex64::new(double[1].0, double[1].1)
            ]
        );
        // The script command publishes every selected variable or none.
        let script = format!("load('cancel{case}.mat')");
        let mut engine = crate::Engine::default();
        engine.set_file_directory(dir.path()).unwrap();
        probe.cancel_after(1);
        let error = engine.execute(&script).unwrap_err();
        assert!(error.to_lowercase().contains("cancel"), "{error}");
        assert_eq!(probe.transfers(), predicted[..1], "case {case}");
        assert!(engine.array("A").is_none() && engine.array("Z").is_none());
        engine.cancellation().store(false, Ordering::Relaxed);
        probe.cancel_after(0);
        engine.execute(&script).unwrap();
        assert_eq!(probe.transfers(), predicted, "case {case}");
        assert_single(&engine.array("Z").unwrap(), &[7, 2], &values);
        assert_eq!(engine.array("A").unwrap().class(), "double");
    }
}
