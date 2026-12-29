//! Specialized element-wise kernels: portable vector math with accurate fallbacks.
use super::{Matrix, PAR_ELEMENTS};
use rayon::prelude::*;
use wide::{CmpLe, f64x4};

const CHUNK: usize = 8192;

/// The scalar kernel of each real elementwise function (the vector paths
/// accept only inputs where they agree with it). Also used by slot loops so
/// a scalar result is bit-identical to the 1x1 matrix result.
pub mod kernel {
    use super::{ANGLE_LIMIT, EXP_LIMIT, f64x4, vector_group};

    pub fn sin(x: f64) -> f64 {
        libm::sin(x)
    }
    pub fn cos(x: f64) -> f64 {
        libm::cos(x)
    }
    pub fn tan(x: f64) -> f64 {
        libm::tan(x)
    }
    pub fn exp(x: f64) -> f64 {
        libm::exp(x)
    }
    pub fn log(x: f64) -> f64 {
        libm::log(x)
    }
    pub fn sqrt(x: f64) -> f64 {
        x.sqrt()
    }
    pub fn abs(x: f64) -> f64 {
        x.abs()
    }
    pub fn floor(x: f64) -> f64 {
        x.floor()
    }
    pub fn ceil(x: f64) -> f64 {
        x.ceil()
    }
    pub fn round(x: f64) -> f64 {
        x.round()
    }

    // Chunks start at a multiple of four in a large matrix. Even when the
    // last chunk is shorter than 32, its complete groups still use SIMD.
    fn transform(
        data: &mut [f64],
        scalar: impl Fn(f64) -> f64 + Copy,
        vector: impl Fn(f64x4) -> f64x4 + Copy,
        limit: f64,
    ) {
        let (groups, tail) = data.as_chunks_mut::<4>();
        for group in groups {
            *group = vector_group(*group, scalar, vector, limit);
        }
        for x in tail {
            *x = scalar(*x);
        }
    }

    pub fn sin_chunk(data: &mut [f64]) {
        transform(data, sin, f64x4::sin, ANGLE_LIMIT);
    }
    pub fn cos_chunk(data: &mut [f64]) {
        transform(data, cos, f64x4::cos, ANGLE_LIMIT);
    }
    pub fn exp_chunk(data: &mut [f64]) {
        transform(data, exp, f64x4::exp, EXP_LIMIT);
    }
}

const ANGLE_LIMIT: f64 = 8192.;
// wide's exp clamps outside its approximation range. The narrower guard
// ensures overflow, underflow and subnormal outputs use full scalar libm.
const EXP_LIMIT: f64 = 700.;

#[inline]
fn vector_group(
    group: [f64; 4],
    scalar: impl Fn(f64) -> f64,
    vector: impl Fn(f64x4) -> f64x4,
    limit: f64,
) -> [f64; 4] {
    let x = f64x4::from(group);
    if x.abs().cmp_le(f64x4::splat(limit)).all() {
        vector(x).to_array()
    } else {
        group.map(scalar)
    }
}

impl Matrix {
    pub fn sin(&self) -> Self {
        self.vector_map(kernel::sin, f64x4::sin, ANGLE_LIMIT)
    }
    pub fn cos(&self) -> Self {
        self.vector_map(kernel::cos, f64x4::cos, ANGLE_LIMIT)
    }
    pub fn tan(&self) -> Self {
        self.vector_map(kernel::tan, vector_tan, ANGLE_LIMIT)
    }
    pub fn exp(&self) -> Self {
        self.vector_map(kernel::exp, f64x4::exp, EXP_LIMIT)
    }
    pub fn ln(&self) -> Self {
        // wide 0.7's logarithm loses precision on ordinary finite inputs.
        // Keep the proven scalar kernel, specialized at compile time.
        self.chunk_map(kernel::log, PAR_ELEMENTS)
    }
    pub fn sqrt(&self) -> Self {
        self.chunk_map(kernel::sqrt, PAR_ELEMENTS)
    }
    pub fn abs(&self) -> Self {
        // This memory-bound operation needs more data to amortize scheduling.
        self.chunk_map(kernel::abs, PAR_ELEMENTS * 4)
    }
    pub fn floor(&self) -> Self {
        self.chunk_map(kernel::floor, PAR_ELEMENTS)
    }
    pub fn ceil(&self) -> Self {
        self.chunk_map(kernel::ceil, PAR_ELEMENTS)
    }
    pub fn round(&self) -> Self {
        self.chunk_map(kernel::round, PAR_ELEMENTS)
    }

    pub(super) fn chunk_map(
        &self,
        scalar: impl Fn(f64) -> f64 + Send + Sync,
        parallel_at: usize,
    ) -> Self {
        let output = if self.len() >= parallel_at && rayon::current_num_threads() > 1 {
            self.data()
                .par_iter()
                .with_min_len(CHUNK)
                .map(|&x| scalar(x))
                .collect()
        } else {
            // Exact-size collection initializes each output once, without a zeroing pass.
            self.data().iter().map(|&x| scalar(x)).collect()
        };
        Self::from_column_vec(self.rows(), self.cols(), output).expect("validated input shape")
    }

    fn vector_map<S, V>(&self, scalar: S, vector: V, limit: f64) -> Self
    where
        S: Fn(f64) -> f64 + Copy + Send + Sync,
        V: Fn(f64x4) -> f64x4 + Copy + Send + Sync,
    {
        if self.len() < 32 {
            return self.map(scalar);
        }
        // Keep four-lane groups intact across worker splits. One exceptional
        // lane sends the entire group to libm, as does the final partial group.
        let (groups, tail) = self.data().as_chunks::<4>();
        let apply = |&group: &[f64; 4]| vector_group(group, scalar, vector, limit);
        // Reserve room for the scalar tail before flattening in place.
        let mut output = Vec::with_capacity(self.len().div_ceil(4));
        if self.len() >= PAR_ELEMENTS && rayon::current_num_threads() > 1 {
            groups
                .par_iter()
                .with_min_len(CHUNK / 4)
                .map(apply)
                .collect_into_vec(&mut output);
        } else {
            output.extend(groups.iter().map(apply));
        }
        let mut output = output.into_flattened();
        output.extend(tail.iter().copied().map(scalar));
        Self::from_column_vec(self.rows(), self.cols(), output).expect("validated input shape")
    }
}

fn vector_tan(input: f64x4) -> f64x4 {
    let mut output = input.tan().to_array();
    for (y, x) in output.iter_mut().zip(input.to_array()) {
        // Range-reduction error is magnified near tangent's zeros and poles.
        // Use full scalar reduction in those ill-conditioned neighborhoods.
        if x.abs() > 1. && (y.abs() < 1e-8 || y.abs() > 1e8) {
            *y = libm::tan(x);
        }
    }
    f64x4::from(output)
}
