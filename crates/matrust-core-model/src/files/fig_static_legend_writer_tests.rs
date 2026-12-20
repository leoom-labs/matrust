#[cfg(test)]
use super::*;
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
};

thread_local! { pub static CANCEL_BEFORE_PUBLISH: Cell<bool> = const { Cell::new(false) }; }
pub(super) fn before_publish(cancel: &AtomicBool) {
    if CANCEL_BEFORE_PUBLISH.with(|flag| flag.replace(false)) {
        cancel.store(true, Ordering::Relaxed);
    }
}

#[test]
fn literal_cell_encoder_retains_unicode_and_enforces_label_count_and_bytes() {
    let labels = vec!["λ_\\literal"; 64];
    let value = mat::legend_text_cells(&labels).unwrap();
    let bytes = mat::file(mat::structure("hgS_070000", vec![("labels", value)])).unwrap();
    let expanded = mat::expand(&bytes).unwrap();
    let hierarchy = expanded.hierarchy().unwrap();
    let Value::Cell(actual) = field(object(&hierarchy).unwrap(), "labels").unwrap() else {
        panic!("cell")
    };
    assert_eq!(
        actual.iter().map(|v| v.text().unwrap()).collect::<Vec<_>>(),
        labels
    );
    assert!(mat::legend_text_cells(&[]).is_err());
    assert!(mat::legend_text_cells(&vec!["label"; 65]).is_err());
    let long = "x".repeat(4097);
    assert!(mat::legend_text_cells(&[&long]).is_err());
}
