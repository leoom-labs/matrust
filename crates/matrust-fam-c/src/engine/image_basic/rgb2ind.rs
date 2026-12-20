//! rgb2ind: an M-by-N-by-3 truecolor image to an indexed image and colormap.
//!
//! Forms (public MathWorks rgb2ind page; no MathWorks code):
//! - `rgb2ind(RGB, n)`: at most n colours (1 <= n <= 65536). An image with at
//!   most n distinct colours is reproduced exactly: the map is its distinct
//!   colours in ascending (R, G, B) order and X is the row of each pixel.
//!   Otherwise the map comes from minimum variance quantization (doc text:
//!   boxes of different sizes cut to the colour distribution; algorithm after
//!   X. Wu, Graphics Gems II, see `minimum_variance`): the box with the largest
//!   pixel-weighted squared error is split by the axis-aligned plane that
//!   minimizes the halves' squared error until there are n boxes; each map
//!   entry is the pixel-weighted mean of its box. Pixels then take the
//!   nearest map entry in Euclidean RGB distance (mapped per distinct colour).
//! - `rgb2ind(RGB, map)`: the nearest map entry in Euclidean RGB distance,
//!   the first one on ties.
//! - `rgb2ind(RGB, tol)` (0 < tol < 1): uniform quantization to
//!   floor(1/tol)+1 levels per channel; the map holds the levels used.
//!
//! 'dither' (default) diffuses quantization error with Floyd–Steinberg
//! dithering (`conversion_b03::floyd_steinberg_indexed`); 'nodither' maps
//! directly to the nearest palette entry. X is zero-based uint8 for maps of up
//! to 256 entries, uint16 otherwise; the map is double in [0, 1]. Work is
//! linear in the pixels plus the distinct-colour table (hashed once per pixel),
//! polls cancellation, and is bounded by the engine's memory limit.
use super::{Img, Kind, admit, cancelled, image, numbers, poll, text};
use crate::engine::{Engine, Value};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

const MAX_COLORS: f64 = 65536.;

/// A channel triple as exact keys: integer levels, or the bits of a
/// non-negative double in [0, 1] (bit order equals value order there).
type Key = (u64, u64, u64);

/// Multiplicative hash for the u64 triples (the default SipHash costs more
/// than the rest of the per-pixel work).
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(26) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type KeyMap<V> = HashMap<Key, V, BuildHasherDefault<KeyHasher>>;

enum Target {
    Count(usize),
    Map(Vec<[f64; 3]>),
    Tolerance(f64),
}

/// `[X, map] = rgb2ind(...)` with `count` outputs (0 or 1 gives X only).
pub(in crate::engine) fn rgb2ind(e: &Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    if a.len() >= 4 {
        if a.len() > 5 {
            return Err("rgb2ind: too many input arguments".into());
        }
        let r = image(e, "rgb2ind", &a[0])?;
        let g = image(e, "rgb2ind", &a[1])?;
        let b = image(e, "rgb2ind", &a[2])?;
        if a[0].ndims() != 2
            || a[1].ndims() != 2
            || a[2].ndims() != 2
            || (r.h, r.w, r.kind) != (g.h, g.w, g.kind)
            || (r.h, r.w, r.kind) != (b.h, b.w, b.kind)
        {
            return Err(
                "rgb2ind: R, G and B must be same-size 2-D arrays of the same class".into(),
            );
        }
        admit("rgb2ind", r.h, r.w, 3)?;
        e.preflight_elements(r.plane_len().saturating_mul(3))?;
        let mut data = r.data;
        data.extend(g.data);
        data.extend(b.data);
        let combined = super::to_value(
            e,
            Img {
                h: r.h,
                w: r.w,
                c: 3,
                kind: r.kind,
                data,
            },
        )?;
        let mut args = vec![combined];
        args.extend_from_slice(&a[3..]);
        return rgb2ind(e, &args, count);
    }
    if a.len() < 2 {
        return Err("rgb2ind: not enough input arguments; use rgb2ind(RGB, n), rgb2ind(RGB, map) or rgb2ind(RGB, tol)".into());
    }
    if a.len() > 3 {
        return Err("rgb2ind: too many input arguments".into());
    }
    let mut do_dither = true;
    if let Some(option) = a.get(2) {
        match text(e, option).map(|t| t.to_ascii_lowercase()) {
            Some(t) if t == "dither" => do_dither = true,
            Some(t) if t == "nodither" => do_dither = false,
            Some(t) => {
                return Err(format!(
                    "rgb2ind: unknown option '{t}'; expected 'dither' or 'nodither'"
                ));
            }
            None => return Err("rgb2ind: the dither option must be 'dither' or 'nodither'".into()),
        }
    }
    let img = image(e, "rgb2ind", &a[0])?;
    if img.c != 3 || a[0].ndims() != 3 {
        return Err("rgb2ind: RGB must be an M-by-N-by-3 array".into());
    }
    let top = match img.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => None,
        Kind::Typed(NumericClass::Uint8) => Some(255.),
        Kind::Typed(NumericClass::Uint16) => Some(65535.),
        other => {
            return Err(format!(
                "rgb2ind: RGB must be double, single, uint8 or uint16, not {}",
                other.name()
            ));
        }
    };
    let target = target(&a[1])?;
    let (hits, keys, counts) = distinct(e, &img, top)?;
    let d = keys.len();
    let n = img.plane_len();
    // Admit colour/key/index scratch (colours + levels + counts + order +
    // of_distinct + output).
    e.preflight_elements(d.saturating_mul(9).saturating_add(n.div_ceil(4)))?;
    let unit = |k: &Key| -> [f64; 3] {
        [k.0, k.1, k.2].map(|v| match top {
            Some(t) => v as f64 / t,
            None => f64::from_bits(v),
        })
    };
    let colours: Vec<[f64; 3]> = keys.iter().map(unit).collect();
    let (map, of_distinct) = match target {
        Target::Map(map) => {
            let index = nearest_all(e, &colours, &map)?;
            (map, index)
        }
        Target::Count(n) if keys.len() <= n => {
            let mut order: Vec<usize> = (0..keys.len()).collect();
            order.sort_unstable_by_key(|&d| keys[d]);
            let mut index = vec![0u32; keys.len()];
            for (rank, &d) in order.iter().enumerate() {
                index[d] = rank as u32;
            }
            (order.iter().map(|&d| colours[d]).collect(), index)
        }
        Target::Count(n) => {
            // Integer classes cut in exact integer levels; floats in [0, 1].
            let levels: Vec<[f64; 3]> = match top {
                Some(_) => keys
                    .iter()
                    .map(|k| [k.0 as f64, k.1 as f64, k.2 as f64])
                    .collect(),
                None => colours.clone(),
            };
            let map = minimum_variance(e, &levels, &counts, n, top.unwrap_or(1.))?;
            let index = nearest_all(e, &colours, &map)?;
            (map, index)
        }
        Target::Tolerance(tol) => uniform(e, &colours, tol)?,
    };
    let class = if map.len() <= 256 {
        NumericClass::Uint8
    } else {
        NumericClass::Uint16
    };
    let exact_zero_error = colours
        .iter()
        .enumerate()
        .all(|(d, c)| *c == map[of_distinct[d] as usize]);
    let x = if do_dither && !exact_zero_error {
        let dithered = super::conversion_b03::floyd_steinberg_indexed(e, &img, &map, 5, 8)?;
        TypedArray::from_reals(class, img.h, img.w, dithered.into_iter())?
    } else {
        TypedArray::from_reals(
            class,
            img.h,
            img.w,
            hits.iter().map(|&d| f64::from(of_distinct[d as usize])),
        )?
    };
    let mut values = vec![Value::Container(Array::Typed(x))];
    if count >= 2 {
        let k = map.len();
        e.preflight_elements(k.saturating_mul(3))?;
        let mut data = vec![0.; k * 3];
        for (r, c) in map.iter().enumerate() {
            for ch in 0..3 {
                data[ch * k + r] = c[ch];
            }
        }
        values.push(Value::Matrix(Matrix::from_column_vec(k, 3, data)?));
    }
    Ok(values)
}

fn target(v: &Value) -> Result<Target> {
    let dims = v.dims();
    let data = numbers(v).ok_or(
        "rgb2ind: the second argument must be a colour count n, a c-by-3 colormap or a tolerance",
    )?;
    if dims.len() == 2 && dims[1] == 3 && dims[0] >= 1 {
        let k = dims[0];
        if k as f64 > MAX_COLORS {
            return Err("rgb2ind: the colormap may have at most 65536 entries".into());
        }
        if data.iter().any(|x| !(0. ..=1.).contains(x)) {
            return Err("rgb2ind: colormap values must be in the range [0, 1]".into());
        }
        return Ok(Target::Map(
            (0..k)
                .map(|r| [data[r], data[k + r], data[2 * k + r]])
                .collect(),
        ));
    }
    if data.len() != 1 {
        return Err(
            "rgb2ind: the second argument must be a scalar n or tol, or a c-by-3 colormap".into(),
        );
    }
    let x = data[0];
    if x > 0. && x < 1. {
        Ok(Target::Tolerance(x))
    } else if (1. ..=MAX_COLORS).contains(&x) && x.fract() == 0. {
        Ok(Target::Count(x as usize))
    } else {
        Err("rgb2ind: n must be an integer from 1 to 65536 and tol must be between 0 and 1".into())
    }
}

/// Per-pixel distinct-colour ids (column-major), the distinct keys and their
/// pixel counts.
fn distinct(e: &Engine, img: &Img, top: Option<f64>) -> Result<(Vec<u32>, Vec<Key>, Vec<u64>)> {
    let n = img.plane_len();
    admit("rgb2ind", img.h, img.w, 1)?;
    // Upper bound before building the distinct-colour table: 24 x 8-byte units (192 B/px)
    // covers hits (4 B) + HashMap bucket/control/2x growth peak (~128 B) + keys (24 B) +
    // counts (8 B) + colours (24 B) when all pixels have distinct colours.
    e.preflight_elements(n.saturating_mul(24))?;
    let (r, g, b) = (img.plane(0), img.plane(1), img.plane(2));
    let key = |v: f64| -> Result<u64> {
        match top {
            Some(_) => Ok(v as u64),
            None if !(0. ..=1.).contains(&v) => {
                Err("rgb2ind: double and single RGB values must be in [0, 1] without NaN".into())
            }
            // + 0. turns -0.0 into +0.0 so both hash identically.
            None => Ok((v + 0.).to_bits()),
        }
    };
    let mut ids: KeyMap<u32> = KeyMap::default();
    let mut keys = Vec::new();
    let mut counts: Vec<u64> = Vec::new();
    let mut hits = Vec::new();
    hits.try_reserve_exact(n)
        .map_err(|_| "rgb2ind: unable to allocate the index image")?;
    let mut last: Option<(Key, u32)> = None;
    for i in 0..n {
        poll(e, i)?;
        let k = (key(r[i])?, key(g[i])?, key(b[i])?);
        let id = match last {
            Some((lk, id)) if lk == k => id,
            _ => {
                let id = *ids.entry(k).or_insert_with(|| {
                    keys.push(k);
                    counts.push(0);
                    (keys.len() - 1) as u32
                });
                last = Some((k, id));
                id
            }
        };
        counts[id as usize] += 1;
        hits.push(id);
    }
    Ok((hits, keys, counts))
}

/// Index of the nearest map entry (squared Euclidean distance, first on ties).
fn nearest(c: &[f64; 3], map: &[[f64; 3]]) -> u32 {
    let mut best = 0;
    let mut best_d = f64::INFINITY;
    for (j, m) in map.iter().enumerate() {
        let d = (c[0] - m[0]).powi(2) + (c[1] - m[1]).powi(2) + (c[2] - m[2]).powi(2);
        if d < best_d {
            best_d = d;
            best = j;
        }
    }
    best as u32
}

fn nearest_all(e: &Engine, colours: &[[f64; 3]], map: &[[f64; 3]]) -> Result<Vec<u32>> {
    // Poll at most every 2^16 (<= 1e6) distance evaluations.
    let step = ((1usize << 16) / map.len().max(1)).max(1);
    let mut out = Vec::with_capacity(colours.len());
    for (i, c) in colours.iter().enumerate() {
        if i.is_multiple_of(step) {
            cancelled(&e.cancel)?;
        }
        out.push(nearest(c, map));
    }
    Ok(out)
}

/// A minimum-variance box: `order[start..end]` and its weighted squared error.
struct Cut {
    start: usize,
    end: usize,
    sse: f64,
    seq: usize,
}

impl PartialEq for Cut {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Cut {}
impl PartialOrd for Cut {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Cut {
    /// Largest squared error first; the older box first on ties (deterministic).
    fn cmp(&self, other: &Self) -> Ordering {
        self.sse
            .total_cmp(&other.sse)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

/// Weighted sums of a box in `order` sequence: (weight, sum of w*c).
fn moments(colours: &[[f64; 3]], counts: &[u64], members: &[u32]) -> (f64, [f64; 3]) {
    let mut w = 0.;
    let mut s = [0.; 3];
    for &d in members {
        let c = counts[d as usize] as f64;
        w += c;
        for ch in 0..3 {
            s[ch] += c * colours[d as usize][ch];
        }
    }
    (w, s)
}

fn make_cut(
    colours: &[[f64; 3]],
    counts: &[u64],
    order: &[u32],
    start: usize,
    end: usize,
    seq: usize,
) -> Cut {
    let members = &order[start..end];
    let sse = if members.len() < 2 {
        -1.
    } else {
        let (w, s) = moments(colours, counts, members);
        let mean = s.map(|v| v / w);
        let mut sse = 0.;
        for &d in members {
            let c = colours[d as usize];
            let q = (c[0] - mean[0]) * (c[0] - mean[0])
                + (c[1] - mean[1]) * (c[1] - mean[1])
                + (c[2] - mean[2]) * (c[2] - mean[2]);
            sse += counts[d as usize] as f64 * q;
        }
        sse
    };
    Cut {
        start,
        end,
        sse,
        seq,
    }
}

/// Sorts `segment` by channel `axis`, then by distinct-colour id.
fn sort_axis(colours: &[[f64; 3]], segment: &mut [u32], axis: usize) {
    segment.sort_unstable_by(|&p, &q| {
        colours[p as usize][axis]
            .total_cmp(&colours[q as usize][axis])
            .then(p.cmp(&q))
    });
}

/// Best variance-reducing plane for `segment`: (score, axis, split). The
/// score |S_left|^2/W_left + |S_right|^2/W_right is maximal exactly where
/// the summed within-box squared error of the two halves is minimal.
fn best_split(
    colours: &[[f64; 3]],
    counts: &[u64],
    segment: &mut [u32],
) -> Option<(f64, usize, usize)> {
    let mut best: Option<(f64, usize, usize)> = None;
    for axis in 0..3 {
        sort_axis(colours, segment, axis);
        let (total_w, total_s) = moments(colours, counts, segment);
        let mut w = 0.;
        let mut s = [0.; 3];
        for j in 0..segment.len() - 1 {
            let d = segment[j] as usize;
            let c = counts[d] as f64;
            w += c;
            for ch in 0..3 {
                s[ch] += c * colours[d][ch];
            }
            // Cut only between different values so the plane separates the axis.
            if colours[d][axis] == colours[segment[j + 1] as usize][axis] {
                continue;
            }
            let r = [total_s[0] - s[0], total_s[1] - s[1], total_s[2] - s[2]];
            let rw = total_w - w;
            let score = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]) / w
                + (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]) / rw;
            if best.is_none_or(|(b, _, _)| score > b) {
                best = Some((score, axis, j + 1));
            }
        }
    }
    best
}

/// Minimum variance quantization to at most `n` palette entries (greedy
/// variance-based cuts after X. Wu, "Efficient Statistical Computations for
/// Optimal Color Quantization", Graphics Gems II, 1991, on the exact distinct
/// colours instead of a 32-level histogram): the box with the largest
/// pixel-weighted squared error is cut by the axis-aligned plane that
/// minimizes the summed squared error of the two halves, until there are n
/// boxes; each entry is the pixel-weighted mean of its box. `colours` are in
/// the class's integer levels (or [0, 1] for floating classes); `top` maps
/// the means back to [0, 1].
fn minimum_variance(
    e: &Engine,
    colours: &[[f64; 3]],
    counts: &[u64],
    n: usize,
    top: f64,
) -> Result<Vec<[f64; 3]>> {
    let mut order: Vec<u32> = (0..colours.len() as u32).collect();
    let mut heap = BinaryHeap::new();
    let mut done = Vec::new();
    let mut seq = 0;
    heap.push(make_cut(colours, counts, &order, 0, order.len(), seq));
    while heap.len() + done.len() < n {
        cancelled(&e.cancel)?;
        let Some(cut) = heap.pop() else { break };
        let segment = &mut order[cut.start..cut.end];
        let split = if cut.sse > 0. {
            best_split(colours, counts, segment)
        } else {
            None
        };
        let Some((_, axis, split)) = split else {
            done.push(cut);
            continue;
        };
        sort_axis(colours, segment, axis);
        let at = cut.start + split;
        seq += 1;
        heap.push(make_cut(colours, counts, &order, cut.start, at, seq));
        seq += 1;
        heap.push(make_cut(colours, counts, &order, at, cut.end, seq));
    }
    let mut cuts: Vec<Cut> = done.into_iter().chain(heap).collect();
    cuts.sort_unstable_by_key(|c| c.start);
    let mut map = Vec::with_capacity(cuts.len());
    for (b, cut) in cuts.iter().enumerate() {
        if b % 256 == 0 {
            cancelled(&e.cancel)?;
        }
        let (w, s) = moments(colours, counts, &order[cut.start..cut.end]);
        map.push(s.map(|v| (v / w / top).clamp(0., 1.)));
    }
    Ok(map)
}

/// Uniform quantization to floor(1/tol)+1 levels per channel.
fn uniform(e: &Engine, colours: &[[f64; 3]], tol: f64) -> Result<(Vec<[f64; 3]>, Vec<u32>)> {
    let q = (1. / tol).floor();
    let levels_count = q + 1.;
    if !q.is_finite() || !levels_count.is_finite() || levels_count >= u64::MAX as f64 {
        return Err("rgb2ind: tolerance level count is too large or non-finite".into());
    }
    let mut levels = Vec::with_capacity(colours.len());
    for (i, c) in colours.iter().enumerate() {
        poll(e, i)?;
        let l = c.map(|v| (v * q).round() as u64);
        levels.push((l[0], l[1], l[2]));
    }
    let mut used = levels.clone();
    used.sort_unstable();
    used.dedup();
    if used.len() > MAX_COLORS as usize {
        return Err("rgb2ind: tolerance produces more than 65536 colours".into());
    }
    let rank: KeyMap<u32> = used
        .iter()
        .enumerate()
        .map(|(i, &k)| (k, i as u32))
        .collect();
    let map = used
        .iter()
        .map(|&(r, g, b)| [r as f64 / q, g as f64 / q, b as f64 / q])
        .collect();
    Ok((map, levels.iter().map(|k| rank[k]).collect()))
}

#[cfg(test)]
mod tests {
    use super::super::tests::cancel_at;
    use super::*;

    #[test]
    fn tolerance_rejects_overflow_and_over_65536_used_entries() {
        let mut e = Engine::default();
        // 65536 distinct colours accepted with tol = 1/65535.
        e.execute("RGB = cat(3, (0:65535)/65535, zeros(1, 65536), zeros(1, 65536)); [X, map] = rgb2ind(RGB, 1/65535); n = size(map, 1);")
            .unwrap();
        assert_eq!(e.variables["n"].data(), &[65536.]);

        // 65537 distinct colours rejected right after dedup.
        let err = e
            .execute("RGB = cat(3, (0:65536)/65536, zeros(1, 65537), zeros(1, 65537)); rgb2ind(RGB, 1/65536);")
            .unwrap_err()
            .to_string();
        assert!(err.contains("65536"), "{err}");

        // Non-finite or u64-saturating level counts rejected.
        for tol in ["1e-308", "1e-20"] {
            let err = e
                .execute(&format!("rgb2ind(zeros(2, 2, 3), {tol});"))
                .unwrap_err()
                .to_string();
            assert!(err.contains("level count"), "{tol}: {err}");
        }
    }

    #[test]
    fn rgb2ind_polls_cancellation_during_pixel_scan() {
        let mut e = Engine::default();
        e.execute("RGB = zeros(300, 300, 3);").unwrap();
        let _guard = cancel_at(&e.cancel, 1);
        let err = e.execute("rgb2ind(RGB, 16);").unwrap_err().to_string();
        assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
    }

    #[test]
    fn rgb2ind_quantizes_over_n_colors_deterministically_and_rejects_bad_range() {
        let mut e = Engine::default();
        e.execute("idx = (0:999)'; R = reshape(mod(idx * 37, 256), 25, 40); G = reshape(mod(idx * 73, 256), 25, 40); B = reshape(mod(idx * 139, 256), 25, 40); RGB = uint8(cat(3, R, G, B));").unwrap();
        e.execute("[X1, m1] = rgb2ind(RGB, 256); [X2, m2] = rgb2ind(RGB, 256);")
            .unwrap();
        e.execute("nrows = size(m1, 1); eqx = double(isequal(X1, X2)); eqm = double(isequal(m1, m2)); lo = min(double(X1(:))); hi = max(double(X1(:)));").unwrap();
        let nrows = e.variables["nrows"].data()[0];
        assert!((1. ..=256.).contains(&nrows), "nrows={nrows}");
        assert_eq!(e.variables["eqx"].data(), &[1.]);
        assert_eq!(e.variables["eqm"].data(), &[1.]);
        assert!(e.variables["lo"].data()[0] >= 0.);
        assert!(e.variables["hi"].data()[0] < nrows);

        for bad in [
            "rgb2ind(cat(3, -0.1, 0, 0), 4);",
            "rgb2ind(cat(3, 1.1, 0, 0), 4);",
            "rgb2ind(cat(3, NaN, 0, 0), 4);",
            "rgb2ind(single(cat(3, 2, 0, 0)), 4);",
        ] {
            let err = e.execute(bad).unwrap_err().to_string();
            assert!(err.contains("[0, 1]"), "{bad}: {err}");
        }
    }

    #[test]
    fn rgb2ind_preflights_distinct_colour_table_before_allocating() {
        let mut e = Engine::default();
        e.execute("RGB = uint8(zeros(200, 200, 3));").unwrap();
        // 1 MiB = 131,072 8-byte units; 40,000 pixels * 12 units/px = 480,000 > 131,072.
        e.limits.memory_bytes = 1024 * 1024;
        let err = e.execute("rgb2ind(RGB, 16);").unwrap_err().to_string();
        assert!(
            err.to_ascii_lowercase().contains("memory")
                || err.to_ascii_lowercase().contains("limit"),
            "{err}"
        );
    }

    #[test]
    fn rgb2ind_nearest_mapping_always_picks_closest_palette_entry() {
        let mut e = Engine::default();
        e.execute(
            "idx = (0:299)'; R = reshape(mod(idx * 41, 256), 15, 20); \
             G = reshape(mod(idx * 89, 256), 15, 20); B = reshape(mod(idx * 151, 256), 15, 20); \
             RGB = uint8(cat(3, R, G, B)); [X, map] = rgb2ind(RGB, 16, 'nodither'); Xd = double(X);",
        )
        .unwrap();
        // Verify every pixel's assigned index is a true nearest neighbour in `map`.
        let r = e.variables["R"].data();
        let g = e.variables["G"].data();
        let b = e.variables["B"].data();
        let xd = e.variables["Xd"].data();
        let map_m = &e.variables["map"];
        let k = map_m.rows();
        let md = map_m.data();
        let map_rgb: Vec<[f64; 3]> = (0..k)
            .map(|row| [md[row], md[k + row], md[2 * k + row]])
            .collect();
        for i in 0..r.len() {
            let c = [r[i] / 255., g[i] / 255., b[i] / 255.];
            let got = xd[i] as usize;
            let expected = nearest(&c, &map_rgb) as usize;
            assert_eq!(got, expected, "pixel {i} did not get nearest palette entry");
        }
    }

    #[test]
    fn rgb2ind_polls_cancellation_in_map_form_and_minimum_variance() {
        let mut e = Engine::default();
        // Map form: 100 distinct colours x 2048 map entries -> nearest_all polls every 32 colours.
        e.execute(
            "idx = (0:99)'; RGB = uint8(cat(3, idx, mod(idx*3, 256), mod(idx*7, 256))); \
             cmap = repmat(linspace(0, 1, 2048)', 1, 3);",
        )
        .unwrap();
        {
            let _guard = cancel_at(&e.cancel, 3);
            let err = e.execute("rgb2ind(RGB, cmap);").unwrap_err().to_string();
            assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
        }
        // Minimum-variance splits: 200 distinct colours -> 64 colours polls between splits.
        let mut e2 = Engine::default();
        e2.execute(
            "idx2 = (0:199)'; RGB2 = uint8(cat(3, idx2, mod(idx2*5, 256), mod(idx2*11, 256)));",
        )
        .unwrap();
        {
            let _guard = cancel_at(&e2.cancel, 5);
            let err = e2.execute("rgb2ind(RGB2, 64);").unwrap_err().to_string();
            assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
        }
    }
}
