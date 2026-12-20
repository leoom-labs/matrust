//! `superpixels`: 2-D SLIC superpixel over-segmentation.
//!
//! Clean room: documented behaviour (signature, name-values Compactness,
//! Method, IsInputLab, NumIterations and their defaults, label output) and the
//! published method: Achanta, Shaji, Smith, Lucchi, Fua & Suesstrunk, "SLIC
//! superpixels compared to state-of-the-art superpixel methods", IEEE PAMI
//! 34(11), 2012.  Seeds on a regular grid of step S = sqrt(numel / N), each
//! moved to the lowest-gradient pixel of its 3x3 neighbourhood; every centre
//! searches a 2S x 2S window with D = dc^2 / m^2 + ds^2 / S^2.  SLIC uses
//! m = Compactness throughout; SLICO ('slic0') uses it in the first iteration
//! and then, per superpixel, the largest colour distance seen in the previous
//! assignment.  Connectivity enforcement splits every label into 4-connected
//! pieces and joins pieces smaller than a quarter of the mean superpixel size
//! to the adjacent piece of nearest mean colour; labels are 1..NumLabels in
//! column-major scan order of their first pixel.
use super::{Cx, check_elements, double, image, numbers, scalar, text_of};
use crate::Result;
use crate::engine::Value;

struct Opts {
    compactness: f64,
    slic0: bool,
    input_lab: bool,
    iterations: usize,
}

/// Logical scalar option (true/false or 1/0).
pub(super) fn flag(cx: &Cx, value: &Value, what: &str) -> Result<bool> {
    match numbers(cx, value, what)?.as_slice() {
        [v] if *v == 0. => Ok(false),
        [v] if *v == 1. => Ok(true),
        _ => cx.err(format!("{what} must be a logical scalar (true or false)")),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Logical(l) => l.data().first().is_some_and(|&b| b != 0),
        Value::Matrix(m) => m.data().first().is_some_and(|&v| v != 0.),
        _ => false,
    }
}

/// True when A is M-by-N-by-3 and must be converted to L*a*b* first
/// (IsInputLab not set).
pub(super) fn needs_lab(args: &[Value]) -> bool {
    let Some(a) = args.first() else {
        return false;
    };
    let dims = a.dims();
    let rgb = dims.len() == 3 && dims[2] == 3;
    let lab_given = args.get(2..).unwrap_or(&[]).chunks(2).any(|p| {
        p.len() == 2
            && text_of(&p[0]).is_some_and(|k| k.eq_ignore_ascii_case("isinputlab"))
            && truthy(&p[1])
    });
    rgb && !lab_given
}

fn options(cx: &Cx, rest: &[Value]) -> Result<Opts> {
    let mut o = Opts {
        compactness: 10.,
        slic0: true,
        input_lab: false,
        iterations: 10,
    };
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.chunks(2) {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("option names must be text");
        };
        match key.to_ascii_lowercase().as_str() {
            "compactness" => {
                let v = scalar(cx, &pair[1], "Compactness")?;
                if !(v.is_finite() && v > 0.) {
                    return cx.err("Compactness must be a positive finite scalar");
                }
                o.compactness = v;
            }
            "method" => {
                o.slic0 = match text_of(&pair[1]).map(|s| s.to_ascii_lowercase()).as_deref() {
                    Some("slic0") => true,
                    Some("slic") => false,
                    _ => return cx.err("Method must be 'slic0' or 'slic'"),
                }
            }
            "isinputlab" => o.input_lab = flag(cx, &pair[1], "IsInputLab")?,
            "numiterations" => {
                let v = scalar(cx, &pair[1], "NumIterations")?;
                if !(v >= 1. && v.fract() == 0. && v <= 1e6) {
                    return cx.err("NumIterations must be a positive integer");
                }
                o.iterations = v as usize;
            }
            _ => return cx.err(format!("unknown option '{key}'")),
        }
    }
    Ok(o)
}

/// `[L, NumLabels] = superpixels(A, N, Name, Value, ...)`; `lab` is A converted
/// by rgb2lab when `needs_lab` was true.
pub(super) fn superpixels(cx: &Cx, args: &[Value], lab: Option<Value>) -> Result<Vec<Value>> {
    if args.len() < 2 {
        return cx.err("expected superpixels(A, N, Name, Value, ...)");
    }
    let a = image(cx, &args[0])?;
    let channels = match a.dims.len() {
        2 => 1,
        3 if a.dims[2] == 3 => 3,
        _ => return cx.err("A must be a 2-D grayscale or M-by-N-by-3 RGB image"),
    };
    let (rows, cols) = (a.rows(), a.cols());
    let n = rows * cols;
    if n == 0 {
        return cx.err("A must not be empty");
    }
    let k = scalar(cx, &args[1], "N")?;
    if !(k >= 1. && k.fract() == 0. && k.is_finite()) {
        return cx.err("N must be a positive integer");
    }
    if k > n as f64 {
        return cx.err(format!("N must not exceed the number of pixels ({n})"));
    }
    let opts = options(cx, &args[2..])?;
    check_elements(cx, 8 * n)?;
    let feat: Vec<f64> = if channels == 3 {
        if opts.input_lab {
            a.data.clone()
        } else {
            match lab {
                Some(v) => image(cx, &v)?.data,
                None => return cx.err("internal: missing L*a*b* conversion"),
            }
        }
    } else {
        // Grayscale on the L* scale [0, 100] so Compactness means the same as for colour.
        let (lo, width) = a.kind.range();
        a.data.iter().map(|&v| 100. * (v - lo) / width).collect()
    };
    if feat.iter().any(|v| !v.is_finite()) {
        return cx.err("A must not contain NaN or Inf");
    }
    let geo = Grid {
        rows,
        cols,
        channels,
    };
    let (label, seeds) = slic(cx, geo, &feat, k as usize, &opts)?;
    let min_size = (n / seeds.max(1) / 4).max(1);
    let (l, count) = enforce(cx, geo, &feat, &label, min_size)?;
    Ok(vec![
        double(rows, cols, l)?,
        double(1, 1, vec![count as f64])?,
    ])
}

#[derive(Clone, Copy)]
struct Grid {
    rows: usize,
    cols: usize,
    channels: usize,
}

struct Centre {
    colour: [f64; 3],
    y: f64,
    x: f64,
}

/// SLIC clustering; returns the cluster index per pixel (usize::MAX = never
/// reached by a window) and the number of seeds.
// index drives label, centres and feature offsets
#[allow(clippy::needless_range_loop)]
fn slic(cx: &Cx, g: Grid, feat: &[f64], k: usize, opts: &Opts) -> Result<(Vec<usize>, usize)> {
    let Grid {
        rows,
        cols,
        channels,
    } = g;
    let n = rows * cols;
    let at = |c: usize, i: usize| feat[c * n + i];
    let s = (n as f64 / k as f64).sqrt();
    let ny = ((rows as f64 / s).round() as usize).clamp(1, rows);
    let nx = ((cols as f64 / s).round() as usize).clamp(1, cols);
    let (sy, sx) = (rows as f64 / ny as f64, cols as f64 / nx as f64);
    // Squared gradient magnitude with clamped central differences.
    let gradient = |r: usize, c: usize| -> f64 {
        let (r0, r1) = (r.saturating_sub(1), (r + 1).min(rows - 1));
        let (c0, c1) = (c.saturating_sub(1), (c + 1).min(cols - 1));
        (0..channels)
            .map(|ch| {
                let dy = at(ch, r1 + rows * c) - at(ch, r0 + rows * c);
                let dx = at(ch, r + rows * c1) - at(ch, r + rows * c0);
                dy * dy + dx * dx
            })
            .sum()
    };
    let mut centres = Vec::with_capacity(nx * ny);
    for j in 0..nx {
        for i in 0..ny {
            let r = (((i as f64 + 0.5) * sy) as usize).min(rows - 1);
            let c = (((j as f64 + 0.5) * sx) as usize).min(cols - 1);
            let (mut best, mut br, mut bc) = (gradient(r, c), r, c);
            for cc in c.saturating_sub(1)..=(c + 1).min(cols - 1) {
                for rr in r.saturating_sub(1)..=(r + 1).min(rows - 1) {
                    let v = gradient(rr, cc);
                    if v < best {
                        (best, br, bc) = (v, rr, cc);
                    }
                }
            }
            let mut colour = [0.; 3];
            for (ch, slot) in colour.iter_mut().enumerate().take(channels) {
                *slot = at(ch, br + rows * bc);
            }
            centres.push(Centre {
                colour,
                y: br as f64,
                x: bc as f64,
            });
        }
    }
    cx.check()?;
    let kk = centres.len();
    let s2 = s * s;
    let mut m2 = vec![opts.compactness * opts.compactness; kk];
    let mut label = vec![usize::MAX; n];
    let mut dist = vec![f64::INFINITY; n];
    let colour_d2 = |ctr: &Centre, i: usize| -> f64 {
        (0..channels)
            .map(|ch| (at(ch, i) - ctr.colour[ch]).powi(2))
            .sum()
    };
    let mut work = 0usize;
    for _ in 0..opts.iterations {
        dist.fill(f64::INFINITY);
        for (idx, ctr) in centres.iter().enumerate() {
            let r0 = (ctr.y - s).floor().max(0.) as usize;
            let r1 = ((ctr.y + s).ceil() as usize).min(rows - 1);
            let c0 = (ctr.x - s).floor().max(0.) as usize;
            let c1 = ((ctr.x + s).ceil() as usize).min(cols - 1);
            for c in c0..=c1 {
                for r in r0..=r1 {
                    let i = r + rows * c;
                    let ds2 = (r as f64 - ctr.y).powi(2) + (c as f64 - ctr.x).powi(2);
                    let d = colour_d2(ctr, i) / m2[idx] + ds2 / s2;
                    if d < dist[i] {
                        dist[i] = d;
                        label[i] = idx;
                    }
                }
                cx.poll(work)?;
                work += 1;
            }
        }
        // Update: means of colour and position; SLICO colour normaliser.
        let mut sums = vec![[0f64; 6]; kk];
        let mut maxc = vec![0f64; kk];
        for i in 0..n {
            let l = label[i];
            if l == usize::MAX {
                continue;
            }
            maxc[l] = maxc[l].max(colour_d2(&centres[l], i));
            let e = &mut sums[l];
            for (ch, v) in e.iter_mut().enumerate().take(channels) {
                *v += at(ch, i);
            }
            e[3] += (i % rows) as f64;
            e[4] += (i / rows) as f64;
            e[5] += 1.;
        }
        for (idx, ctr) in centres.iter_mut().enumerate() {
            let e = sums[idx];
            if e[5] > 0. {
                for ch in 0..channels {
                    ctr.colour[ch] = e[ch] / e[5];
                }
                ctr.y = e[3] / e[5];
                ctr.x = e[4] / e[5];
                if opts.slic0 {
                    m2[idx] = maxc[idx].max(1e-4);
                }
            }
        }
        cx.check()?;
    }
    Ok((label, kk))
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Splits labels into 4-connected pieces, joins small pieces to the adjacent
/// piece of nearest mean colour and numbers the result in scan order.
// index drives adjacent, union-find parent/size and sums rows
#[allow(clippy::needless_range_loop)]
fn enforce(
    cx: &Cx,
    g: Grid,
    feat: &[f64],
    label: &[usize],
    min_size: usize,
) -> Result<(Vec<f64>, usize)> {
    let Grid {
        rows,
        cols,
        channels,
    } = g;
    let n = rows * cols;
    let mut comp = vec![usize::MAX; n];
    // Per piece: size and colour sums.
    let mut size: Vec<usize> = Vec::new();
    let mut sums: Vec<[f64; 3]> = Vec::new();
    let mut stack = Vec::new();
    let neighbours = |i: usize| {
        let (r, c) = (i % rows, i / rows);
        [
            (r > 0).then(|| i - 1),
            (r + 1 < rows).then(|| i + 1),
            (c > 0).then(|| i - rows),
            (c + 1 < cols).then(|| i + rows),
        ]
        .into_iter()
        .flatten()
    };
    for start in 0..n {
        cx.poll(start)?;
        if comp[start] != usize::MAX {
            continue;
        }
        let id = size.len();
        let (mut count, mut sum) = (0usize, [0f64; 3]);
        comp[start] = id;
        stack.push(start);
        while let Some(p) = stack.pop() {
            count += 1;
            for (ch, slot) in sum.iter_mut().enumerate().take(channels) {
                *slot += feat[ch * n + p];
            }
            for q in neighbours(p) {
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
        cx.poll(i)?;
        let (r, c) = (i % rows, i / rows);
        for q in [
            (r + 1 < rows).then(|| i + 1),
            (c + 1 < cols).then(|| i + rows),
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
    let mean = |sums: &[[f64; 3]], size: &[usize], p: usize| {
        let s = size[p].max(1) as f64;
        [sums[p][0] / s, sums[p][1] / s, sums[p][2] / s]
    };
    for p in 0..pieces {
        let root = find(&mut parent, p);
        if size[root] >= min_size {
            continue;
        }
        let own = mean(&sums, &size, root);
        let mut best: Option<(f64, usize, usize)> = None;
        for &q in &adjacent[p] {
            let other = find(&mut parent, q);
            if other == root {
                continue;
            }
            let m = mean(&sums, &size, other);
            let d: f64 = (0..channels).map(|ch| (m[ch] - own[ch]).powi(2)).sum();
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
            for ch in 0..3 {
                sums[other][ch] += sums[root][ch];
            }
        }
    }
    let mut number = vec![0usize; pieces];
    let mut count = 0usize;
    let mut out = vec![0.; n];
    for i in 0..n {
        let root = find(&mut parent, comp[i]);
        if number[root] == 0 {
            count += 1;
            number[root] = count;
        }
        out[i] = number[root] as f64;
    }
    Ok((out, count))
}
