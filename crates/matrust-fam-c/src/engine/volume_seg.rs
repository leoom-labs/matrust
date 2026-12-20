//! 3-D volume segmentation: `imsegkmeans3` and `superpixels3`.
//!
//! Clean-room implementations from public MathWorks function contracts:
//! - `imsegkmeans3`: k-means++ clustering of 3-D grayscale or 4-D multichannel
//!   volumes, reusing `stats_models::image_segment_kmeans` (same engine RNG
//!   stream, k-means++ seeding, Lloyd updates, empty-cluster singleton repair,
//!   and convergence threshold as 2-D `imsegkmeans`).
//! - `superpixels3`: 3-D SLIC / SLICO supervoxel over-segmentation (Achanta et
//!   al., IEEE PAMI 34(11), 2012, extended to 3-D): seeds on a regular 3-D grid
//!   of step S = (numel / N)^(1/3), perturbed to lowest 3x3x3 gradient voxel;
//!   each centre searches a 2S x 2S x 2S window with D = dc^2 / m^2 + ds^2 / S^2;
//!   6-connected component enforcement merges fragments smaller than half
//!   of the mean supervoxel volume into the adjacent piece of nearest mean
//!   intensity, numbered 1..NumLabels in column-major scan order.
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};

const BYTES_PER_VOXEL: usize = 128;

pub fn handles(name: &str) -> bool {
    matches!(name, "imsegkmeans3" | "superpixels3")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 2 {
        return Err(format!("{name}: too many output arguments"));
    }
    if a.len() < 2 {
        return Err(format!("{name}: not enough input arguments"));
    }
    let result = match name {
        "imsegkmeans3" => imsegkmeans3(e, a, out),
        "superpixels3" => superpixels3(e, a),
        _ => Err("unknown volume segmentation function".into()),
    };
    let mut result = result.map_err(|s| format!("{name}: {s}"))?;
    result.truncate(count.max(1));
    Ok(result)
}

fn max_samples(e: &Engine) -> usize {
    super::limits::memory_bytes(&e.limits) / BYTES_PER_VOXEL
}

fn poll(e: &Engine, step: usize) -> Result<()> {
    if step.is_multiple_of(4096) {
        e.check_cancel()?;
    }
    Ok(())
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.to_string()),
        Value::Container(Array::Character(c)) if c.rows() <= 1 => {
            Some(String::from_utf16_lossy(c.units()))
        }
        _ => None,
    }
}

fn scalar_f64(v: &Value, what: &str) -> Result<f64> {
    match v {
        Value::Matrix(m) if m.len() == 1 => Ok(m.data()[0]),
        Value::Logical(l) if l.len() == 1 => Ok(f64::from(l.data()[0])),
        Value::Container(Array::Typed(t)) if t.len() == 1 => {
            let vals = t.to_f64_vec_within(1)?;
            Ok(vals[0])
        }
        _ => Err(format!("{what} must be a real numeric scalar")),
    }
}

fn positive_int(v: &Value, what: &str, limit: usize) -> Result<usize> {
    let x = scalar_f64(v, what)?;
    if !x.is_finite() || x < 1. || x.fract() != 0. || x > limit as f64 {
        return Err(format!(
            "{what} must be a positive integer within the workspace limit"
        ));
    }
    Ok(x as usize)
}

fn logical_scalar(v: &Value, what: &str) -> Result<bool> {
    match scalar_f64(v, what)? {
        0. => Ok(false),
        1. => Ok(true),
        _ => Err(format!("{what} must be a logical scalar (true or false)")),
    }
}

fn class_range(class: Option<NumericClass>) -> (f64, f64) {
    match class {
        None | Some(NumericClass::Single) => (0.0, 1.0),
        Some(NumericClass::Uint8) => (0.0, 255.0),
        Some(NumericClass::Uint16) => (0.0, 65535.0),
        Some(NumericClass::Uint32) => (0.0, u32::MAX as f64),
        Some(NumericClass::Uint64) => (0.0, u64::MAX as f64),
        Some(NumericClass::Int8) => (-128.0, 255.0),
        Some(NumericClass::Int16) => (-32768.0, 65535.0),
        Some(NumericClass::Int32) => (i32::MIN as f64, u32::MAX as f64),
        Some(NumericClass::Int64) => (i64::MIN as f64, u64::MAX as f64),
    }
}

fn imsegkmeans3(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let max = max_samples(e);
    let (dims, class, mut data) = match &a[0] {
        Value::Container(Array::Typed(t)) => {
            let class = t.class();
            if !matches!(
                class,
                NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Int8
                    | NumericClass::Int16
                    | NumericClass::Single
            ) {
                return Err(
                    "V must be single, uint8, uint16, int8 or int16 (convert double with im2single)"
                        .into(),
                );
            }
            let dims = t.dims().to_vec();
            if dims.len() < 3 || dims.len() > 4 {
                return Err("V must be a 3-D grayscale or 4-D multichannel volume".into());
            }
            if dims.contains(&0) {
                return Err("V must not be empty".into());
            }
            let total = dims
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or("volume dimensions overflow")?;
            if total > max {
                return Err(format!(
                    "volume exceeds the segmentation workspace limit ({max} samples)"
                ));
            }
            (dims, class, t.to_f64_vec_within(max)?)
        }
        Value::Matrix(_) | Value::Logical(_) => {
            return Err(
                "V must be single, uint8, uint16, int8 or int16 (convert double with im2single)"
                    .into(),
            );
        }
        _ => return Err("V must be a real, full numeric 3-D or 4-D volume".into()),
    };
    if data.iter().any(|x| !x.is_finite()) {
        return Err("V must contain finite values".into());
    }

    let (rows, cols, depth) = (dims[0], dims[1], dims[2]);
    let channels = dims.get(3).copied().unwrap_or(1);
    let n = rows * cols * depth;
    let k = positive_int(&a[1], "k", max)?;
    if k > n {
        return Err("k must not exceed the number of voxels".into());
    }

    let rest = &a[2..];
    if !rest.len().is_multiple_of(2) {
        return Err("name-value arguments must come in pairs".into());
    }
    let mut attempts = 3usize;
    let mut iterations = 100usize;
    let mut threshold = 1e-4_f64;
    let mut normalize = true;
    for pair in rest.chunks(2) {
        let Some(key) = text_of(&pair[0]) else {
            return Err("option names must be text".into());
        };
        match key.to_ascii_lowercase().as_str() {
            "numattempts" => attempts = positive_int(&pair[1], "NumAttempts", 1_000_000)?,
            "maxiterations" => iterations = positive_int(&pair[1], "MaxIterations", 1_000_000)?,
            "threshold" => {
                threshold = scalar_f64(&pair[1], "Threshold")?;
                if !threshold.is_finite() || threshold <= 0. {
                    return Err("Threshold must be positive and finite".into());
                }
            }
            "normalizeinput" => normalize = logical_scalar(&pair[1], "NormalizeInput")?,
            _ => return Err(format!("unknown option '{key}'")),
        }
    }

    let mut means = vec![0.0; channels];
    let mut scales = vec![1.0; channels];
    if normalize {
        for ch in 0..channels {
            e.check_cancel()?;
            let slice = &mut data[ch * n..(ch + 1) * n];
            let mean = slice.iter().sum::<f64>() / n as f64;
            let sd = (slice.iter().map(|x| (x - mean).powi(2)).sum::<f64>()
                / n.saturating_sub(1).max(1) as f64)
                .sqrt();
            means[ch] = mean;
            scales[ch] = if sd > 0. { sd } else { 1. };
            for x in slice {
                *x = (*x - mean) / scales[ch];
            }
        }
    }

    let args = [
        Value::Matrix(Matrix::from_column_vec(n, channels, data)?),
        Value::Matrix(Matrix::scalar(k as f64)),
        Value::Text("Replicates".into()),
        Value::Matrix(Matrix::scalar(attempts as f64)),
        Value::Text("MaxIter".into()),
        Value::Matrix(Matrix::scalar(iterations as f64)),
    ];
    let mut result = super::stats_models::image_segment_kmeans(e, &args, threshold, out)?;
    let center_val = result.remove(1);
    let label_val = result.remove(0);
    let mut centers = center_val.matrix(&e.cancel)?.data().to_vec();
    let labels = label_val.matrix(&e.cancel)?.data().to_vec();

    for ch in 0..channels {
        for j in 0..k {
            centers[j + ch * k] = centers[j + ch * k] * scales[ch] + means[ch];
        }
    }

    let label_class = if k <= 255 {
        NumericClass::Uint8
    } else if k <= 65535 {
        NumericClass::Uint16
    } else {
        NumericClass::Uint32
    };
    let l_typed = TypedArray::from_reals(label_class, rows, cols * depth, labels.into_iter())?
        .with_dims(&[rows, cols, depth])?;
    let c_typed = TypedArray::from_reals(class, k, channels, centers.into_iter())?;
    Ok(vec![
        Value::Container(Array::Typed(l_typed)),
        Value::Container(Array::Typed(c_typed)),
    ])
}

struct SlicOpts {
    compactness: f64,
    slic0: bool,
    iterations: usize,
}

#[derive(Clone, Copy)]
struct VolGrid {
    rows: usize,
    cols: usize,
    depth: usize,
}

struct Centre3 {
    val: f64,
    y: f64,
    x: f64,
    z: f64,
}

fn superpixels3(e: &Engine, a: &[Value]) -> Result<Vec<Value>> {
    let max = max_samples(e);
    let (dims, class, raw) = match &a[0] {
        Value::Matrix(m) => {
            let dims = m.dims().to_vec();
            if dims.len() != 3 {
                return Err("A must be a 3-D grayscale volume".into());
            }
            if dims.contains(&0) {
                return Err("A must not be empty".into());
            }
            let total = dims
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or("volume dimensions overflow")?;
            if total > max {
                return Err(format!(
                    "volume exceeds the segmentation workspace limit ({max} samples)"
                ));
            }
            (dims, None, m.data().to_vec())
        }
        Value::Logical(l) => {
            let dims = l.dims().to_vec();
            if dims.len() != 3 {
                return Err("A must be a 3-D grayscale volume".into());
            }
            if dims.contains(&0) {
                return Err("A must not be empty".into());
            }
            let total = dims
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or("volume dimensions overflow")?;
            if total > max {
                return Err(format!(
                    "volume exceeds the segmentation workspace limit ({max} samples)"
                ));
            }
            (dims, None, l.data().iter().map(|&b| f64::from(b)).collect())
        }
        Value::Container(Array::Typed(t)) => {
            let dims = t.dims().to_vec();
            if dims.len() != 3 {
                return Err("A must be a 3-D grayscale volume".into());
            }
            if dims.contains(&0) {
                return Err("A must not be empty".into());
            }
            let total = dims
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or("volume dimensions overflow")?;
            if total > max {
                return Err(format!(
                    "volume exceeds the segmentation workspace limit ({max} samples)"
                ));
            }
            (dims, Some(t.class()), t.to_f64_vec_within(max)?)
        }
        _ => return Err("A must be a real numeric or logical 3-D volume".into()),
    };

    let (rows, cols, depth) = (dims[0], dims[1], dims[2]);
    let n = rows * cols * depth;
    let k = positive_int(&a[1], "N", max)?;
    if k > n {
        return Err(format!("N must not exceed the number of voxels ({n})"));
    }

    let rest = &a[2..];
    if !rest.len().is_multiple_of(2) {
        return Err("name-value arguments must come in pairs".into());
    }
    let mut compactness: Option<f64> = None;
    let mut slic0 = true;
    let mut iterations = 10usize;
    for pair in rest.chunks(2) {
        let Some(key) = text_of(&pair[0]) else {
            return Err("option names must be text".into());
        };
        match key.to_ascii_lowercase().as_str() {
            "compactness" => {
                let v = scalar_f64(&pair[1], "Compactness")?;
                if !(v.is_finite() && v > 0.) {
                    return Err("Compactness must be a positive finite scalar".into());
                }
                compactness = Some(v);
            }
            "method" => {
                slic0 = match text_of(&pair[1]).map(|s| s.to_ascii_lowercase()).as_deref() {
                    Some("slic0") => true,
                    Some("slic") => false,
                    _ => return Err("Method must be 'slic0' or 'slic'".into()),
                };
            }
            "numiterations" => {
                iterations = positive_int(&pair[1], "NumIterations", 1_000_000)?;
            }
            _ => return Err(format!("unknown option '{key}'")),
        }
    }
    let opts = SlicOpts {
        compactness: compactness.unwrap_or(if slic0 { 0.001 } else { 0.05 }),
        slic0,
        iterations,
    };

    // Normalize floating-point dynamic range to [0, 1] so Compactness is
    // independent of intensity units. Integer inputs retain class scaling.
    let (lo, width, scale) = if matches!(class, None | Some(NumericClass::Single)) {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (i, &v) in raw.iter().enumerate() {
            poll(e, i)?;
            if !v.is_finite() {
                return Err("A must not contain NaN or Inf".into());
            }
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let width = hi - lo;
        if width.is_infinite() {
            // Opposite finite extremes can overflow their difference.
            (lo * 0.5, hi * 0.5 - lo * 0.5, 0.5)
        } else {
            (lo, if width > 0. { width } else { 1. }, 1.)
        }
    } else {
        let (lo, width) = class_range(class);
        (lo, width, 1.)
    };
    let feat: Vec<f64> = raw.iter().map(|&v| (v * scale - lo) / width).collect();
    if feat.iter().any(|v| !v.is_finite()) {
        return Err("A must not contain NaN or Inf".into());
    }

    let grid = VolGrid { rows, cols, depth };
    let (label, seeds) = slic_3d(e, grid, &feat, k, &opts)?;
    // Match scikit-image slic's default min_size_factor=0.5 for 3-D fragments.
    let min_size = (n / seeds.max(1) / 2).max(1);
    let (l, count) = enforce_3d(e, grid, &feat, &label, min_size)?;

    let out_l = Matrix::from_column_vec(rows, cols * depth, l)?.with_dims(&[rows, cols, depth])?;
    Ok(vec![
        Value::Matrix(out_l),
        Value::Matrix(Matrix::scalar(count as f64)),
    ])
}

fn seed_grid(rows: usize, cols: usize, depth: usize, k: usize) -> (usize, usize, usize) {
    let dims = [rows, cols, depth];
    let mut counts = [0usize; 3];
    // Fix axes shorter than the current step S to 1 seed so thin volumes
    // redistribute the remaining seeds across the thicker axes.
    loop {
        let mut prod = 1.0_f64;
        let mut free = 0u32;
        for i in 0..3 {
            if counts[i] == 0 {
                prod *= dims[i] as f64;
                free += 1;
            }
        }
        if free == 0 {
            break;
        }
        let s = (prod / k as f64).powf(1.0 / f64::from(free));
        let mut clamped = false;
        for i in 0..3 {
            if counts[i] == 0 && (dims[i] as f64) < s {
                counts[i] = 1;
                clamped = true;
            }
        }
        if !clamped {
            for i in 0..3 {
                if counts[i] == 0 {
                    counts[i] = ((dims[i] as f64 / s).round() as usize).clamp(1, dims[i]);
                }
            }
            break;
        }
    }
    (counts[0], counts[1], counts[2])
}

#[allow(clippy::needless_range_loop)]
fn slic_3d(
    e: &Engine,
    g: VolGrid,
    feat: &[f64],
    k: usize,
    opts: &SlicOpts,
) -> Result<(Vec<usize>, usize)> {
    let VolGrid { rows, cols, depth } = g;
    let plane = rows * cols;
    let n = plane * depth;
    let idx = |r: usize, c: usize, z: usize| r + rows * c + plane * z;

    let (ny, nx, nz) = seed_grid(rows, cols, depth, k);
    let (sy, sx, sz) = (
        rows as f64 / ny as f64,
        cols as f64 / nx as f64,
        depth as f64 / nz as f64,
    );
    let s = (n as f64 / (ny * nx * nz) as f64).cbrt();
    let (ry, rx, rz) = (sy.max(s), sx.max(s), sz.max(s));

    let gradient = |r: usize, c: usize, z: usize| -> f64 {
        let (r0, r1) = (r.saturating_sub(1), (r + 1).min(rows - 1));
        let (c0, c1) = (c.saturating_sub(1), (c + 1).min(cols - 1));
        let (z0, z1) = (z.saturating_sub(1), (z + 1).min(depth - 1));
        let dy = feat[idx(r1, c, z)] - feat[idx(r0, c, z)];
        let dx = feat[idx(r, c1, z)] - feat[idx(r, c0, z)];
        let dz = feat[idx(r, c, z1)] - feat[idx(r, c, z0)];
        dy * dy + dx * dx + dz * dz
    };

    let mut centres = Vec::with_capacity(ny * nx * nz);
    for iz in 0..nz {
        for ix in 0..nx {
            for iy in 0..ny {
                poll(e, centres.len())?;
                let r = (((iy as f64 + 0.5) * sy) as usize).min(rows - 1);
                let c = (((ix as f64 + 0.5) * sx) as usize).min(cols - 1);
                let z = (((iz as f64 + 0.5) * sz) as usize).min(depth - 1);
                let (mut best, mut br, mut bc, mut bz) = (gradient(r, c, z), r, c, z);
                for zz in z.saturating_sub(1)..=(z + 1).min(depth - 1) {
                    for cc in c.saturating_sub(1)..=(c + 1).min(cols - 1) {
                        for rr in r.saturating_sub(1)..=(r + 1).min(rows - 1) {
                            let v = gradient(rr, cc, zz);
                            if v < best {
                                (best, br, bc, bz) = (v, rr, cc, zz);
                            }
                        }
                    }
                }
                centres.push(Centre3 {
                    val: feat[idx(br, bc, bz)],
                    y: br as f64,
                    x: bc as f64,
                    z: bz as f64,
                });
            }
        }
    }
    e.check_cancel()?;

    let kk = centres.len();
    let s2 = s * s;
    let mut m2 = vec![opts.compactness * opts.compactness; kk];
    let mut label = vec![usize::MAX; n];
    let mut dist = vec![f64::INFINITY; n];
    let mut work = 0usize;

    for _ in 0..opts.iterations {
        dist.fill(f64::INFINITY);
        for (ci, ctr) in centres.iter().enumerate() {
            let r0 = (ctr.y - ry).floor().max(0.0) as usize;
            let r1 = ((ctr.y + ry).ceil() as usize).min(rows - 1);
            let c0 = (ctr.x - rx).floor().max(0.0) as usize;
            let c1 = ((ctr.x + rx).ceil() as usize).min(cols - 1);
            let z0 = (ctr.z - rz).floor().max(0.0) as usize;
            let z1 = ((ctr.z + rz).ceil() as usize).min(depth - 1);
            let inv_m2 = 1.0 / m2[ci];
            let inv_s2 = 1.0 / s2;
            for z in z0..=z1 {
                let dz2 = (z as f64 - ctr.z).powi(2);
                let z_off = plane * z;
                for c in c0..=c1 {
                    let dxz2 = dz2 + (c as f64 - ctr.x).powi(2);
                    let cz_off = z_off + rows * c;
                    for r in r0..=r1 {
                        let i = cz_off + r;
                        let dc = feat[i] - ctr.val;
                        let ds2 = dxz2 + (r as f64 - ctr.y).powi(2);
                        let d = dc * dc * inv_m2 + ds2 * inv_s2;
                        if d < dist[i] {
                            dist[i] = d;
                            label[i] = ci;
                        }
                    }
                    poll(e, work)?;
                    work += 1;
                }
            }
        }

        let mut sums = vec![[0.0f64; 5]; kk];
        let mut maxc = vec![0.0f64; kk];
        for i in 0..n {
            poll(e, i)?;
            let l = label[i];
            if l == usize::MAX {
                continue;
            }
            let dc = feat[i] - centres[l].val;
            let dc2 = dc * dc;
            if dc2 > maxc[l] {
                maxc[l] = dc2;
            }
            let z = i / plane;
            let rem = i % plane;
            let c = rem / rows;
            let r = rem % rows;
            let acc = &mut sums[l];
            acc[0] += feat[i];
            acc[1] += r as f64;
            acc[2] += c as f64;
            acc[3] += z as f64;
            acc[4] += 1.0;
        }
        for (ci, ctr) in centres.iter_mut().enumerate() {
            let acc = sums[ci];
            if acc[4] > 0.0 {
                ctr.val = acc[0] / acc[4];
                ctr.y = acc[1] / acc[4];
                ctr.x = acc[2] / acc[4];
                ctr.z = acc[3] / acc[4];
                if opts.slic0 {
                    m2[ci] = maxc[ci].max(1e-8);
                }
            }
        }
        e.check_cancel()?;
    }

    Ok((label, kk))
}

fn uf_find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

#[allow(clippy::needless_range_loop)]
fn enforce_3d(
    e: &Engine,
    g: VolGrid,
    feat: &[f64],
    label: &[usize],
    min_size: usize,
) -> Result<(Vec<f64>, usize)> {
    let VolGrid { rows, cols, depth } = g;
    let plane = rows * cols;
    let n = plane * depth;
    let mut comp = vec![usize::MAX; n];
    let mut size: Vec<usize> = Vec::new();
    let mut sums: Vec<f64> = Vec::new();
    let mut stack = Vec::new();

    for start in 0..n {
        poll(e, start)?;
        if comp[start] != usize::MAX {
            continue;
        }
        let id = size.len();
        let (mut count, mut sum) = (0usize, 0.0f64);
        comp[start] = id;
        stack.push(start);
        while let Some(p) = stack.pop() {
            count += 1;
            sum += feat[p];
            let z = p / plane;
            let rem = p % plane;
            let c = rem / rows;
            let r = rem % rows;
            let nbrs = [
                (r > 0).then(|| p - 1),
                (r + 1 < rows).then(|| p + 1),
                (c > 0).then(|| p - rows),
                (c + 1 < cols).then(|| p + rows),
                (z > 0).then(|| p - plane),
                (z + 1 < depth).then(|| p + plane),
            ];
            for q in nbrs.into_iter().flatten() {
                if comp[q] == usize::MAX && label[q] == label[start] {
                    comp[q] = id;
                    stack.push(q);
                }
            }
        }
        size.push(count);
        sums.push(sum);
    }

    let pieces = size.len();
    let mut adjacent: Vec<Vec<usize>> = vec![Vec::new(); pieces];
    for i in 0..n {
        poll(e, i)?;
        let z = i / plane;
        let rem = i % plane;
        let c = rem / rows;
        let r = rem % rows;
        for q in [
            (r + 1 < rows).then(|| i + 1),
            (c + 1 < cols).then(|| i + rows),
            (z + 1 < depth).then(|| i + plane),
        ]
        .into_iter()
        .flatten()
        {
            let (a, b) = (comp[i], comp[q]);
            if a != b {
                if size[a] < min_size && !adjacent[a].contains(&b) {
                    adjacent[a].push(b);
                }
                if size[b] < min_size && !adjacent[b].contains(&a) {
                    adjacent[b].push(a);
                }
            }
        }
    }

    let mut parent: Vec<usize> = (0..pieces).collect();
    for p in 0..pieces {
        poll(e, p)?;
        let root = uf_find(&mut parent, p);
        if size[root] >= min_size {
            continue;
        }
        let own = sums[root] / size[root].max(1) as f64;
        let mut best: Option<(f64, usize, usize)> = None;
        for &q in &adjacent[root] {
            let other = uf_find(&mut parent, q);
            if other == root {
                continue;
            }
            let m = sums[other] / size[other].max(1) as f64;
            let d = (m - own).powi(2);
            let better = match best {
                None => true,
                Some((bd, bs, _)) => d < bd || (d == bd && size[other] > bs),
            };
            if better {
                best = Some((d, size[other], other));
            }
        }
        if let Some((_, _, other)) = best {
            parent[root] = other;
            size[other] += size[root];
            sums[other] += sums[root];
            if size[other] < min_size {
                // The aggregate still needs to merge. Keep the boundaries of
                // both pieces so a former internal edge cannot strand it.
                let boundary = std::mem::take(&mut adjacent[root]);
                adjacent[other].extend(boundary);
            }
        }
    }

    let mut number = vec![0usize; pieces];
    let mut count = 0usize;
    let mut out = vec![0.0; n];
    for i in 0..n {
        poll(e, i)?;
        let root = uf_find(&mut parent, comp[i]);
        if number[root] == 0 {
            count += 1;
            number[root] = count;
        }
        out[i] = number[root] as f64;
    }
    Ok((out, count))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `volume_seg` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, profiler, volume_seg};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && volume_seg::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            volume_seg::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
