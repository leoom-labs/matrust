#[cfg(test)]
use super::*;
#[cfg(test)]
use crate::plot::coordinates::VerifiedPatchInputs;
#[cfg(test)]
use crate::{Array, CellArray};
#[cfg(test)]
use std::sync::atomic::Ordering;

pub fn bits(a: &[f64], b: &[f64]) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(b) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

#[test]
fn ordered_scalar_sides_and_dense_fallback_keep_original_bits() {
    let source =
        Matrix::from_column_slice(4, 1, &[-0.0, f64::from_bits(1), 1.0e16, f64::INFINITY]).unwrap();
    let right = source
        .coordinate_add(&Matrix::scalar(-1.0e16))
        .unwrap()
        .coordinate_subtract(&Matrix::scalar(1.0))
        .unwrap();
    for (i, value) in source.data().iter().enumerate() {
        assert_eq!(
            right.data()[i].to_bits(),
            ((value + -1.0e16) - 1.0).to_bits()
        );
    }
    assert!(right.has_coordinate_proof());
    let third = right.coordinate_add(&Matrix::scalar(3.0)).unwrap();
    assert!(!third.has_coordinate_proof());
    let lhs = Matrix::scalar(-0.0).coordinate_subtract(&source).unwrap();
    bits(
        lhs.data(),
        &source.data().iter().map(|v| -0.0 - v).collect::<Vec<_>>(),
    );
    let product = Matrix::scalar(-1.0).mul(&source).unwrap();
    bits(
        product.data(),
        &source.data().iter().map(|v| -1.0 * v).collect::<Vec<_>>(),
    );
    assert!(product.has_coordinate_proof());
    assert!(!right.map(f64::sin).has_coordinate_proof());
    assert!(
        !right
            .zip(&source, |a, b| a / b)
            .unwrap()
            .has_coordinate_proof()
    );
    assert!(!right.with_value(0, 0, 7.0).unwrap().has_coordinate_proof());
    let four = (0..4)
        .map(|i| Matrix::from_column_vec(4, 1, vec![i as f64; 4]).unwrap())
        .collect();
    assert!(
        !Matrix::concatenate(vec![four])
            .unwrap()
            .has_coordinate_proof()
    );
}

#[test]
fn hidden_capacity_is_charged_without_retaining_intermediate_matrices() {
    let mut values = Vec::with_capacity(1024);
    values.extend([1.0, 2.0, 3.0, 4.0]);
    let source = Matrix::from_column_vec(4, 1, values).unwrap();
    let weak_source = Arc::downgrade(&source.storage);
    let first = source.coordinate_add(&Matrix::scalar(1.0)).unwrap();
    let weak_first = Arc::downgrade(&first.storage);
    let second = first.coordinate_multiply(&Matrix::scalar(2.0)).unwrap();
    drop(first);
    assert!(weak_first.upgrade().is_none());
    assert!(second.retained_bytes() >= 1024 * 8 + 4 * 8);
    drop(source);
    assert!(weak_source.upgrade().is_some());
    let pointer = second.data().as_ptr();
    let eager = second.without_coordinate_proof();
    assert!(weak_source.upgrade().is_none());
    assert_eq!(eager.data().as_ptr(), pointer);
    assert_eq!(eager.retained_bytes(), 4 * 8);
}

#[test]
fn cell_retention_cache_reshape_replace_and_cancel_are_atomic() {
    let stop = AtomicBool::new(false);
    // n copies of an 8 MiB source reach the container cap; n - 1 fit.
    let n = crate::containers::LIMIT / (8 * 1024 * 1024);
    let source = Matrix::from_column_vec(1024 * 1024, 1, vec![2.0; 1024 * 1024]).unwrap();
    let mut result = Matrix::scalar(2.0);
    result.inherit_coordinate_slice(&source, 0);
    let child = Arc::new(Array::Numeric(result));
    let repeated = child.clone();
    let mut children = vec![repeated; n - 1];
    children.push(Arc::new(Array::Numeric(Matrix::scalar(0.0))));
    let cell = CellArray::from_shared(1, n, children, &stop).unwrap();
    let reshaped = cell.reshape(8, n / 8, &stop).unwrap();
    assert!(cell.same_storage(&reshaped));
    assert_eq!(cell.retained_bytes(), reshaped.retained_bytes());
    let fallback = cell.replaced(n - 1, (*child).clone(), &stop).unwrap();
    assert_eq!(fallback.retained_bytes(), fallback.bytes());
    for i in 0..n {
        let value = fallback.get_linear(i).unwrap().as_numeric().unwrap();
        assert_eq!(value.get(0, 0), 2.0);
        assert!(Arc::ptr_eq(
            &value.storage,
            &child.as_numeric().unwrap().storage
        ));
    }
    let dense = Arc::new(Array::Numeric(source.clone()));
    assert!(CellArray::from_shared(1, n, vec![dense; n], &stop).is_err());
    assert!(cell.same_storage(&reshaped));
    assert_eq!(
        cell.get_linear(n - 1)
            .unwrap()
            .as_numeric()
            .unwrap()
            .get(0, 0),
        0.0
    );
    stop.store(true, Ordering::Relaxed);
    assert!(
        cell.replaced(0, Array::Numeric(Matrix::scalar(0.0)), &stop)
            .is_err()
    );
    stop.store(false, Ordering::Relaxed);
    let smaller = cell
        .replaced(0, Array::Numeric(Matrix::scalar(0.0)), &stop)
        .unwrap();
    assert!(smaller.retained_bytes() < cell.retained_bytes());
    assert!(Arc::ptr_eq(
        smaller.get_linear(1).unwrap(),
        cell.get_linear(1).unwrap()
    ));
}

#[test]
fn unique_mutation_drops_facts_only_on_success_and_cancel_restores_them() {
    let source = Matrix::from_column_slice(4, 1, &[1., 2., 3., 4.]).unwrap();
    let mut result = source.coordinate_add(&Matrix::scalar(2.)).unwrap();
    let original = result.data().to_vec();
    let mut checks = 0;
    let error = result
        .write_unique_regions(std::slice::from_ref(&(0..4)), &[9.0], || {
            checks += 1;
            if checks == 3 {
                Err("test stop".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert_eq!(error, "test stop");
    assert_eq!(checks, 3);
    bits(result.data(), &original);
    assert!(result.has_coordinate_proof());
    assert!(result.write_unique(&[(1, 11.0)]));
    assert!(!result.has_coordinate_proof());
    assert_eq!(result.get(1, 0), 11.0);
    bits(source.data(), &[1., 2., 3., 4.]);
}

#[test]
fn derived_nan_geometry_accepts_payload_variance_but_source_nan_and_zero_are_exact() {
    let stop = AtomicBool::new(false);
    let source = Matrix::from_column_slice(1, 1, &[f64::from_bits(0x7ff8_0000_0000_0042)]).unwrap();
    let lane = CoordinateLane::matrix_column(&source, 0).unwrap();
    let derived = lane.clone().then(ScalarStep::Multiply(0.0)).unwrap();
    let proof = PatchCoordinates::rectangles(
        [
            [Coordinate::Constant(0.), Coordinate::Lane(derived.clone())],
            [Coordinate::Constant(1.), Coordinate::Lane(derived)],
            [Coordinate::Constant(1.), Coordinate::Lane(lane.clone())],
            [Coordinate::Constant(0.), Coordinate::Lane(lane)],
        ],
        1,
        &stop,
    )
    .unwrap();
    let x = Matrix::from_column_slice(4, 1, &[0., 1., 1., 0.]).unwrap();
    let different = f64::from_bits(0xfff8_0000_0000_0099);
    let y = Matrix::from_column_slice(
        4,
        1,
        &[different, different, source.data()[0], source.data()[0]],
    )
    .unwrap();
    VerifiedPatchInputs::new(x.clone(), y.clone(), proof.clone(), 1_000_000, &stop).unwrap();
    assert!(
        VerifiedPatchInputs::new(
            x.clone(),
            y.with_value(2, 0, different).unwrap(),
            proof.clone(),
            1_000_000,
            &stop
        )
        .is_err()
    );
    assert!(
        VerifiedPatchInputs::new(
            x.with_value(0, 0, -0.0).unwrap(),
            y,
            proof,
            1_000_000,
            &stop
        )
        .is_err()
    );
    stop.store(true, Ordering::Relaxed);
    assert!(x.rectangle_coordinates(&x, &stop).is_err());
    stop.store(false, Ordering::Relaxed);
    assert!(x.rectangle_coordinates(&x, &stop).unwrap().is_none());
}

#[test]
#[cfg(target_pointer_width = "64")]
fn original_cell_logical_slot_layout_is_preserved_and_proof_allocation_is_charged() {
    // N-D arrays task: thin shape pointer adds at most eight bytes per storage type.
    assert_eq!(std::mem::size_of::<Matrix>(), 56);
    assert_eq!(std::mem::size_of::<CellArray>(), 48);
    assert_eq!(std::mem::size_of::<Array>(), 56);
    assert_eq!(crate::containers::SLOT, 64);
    let source = Matrix::from_column_slice(2, 1, &[1.0, 2.0]).unwrap();
    let output = source.coordinate_add(&Matrix::scalar(1.0)).unwrap();
    assert_eq!(
        output.retained_bytes(),
        32 + std::mem::size_of::<CoordinateProof>() + 2 * std::mem::size_of::<usize>()
    );
}
