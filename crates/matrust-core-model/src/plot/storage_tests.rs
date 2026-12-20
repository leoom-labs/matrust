//! End-to-end public reconstruction tests for the resource-equivalent banks.
use super::*;
use crate::{Matrix, plot::Series};

#[test]
fn single_face_transpose_retains_four_lanes_and_dense_bits_at_tiny_width() {
    let stop = AtomicBool::new(false);
    for (center, width) in [(0., f64::from_bits(1)), (1.0e16, 0.25)] {
        let x = Matrix::scalar(center);
        let y = Matrix::scalar(-0.);
        let left = x.coordinate_subtract(&Matrix::scalar(width)).unwrap();
        let right = x.coordinate_add(&Matrix::scalar(width)).unwrap();
        let zero = y.coordinate_multiply(&Matrix::scalar(0.)).unwrap();
        let corners_x = Matrix::concatenate(vec![vec![left.clone(), right.clone(), right, left]])
            .unwrap()
            .transpose();
        let corners_y = Matrix::concatenate(vec![vec![zero.clone(), zero, y.clone(), y]])
            .unwrap()
            .transpose();
        let series = Series::patch_from_matrices(&corners_x, &corners_y, [1, 2, 3], &stop).unwrap();
        assert!(series.points.patch().is_some());
        assert_eq!(series.patch_face_count(), 1);
        for (i, point) in series.points.iter().enumerate() {
            assert_eq!(
                point.map(f64::to_bits),
                [corners_x.data()[i].to_bits(), corners_y.data()[i].to_bits()]
            );
        }
        let twice_x = corners_x.transpose().transpose();
        let twice_y = corners_y.transpose().transpose();
        assert!(
            Series::patch_from_matrices(&twice_x, &twice_y, [1, 2, 3], &stop)
                .unwrap()
                .points
                .patch()
                .is_some()
        );
    }
}
