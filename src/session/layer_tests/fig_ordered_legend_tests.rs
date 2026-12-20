//! Ordered legend FIG tests that open through the engine (from src/files/fig_ordered_legend_tests.rs).
use crate::files::fig_mat::{self as mat, Value};
use crate::files::matlab_fig::ordered_legend_tests::{REORDERED, SUBSET, assert_members};
use crate::files::matlab_fig::{children, field, object};
use std::path::Path;
use std::sync::atomic::Ordering;

fn selected_offset(expanded: &mat::Expanded) -> usize {
    let root = expanded.hierarchy().unwrap();
    let all = children(object(&root).unwrap()).unwrap();
    let legend = all
        .iter()
        .find(|n| n["type"].text() == Some("scribe.legend"))
        .unwrap();
    let props = object(field(legend, "properties").unwrap()).unwrap();
    let app = object(field(props, "ApplicationData").unwrap()).unwrap();
    let Value::Number { bytes, kind: 9, .. } = &app["PlotChildren"] else {
        panic!("double handles")
    };
    bytes.as_ptr() as usize - expanded.bytes.as_ptr() as usize
}

fn bad_selected(value: f64) -> Vec<u8> {
    let mut expanded = mat::expand(REORDERED).unwrap();
    let offset = selected_offset(&expanded);
    expanded.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    let mut result = REORDERED[..128].to_vec();
    result.extend(expanded.bytes);
    result
}

#[test]
fn public_disk_open_native_reopen_and_rejected_fig_write_preserve_membership() {
    let directory = tempfile::tempdir().unwrap();
    for (bytes, indices) in [(REORDERED, &[1, 0][..]), (SUBSET, &[1][..])] {
        let source = directory.path().join("derived.fig");
        let native = directory.path().join("native.mfig");
        std::fs::write(&source, bytes).unwrap();
        let quote = |p: &Path| p.to_string_lossy().replace('\\', "/").replace('\'', "''");
        let mut engine = crate::Engine::default();
        engine
            .execute(&format!("openfig('{}');", quote(&source)))
            .unwrap();
        let original = engine.figure.as_ref().unwrap().clone();
        assert_members(&original, indices);
        assert_eq!(engine.take_figure_file_events().len(), 1);
        engine
            .execute(&format!("savefig('{}');", quote(&native)))
            .unwrap();
        assert!(
            crate::plot::SnapshotStamp::new(&original).matches(engine.figure.as_ref().unwrap())
        );
        let reopened = crate::files::load_figure(&native).unwrap();
        assert_members(&reopened, indices);
        assert_eq!(reopened.legend, original.legend);
        assert_eq!(reopened.svg(), original.svg());
        let mut second = crate::Engine::default();
        second
            .execute(&format!("openfig('{}');", quote(&native)))
            .unwrap();
        assert_members(second.figure.as_ref().unwrap(), indices);
        // Public FIG writing remains rejected and preserves the source file.
        assert!(
            engine
                .execute(&format!("savefig('{}');", quote(&source)))
                .is_err()
        );
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        assert!(
            crate::plot::SnapshotStamp::new(&original).matches(engine.figure.as_ref().unwrap())
        );
    }
}

#[test]
fn bad_membership_and_cancelled_open_never_publish_and_retry_works() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("derived.fig");
    let mut engine = crate::Engine::default();
    engine.execute("plot([1 2],[4 5]);").unwrap();
    let before = engine.figure.as_ref().unwrap().clone();
    let ids = engine.figure_ids();
    let quote = source
        .to_string_lossy()
        .replace('\\', "/")
        .replace('\'', "''");
    let command = format!("openfig('{quote}');");
    for value in [
        18.0001220703125,
        999.,
        0.0001220703125,
        f64::NAN,
        f64::INFINITY,
    ] {
        // Original selection is second,first; replacing second with first duplicates it.
        std::fs::write(&source, bad_selected(value)).unwrap();
        assert!(engine.execute(&command).is_err());
        assert_eq!(engine.figure_ids(), ids);
        assert!(crate::plot::SnapshotStamp::new(&before).matches(engine.figure.as_ref().unwrap()));
        assert!(engine.take_figure_file_events().is_empty());
    }
    std::fs::write(&source, REORDERED).unwrap();
    engine.cancellation().store(true, Ordering::Relaxed);
    assert!(engine.execute(&command).is_err());
    assert_eq!(engine.figure_ids(), ids);
    assert!(crate::plot::SnapshotStamp::new(&before).matches(engine.figure.as_ref().unwrap()));
    engine.cancellation().store(false, Ordering::Relaxed);
    engine.execute(&command).unwrap();
    assert_members(engine.figure.as_ref().unwrap(), &[1, 0]);
    assert_eq!(std::fs::read(&source).unwrap(), REORDERED);
}
