//! Moments, ellipsoid axes, Euler angles and marching-cubes surface area.
use super::super::image_basic as basic;
use super::Engine;
use crate::Result;
use nalgebra::{Matrix3, SymmetricEigen};
use std::sync::OnceLock;

pub(super) fn mean(coords: &[[f64; 3]]) -> [f64; 3] {
    let mut s = [0.; 3];
    for c in coords {
        for k in 0..3 {
            s[k] += c[k];
        }
    }
    s.map(|x| x / coords.len() as f64)
}

/// Intensity-weighted [x y z] centroid.
pub(super) fn weighted(coords: &[[f64; 3]], values: &[f64]) -> [f64; 3] {
    let mut s = [0.; 3];
    let mut total = 0.;
    for (c, &w) in coords.iter().zip(values) {
        total += w;
        for k in 0..3 {
            s[k] += w * c[k];
        }
    }
    s.map(|x| x / total)
}

/// Eigen-decomposition of the normalized second central moments
/// (covariance with 1/N) of the voxel centres, values descending.
pub(super) struct Eigen {
    pub(super) values: [f64; 3],
    /// Column k is the unit eigenvector of values[k]; sign-normalized so the
    /// largest-magnitude component of each column is positive and the matrix
    /// is a proper rotation (det +1).
    vectors: Matrix3<f64>,
}

pub(super) fn eigen(coords: &[[f64; 3]], centroid: [f64; 3]) -> Eigen {
    let mut m = Matrix3::zeros();
    for c in coords {
        let d = [c[0] - centroid[0], c[1] - centroid[1], c[2] - centroid[2]];
        for i in 0..3 {
            for j in 0..3 {
                m[(i, j)] += d[i] * d[j];
            }
        }
    }
    m /= coords.len() as f64;
    let se = SymmetricEigen::new(m);
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| se.eigenvalues[b].total_cmp(&se.eigenvalues[a]));
    let values = order.map(|k| se.eigenvalues[k].max(0.));
    let mut vectors = Matrix3::zeros();
    for (dst, &src) in order.iter().enumerate() {
        let mut col = se.eigenvectors.column(src).into_owned();
        let norm = col.norm();
        if norm > 0. {
            col /= norm;
        }
        let mut big = 0;
        for i in 1..3 {
            if col[i].abs() > col[big].abs() {
                big = i;
            }
        }
        if col[big] < 0. {
            col = -col;
        }
        vectors.set_column(dst, &col);
    }
    if vectors.determinant() < 0. {
        let c = -vectors.column(2).into_owned();
        vectors.set_column(2, &c);
    }
    Eigen { values, vectors }
}

impl Eigen {
    /// Full axis lengths of the solid ellipsoid with the same second
    /// moments: a semi-axis a has variance a^2/5, so length = 2*sqrt(5*lambda).
    pub(super) fn lengths(&self) -> [f64; 3] {
        self.values.map(|l| 2. * (5. * l).sqrt())
    }

    pub(super) fn vectors_column_major(&self) -> [f64; 9] {
        let mut out = [0.; 9];
        out.copy_from_slice(self.vectors.as_slice());
        out
    }

    /// [phi theta psi] in degrees with R = Rz(phi) * Ry(theta) * Rx(psi)
    /// (Slabaugh, "Computing Euler angles from a rotation matrix").
    pub(super) fn orientation(&self) -> [f64; 3] {
        let r = &self.vectors;
        let (phi, theta, psi);
        if (r[(2, 0)].abs() - 1.).abs() > 1e-12 {
            theta = -r[(2, 0)].asin();
            let ct = theta.cos();
            psi = (r[(2, 1)] / ct).atan2(r[(2, 2)] / ct);
            phi = (r[(1, 0)] / ct).atan2(r[(0, 0)] / ct);
        } else {
            phi = 0.;
            if r[(2, 0)] < 0. {
                theta = std::f64::consts::FRAC_PI_2;
                psi = r[(0, 1)].atan2(r[(0, 2)]);
            } else {
                theta = -std::f64::consts::FRAC_PI_2;
                psi = (-r[(0, 1)]).atan2(-r[(0, 2)]);
            }
        }
        [phi.to_degrees(), theta.to_degrees(), psi.to_degrees()]
    }
}

// Lattice corner offsets [row, col, page] and cube edges, in the numbering
// of the classic marching-cubes table.
const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [1, 1, 0],
    [0, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [1, 1, 1],
    [0, 1, 1],
];
const EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [1, 2],
    [2, 3],
    [3, 0],
    [4, 5],
    [5, 6],
    [6, 7],
    [7, 4],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

/// Triangle area of each of the 256 cube cases at isolevel 0.5 of a binary
/// volume (every crossing at an edge midpoint).
fn case_areas() -> &'static [f64; 256] {
    static AREAS: OnceLock<[f64; 256]> = OnceLock::new();
    AREAS.get_or_init(|| {
        let mid = EDGES.map(|[a, b]| {
            let (p, q) = (CORNERS[a], CORNERS[b]);
            [0, 1, 2].map(|k| (p[k] + q[k]) as f64 / 2.)
        });
        let mut out = [0.; 256];
        for (case, tris) in crate::engine::volume::iso_table::TRIANGLES
            .iter()
            .enumerate()
        {
            for t in tris.iter() {
                let (a, b, c) = (mid[t[0]], mid[t[1]], mid[t[2]]);
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let x = [
                    u[1] * v[2] - u[2] * v[1],
                    u[2] * v[0] - u[0] * v[2],
                    u[0] * v[1] - u[1] * v[0],
                ];
                out[case] += 0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            }
        }
        out
    })
}

/// Area of the isosurface at level 0.5 of the region mask (box of `size`,
/// padded by one background voxel on every side), by classic marching cubes.
pub(super) fn surface_area(e: &Engine, size: [usize; 3], mask: &[bool]) -> Result<f64> {
    let areas = case_areas();
    let [h, w, d] = size;
    let at = |r: usize, c: usize, p: usize| -> bool {
        // Padded lattice coordinates: 0 and size+1 are background.
        if r == 0 || c == 0 || p == 0 || r > h || c > w || p > d {
            return false;
        }
        mask[(r - 1) + h * ((c - 1) + w * (p - 1))]
    };
    let mut total = 0.;
    let mut visits = 0usize;
    for p in 0..=d {
        for c in 0..=w {
            visits += h + 1;
            basic::poll_column(e, visits / (h + 1), h + 1)?;
            for r in 0..=h {
                let mut case = 0usize;
                for (i, o) in CORNERS.iter().enumerate() {
                    if at(r + o[0], c + o[1], p + o[2]) {
                        case |= 1 << i;
                    }
                }
                total += areas[case];
            }
        }
    }
    Ok(total)
}
