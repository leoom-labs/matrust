//! Binary volume morphology and N-D intensity transforms, from public function
//! documentation. Skeletonization follows Lee, Kashyap & Chu (1994), CVGIP
//! 56(6), 462–478: directional candidate passes, Euler invariance, 26-connected
//! simple points, and sequential rechecking. Euler changes are computed from
//! incident cubical cells rather than a copied lookup table. References and
//! reproducible NumPy/SciPy/scikit-image fixtures: tool/refs/image/image_volume_morph.py.
use super::{Engine, Execution, Value, image_basic as basic, image_color as color};
use crate::{Array, NumericClass, Result};
use basic::Kind;
use std::sync::OnceLock;

const WORK_LIMIT: usize = 200_000_000;
const MAX_BINS: usize = 65_536;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "bwmorph3" | "bwselect3" | "imadjustn" | "imhistmatchn"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = if matches!(name, "bwselect3" | "imhistmatchn") {
        2
    } else {
        1
    };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    let mut result = match name {
        "bwmorph3" => vec![morph(e, args)?],
        "bwselect3" => select(e, args, count)?,
        "imadjustn" => vec![adjust(e, args)?],
        "imhistmatchn" => histmatch(e, args, count)?,
        _ => unreachable!(),
    };
    result.truncate(count.max(1));
    e.check_cancel()?;
    Ok(result)
}

fn poll(e: &Engine, i: usize) -> Result<()> {
    if i & 1023 == 0 {
        e.check_cancel()?;
    }
    Ok(())
}

struct Work(usize);
impl Work {
    fn add(&mut self, e: &Engine, name: &str, n: usize) -> Result<()> {
        e.check_cancel()?;
        self.0 = self.0.saturating_add(n);
        if self.0 > WORK_LIMIT {
            return Err(format!("{name}: work limit exceeded"));
        }
        Ok(())
    }
}

struct Volume {
    dims: Vec<usize>,
    data: Vec<f64>,
    kind: Kind,
}
fn load(e: &Engine, name: &str, v: &Value, binary: bool) -> Result<Volume> {
    let dims = v.dims().to_vec();
    let n = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or_else(|| format!("{name}: volume size overflow"))?;
    if n > WORK_LIMIT / 32 {
        return Err(format!("{name}: work limit exceeded"));
    }
    color::bounded(e, name, n, 8)?;
    // Check the value variant before numeric conversion (characters, cells,
    // strings, sparse and complex arrays must never be mistaken for double).
    if !matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
    ) {
        return Err(format!("{name}: expected a real numeric or logical array"));
    }
    let kind = color::kind(v);
    if !binary
        && !matches!(
            kind,
            Kind::Double
                | Kind::Typed(
                    NumericClass::Single
                        | NumericClass::Uint8
                        | NumericClass::Uint16
                        | NumericClass::Int16
                )
        )
    {
        return Err(format!(
            "{name}: unsupported image class (use double, single, uint8, uint16 or int16)"
        ));
    }
    let data = basic::numbers(v).ok_or_else(|| format!("{name}: expected a real numeric array"))?;
    Ok(Volume { dims, data, kind })
}

fn shape(name: &str, dims: &[usize]) -> Result<[usize; 3]> {
    if dims.len() > 3 {
        return Err(format!("{name}: expected a 1-D, 2-D or 3-D volume"));
    }
    Ok([dims[0], dims[1], *dims.get(2).unwrap_or(&1)])
}

fn bit_output(e: &Engine, dims: &[usize], data: &[u8]) -> Result<Value> {
    color::store(
        e,
        dims,
        data.iter().map(|&v| f64::from(v)).collect(),
        Kind::Logical,
    )
}

fn binary(e: &Engine, data: &[f64]) -> Result<Vec<u8>> {
    data.iter()
        .enumerate()
        .map(|(i, &v)| {
            poll(e, i)?;
            Ok(u8::from(v != 0.))
        })
        .collect()
}

// Neighborhood order agrees with NumPy's axes [row, column, plane], C order.
// Storage itself remains column major throughout.
fn offsets() -> &'static [[isize; 3]; 26] {
    static OFF: OnceLock<[[isize; 3]; 26]> = OnceLock::new();
    OFF.get_or_init(|| {
        let mut a = [[0; 3]; 26];
        let mut k = 0;
        for y in -1..=1 {
            for x in -1..=1 {
                for z in -1..=1 {
                    if [y, x, z] != [0, 0, 0] {
                        a[k] = [y, x, z];
                        k += 1;
                    }
                }
            }
        }
        a
    })
}
fn coord(i: usize, s: [usize; 3]) -> [usize; 3] {
    [i % s[0], (i / s[0]) % s[1], i / (s[0] * s[1])]
}
fn neighbor(p: [usize; 3], d: [isize; 3], s: [usize; 3]) -> Option<usize> {
    let mut q = [0; 3];
    for a in 0..3 {
        q[a] = p[a].checked_add_signed(d[a])?;
        if q[a] >= s[a] {
            return None;
        }
    }
    Some(q[0] + s[0] * (q[1] + s[1] * q[2]))
}
fn neighborhood(data: &[u8], p: [usize; 3], s: [usize; 3]) -> u32 {
    let mut mask = 0;
    for (k, &d) in offsets().iter().enumerate() {
        if neighbor(p, d, s).is_some_and(|j| data[j] != 0) {
            mask |= 1 << k;
        }
    }
    mask
}
fn simple(mask: u32) -> bool {
    // Connected components of the punctured 3x3x3 foreground under 26 adjacency.
    if mask == 0 {
        return true;
    } // Lee sequential recheck permits this case.
    static ADJ: OnceLock<[u32; 26]> = OnceLock::new();
    let adj = ADJ.get_or_init(|| {
        std::array::from_fn(|i| {
            let p = offsets()[i];
            offsets().iter().enumerate().fold(0, |m, (j, q)| {
                if (0..3).all(|a| (p[a] - q[a]).abs() <= 1) {
                    m | (1 << j)
                } else {
                    m
                }
            })
        })
    });
    let mut todo: u32 = 1 << mask.trailing_zeros();
    let mut seen = todo;
    while todo != 0 {
        let k = todo.trailing_zeros() as usize;
        todo &= todo - 1;
        let new = adj[k] & mask & !seen;
        seen |= new;
        todo |= new;
    }
    seen == mask
}
fn euler_invariant(mask: u32) -> bool {
    // Every boundary cell of the center cube is shared with a fixed subset
    // of its 26 neighbors. Count cells lost on deletion: V - E + F - C = 0.
    static CELLS: OnceLock<[(u32, i32); 26]> = OnceLock::new();
    let cells = CELLS.get_or_init(|| {
        std::array::from_fn(|i| {
            let d = offsets()[i];
            let axes = d.iter().filter(|&&x| x != 0).count();
            let supporters = offsets().iter().enumerate().fold(0, |m, (j, q)| {
                if (0..3).all(|a| q[a] == 0 || (d[a] != 0 && q[a] == d[a])) {
                    m | (1 << j)
                } else {
                    m
                }
            });
            (supporters, if axes == 2 { -1 } else { 1 })
        })
    });
    cells
        .iter()
        .filter(|(m, _)| mask & m == 0)
        .map(|(_, sign)| sign)
        .sum::<i32>()
        == 1
}
fn branch_degree(mask: u32) -> usize {
    // Suppress a diagonal graph edge if occupied shorter steps already connect
    // its ends. Precompute these fixed local graph relations once, so dense
    // volumes take at most 26 mask tests per voxel rather than 26x26 searches.
    static SHORTER: OnceLock<[u32; 26]> = OnceLock::new();
    let shorter = SHORTER.get_or_init(|| {
        std::array::from_fn(|i| {
            let p = offsets()[i];
            offsets().iter().enumerate().fold(0, |m, (j, q)| {
                if j != i
                    && (0..3).all(|a| q[a] == 0 || q[a] == p[a])
                    && q.iter().map(|v| v.abs()).sum::<isize>()
                        < p.iter().map(|v| v.abs()).sum::<isize>()
                {
                    m | (1 << j)
                } else {
                    m
                }
            })
        })
    });
    shorter
        .iter()
        .enumerate()
        .filter(|&(i, &m)| mask & (1 << i) != 0 && mask & m == 0)
        .count()
}

fn thin(
    e: &Engine,
    data: &mut [u8],
    s: [usize; 3],
    iterations: usize,
    work: &mut Work,
) -> Result<()> {
    if data.is_empty() || iterations == 0 {
        return Ok(());
    }
    // Lee's direction order and C-order candidate scan, matching scikit-image
    // skeletonize(method='lee') for arrays with axes [row,column,plane].
    let directions = [
        [0, -1, 0],
        [0, 1, 0],
        [0, 0, 1],
        [0, 0, -1],
        [1, 0, 0],
        [-1, 0, 0],
    ];
    let passes = if s[0] == 1 { 4 } else { 6 };
    let mut candidates = Vec::new();
    for _ in 0..iterations {
        let mut changed = false;
        for &direction in &directions[..passes] {
            work.add(e, "bwmorph3", data.len().saturating_mul(32))?;
            candidates.clear();
            let mut scanned = 0;
            for y in 0..s[0] {
                for x in 0..s[1] {
                    for z in 0..s[2] {
                        poll(e, scanned)?;
                        scanned += 1;
                        let p = [y, x, z];
                        let i = y + s[0] * (x + s[1] * z);
                        if data[i] == 0 || neighbor(p, direction, s).is_some_and(|j| data[j] != 0) {
                            continue;
                        }
                        let m = neighborhood(data, p, s);
                        if m.count_ones() != 1 && euler_invariant(m) && simple(m) {
                            candidates.push(i);
                        }
                    }
                }
            }
            for (k, &i) in candidates.iter().enumerate() {
                poll(e, k)?;
                if simple(neighborhood(data, coord(i, s), s)) {
                    data[i] = 0;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(())
}

fn morph(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "bwmorph3";
    color::arity(name, args, 2, 3)?;
    let op = color::text(e, name, &args[1])?;
    if !matches!(
        op.as_str(),
        "branchpoints" | "clean" | "endpoints" | "fill" | "majority" | "remove" | "skel" | "spur"
    ) {
        return Err(format!("{name}: unknown operation '{op}'"));
    }
    let iterations = match args.get(2) {
        None if op == "skel" => usize::MAX,
        None => 1,
        Some(v) => {
            let values = color::nums(name, v)?;
            if values.len() != 1
                || values[0].is_nan()
                || values[0] < 0.
                || (values[0].is_finite() && values[0].fract() != 0.)
            {
                return Err(format!("{name}: n must be a nonnegative integer or Inf"));
            }
            values[0] as usize
        }
    };
    let v = load(e, name, &args[0], true)?;
    let s = shape(name, &v.dims)?;
    let mut data = binary(e, &v.data)?;
    let mut work = Work(0);
    if op == "skel" {
        thin(e, &mut data, s, iterations, &mut work)?;
    } else {
        let face_mask = offsets().iter().enumerate().fold(0u32, |m, (k, d)| {
            if d.iter().map(|v| v.abs()).sum::<isize>() == 1 {
                m | (1 << k)
            } else {
                m
            }
        });
        let mut output = vec![0; data.len()];
        for _ in 0..iterations {
            work.add(e, name, data.len().saturating_mul(32))?;
            for i in 0..data.len() {
                poll(e, i)?;
                let m = neighborhood(&data, coord(i, s), s);
                let on = data[i] != 0;
                let n = m.count_ones();
                let faces = m & face_mask == face_mask;
                output[i] = u8::from(match op.as_str() {
                    "branchpoints" => on && branch_degree(m) >= 3,
                    "clean" => on && n != 0,
                    "endpoints" => on && n == 1,
                    "fill" => on || faces,
                    "majority" => n + u32::from(on) >= 14,
                    "remove" => on && !faces,
                    "spur" => on && n != 1,
                    _ => unreachable!(),
                });
            }
            if output == data {
                break;
            }
            std::mem::swap(&mut output, &mut data);
        }
    }
    bit_output(e, &v.dims, &data)
}

fn seed_vector(name: &str, v: &Value) -> Result<Vec<f64>> {
    let d = v.dims();
    if d.len() > 2 || (d[0] != 1 && d[1] != 1 && d.iter().product::<usize>() != 0) {
        return Err(format!("{name}: seed coordinates must be vectors"));
    }
    color::nums(name, v)
}
fn select(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "bwselect3";
    if matches!(args.len(), 1 | 2) {
        return Err(format!(
            "{name}: interactive selection is not supported; provide c, r and p seed coordinates"
        ));
    }
    color::arity(name, args, 4, 5)?;
    let v = load(e, name, &args[0], true)?;
    let s = shape(name, &v.dims)?;
    let conn = match args.get(4) {
        None => 26.,
        Some(v) => color::scalar(name, v)?,
    };
    if ![6., 18., 26.].contains(&conn) {
        return Err(format!("{name}: connectivity must be 6, 18 or 26"));
    }
    let seed_elements = args[1..4].iter().fold(0usize, |sum, v| {
        sum.saturating_add(v.dims().iter().copied().fold(1usize, usize::saturating_mul))
    });
    color::bounded(
        e,
        name,
        v.data.len().saturating_mul(8).saturating_add(seed_elements),
        1,
    )?;
    let c = seed_vector(name, &args[1])?;
    let r = seed_vector(name, &args[2])?;
    let p = seed_vector(name, &args[3])?;
    if c.len() != r.len() || c.len() != p.len() {
        return Err(format!("{name}: c, r and p must have the same length"));
    }
    color::bounded(e, name, c.len(), 4)?;
    let data = binary(e, &v.data)?;
    let mut selected = vec![0; data.len()];
    let mut queue = Vec::new();
    for k in 0..c.len() {
        poll(e, k)?;
        let q = [r[k], c[k], p[k]];
        if q.iter()
            .enumerate()
            .any(|(a, &x)| !x.is_finite() || x.fract() != 0. || x < 1. || x > s[a] as f64)
        {
            return Err(format!(
                "{name}: seed coordinates must be finite integer indices within the volume"
            ));
        }
        let i = q[0] as usize - 1 + s[0] * (q[1] as usize - 1 + s[1] * (q[2] as usize - 1));
        if data[i] != 0 && selected[i] == 0 {
            selected[i] = 1;
            queue.push(i);
        }
    }
    let max_distance = if conn == 6. {
        1
    } else if conn == 18. {
        2
    } else {
        3
    };
    let mut head = 0;
    while head < queue.len() {
        poll(e, head)?;
        let q = coord(queue[head], s);
        head += 1;
        for &d in offsets() {
            if d.iter().map(|x| x.abs()).sum::<isize>() > max_distance {
                continue;
            }
            if let Some(i) = neighbor(q, d, s)
                && data[i] != 0
                && selected[i] == 0
            {
                selected[i] = 1;
                queue.push(i);
            }
        }
    }
    let mut result = vec![bit_output(e, &v.dims, &selected)?];
    if count > 1 {
        let mut indices = Vec::with_capacity(queue.len());
        for (i, &on) in selected.iter().enumerate() {
            poll(e, i)?;
            if on != 0 {
                indices.push((i + 1) as f64);
            }
        }
        result.push(color::store(e, &[indices.len(), 1], indices, Kind::Double)?);
    }
    Ok(result)
}

fn bin(kind: Kind, bins: usize, v: f64) -> Option<usize> {
    if v.is_nan() {
        None
    } else {
        Some(
            (color::unit(kind, v) * (bins - 1) as f64 + 0.5)
                .floor()
                .clamp(0., (bins - 1) as f64) as usize,
        )
    }
}
fn histogram(e: &Engine, v: &Volume, bins: usize) -> Result<Vec<f64>> {
    let mut h = vec![0.; bins];
    for (i, &x) in v.data.iter().enumerate() {
        poll(e, i)?;
        if let Some(k) = bin(v.kind, bins, x) {
            h[k] += 1.;
        }
    }
    Ok(h)
}
fn stretch(e: &Engine, v: &Volume) -> Result<[f64; 2]> {
    let bins = if matches!(
        v.kind,
        Kind::Typed(NumericClass::Uint16 | NumericClass::Int16)
    ) {
        65536
    } else {
        256
    };
    let h = histogram(e, v, bins)?;
    let total: f64 = h.iter().sum();
    let mut sum = 0.;
    let mut low = None;
    let mut high = None;
    for (i, &x) in h.iter().enumerate() {
        poll(e, i)?;
        sum += x;
        if low.is_none() && sum > 0.01 * total {
            low = Some(i);
        }
        if high.is_none() && sum >= 0.99 * total {
            high = Some(i);
        }
    }
    Ok(match (low, high) {
        (Some(a), Some(b)) if a < b => [a as f64 / (bins - 1) as f64, b as f64 / (bins - 1) as f64],
        _ => [0., 1.],
    })
}
fn limits(name: &str, v: Option<&Value>, label: &str) -> Result<[f64; 2]> {
    let Some(v) = v else {
        return Ok([0., 1.]);
    };
    let x = color::nums(name, v)?;
    if x.is_empty() {
        return Ok([0., 1.]);
    }
    let d = v.dims();
    if x.len() != 2
        || d.len() > 2
        || (d[0] != 1 && d[1] != 1)
        || x.iter().any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
    {
        return Err(format!(
            "{name}: {label} must be [] or a two-element vector in [0, 1]"
        ));
    }
    Ok([x[0], x[1]])
}
fn adjust(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "imadjustn";
    color::arity(name, args, 1, 4)?;
    let mut v = load(e, name, &args[0], false)?;
    let [li, hi] = if args.len() == 1 {
        stretch(e, &v)?
    } else {
        limits(name, args.get(1), "input limits")?
    };
    let [lo, ho] = limits(name, args.get(2), "output limits")?;
    if li >= hi {
        return Err(format!("{name}: low_in must be less than high_in"));
    }
    let gamma = match args.get(3) {
        None => 1.,
        Some(v) => color::scalar(name, v)?,
    };
    if gamma < 0. {
        return Err(format!("{name}: gamma must be a nonnegative finite scalar"));
    }
    let (base, width) = color::range(v.kind);
    for (i, x) in v.data.iter_mut().enumerate() {
        poll(e, i)?;
        if x.is_nan() {
            continue;
        }
        let t = ((color::unit(v.kind, *x).clamp(li, hi) - li) / (hi - li)).powf(gamma);
        *x = base + width * (lo + (ho - lo) * t);
    }
    color::store(e, &v.dims, v.data, v.kind)
}
fn histmatch(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "imhistmatchn";
    color::arity(name, args, 2, 3)?;
    let v = load(e, name, &args[0], false)?;
    let reference = load(e, name, &args[1], false)?;
    if v.data.is_empty() || reference.data.is_empty() {
        return Err(format!("{name}: images must be nonempty"));
    }
    let n = match args.get(2) {
        None => 64.,
        Some(v) => color::scalar(name, v)?,
    };
    if n < 1. || n > MAX_BINS as f64 || n.fract() != 0. {
        return Err(format!("{name}: nbins must be an integer from 1 to 65536"));
    }
    let bins = n as usize;
    color::bounded(
        e,
        name,
        v.data
            .len()
            .saturating_mul(2)
            .saturating_add(reference.data.len())
            .saturating_add(bins * 4 + 2048),
        1,
    )?;
    let h = histogram(e, &reference, bins)?;
    let source = histogram(e, &v, 256)?;
    let total: f64 = source.iter().sum();
    let ref_total: f64 = h.iter().sum();
    if total == 0. || ref_total == 0. {
        return Err(format!("{name}: each image must contain a histogram value"));
    }
    let mut acc = 0.;
    let cumulative: Vec<f64> = h
        .iter()
        .map(|&x| {
            acc += x * total / ref_total;
            acc
        })
        .collect();
    let mut map = [0.; 256];
    let mut c0 = 0.;
    for (k, &x) in source.iter().enumerate() {
        e.check_cancel()?;
        c0 += x;
        let mut best = (f64::INFINITY, 0);
        for (j, &c) in cumulative.iter().enumerate() {
            poll(e, j)?;
            let delta = c - c0;
            if delta >= -x / 2. - 1e-9 * total.max(1.) && delta.abs() < best.0 {
                best = (delta.abs(), j);
            }
        }
        map[k] = best.1 as f64 / (bins - 1).max(1) as f64;
    }
    let (base, width) = color::range(v.kind);
    let integer = matches!(v.kind, Kind::Typed(c) if c != NumericClass::Single);
    let mut data = Vec::with_capacity(v.data.len());
    for (i, &x) in v.data.iter().enumerate() {
        poll(e, i)?;
        let y = match bin(v.kind, 256, x) {
            None => f64::NAN,
            Some(k) => base + width * map[k],
        };
        data.push(if integer { y.round() } else { y });
    }
    let mut result = vec![color::store(e, &v.dims, data, v.kind)?];
    if count > 1 {
        result.push(color::store(e, &[1, bins], h, Kind::Double)?);
    }
    Ok(result)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_volume_morph` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_volume_morph, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_volume_morph::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_volume_morph::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
