//! Exact s-t minimum cut (max-flow) and `lazysnapping`.
//!
//! Clean room: documented behaviour of `lazysnapping` (signatures, seed forms,
//! Connectivity and EdgeWeightScaleFactor name-values, logical output) and
//! published methods:
//! - Boykov & Kolmogorov, "An experimental comparison of min-cut/max-flow
//!   algorithms for energy minimization in vision", IEEE PAMI 26(9), 2004
//!   (two search trees, augmentation, orphan adoption).  Used here without the
//!   distance heuristic; the final source side is the set of nodes reachable
//!   from the source in the residual graph (the minimal minimum-cut side).
//! - Li, Sun, Tang & Shum, "Lazy Snapping", ACM SIGGRAPH 2004: graph nodes are
//!   the regions of a pre-segmentation, data term E1(x=1) = dF / (dF + dB),
//!   E1(x=0) = dB / (dF + dB) with dF, dB the distance of the region colour to
//!   the nearest foreground / background seed colour centre; seeds are hard
//!   constraints.  Our smoothness weight between adjacent regions (any pixel
//!   pair under the connectivity) is exp(-|Ci - Cj|^2 / lambda), colours on
//!   the 0..255 scale, lambda = EdgeWeightScaleFactor (default 500): a larger
//!   factor makes neighbours more likely to share a label, as documented.
//!   (Weights of lambda * exp(...) were tried first; they swamp the data term,
//!   which is at most 1, so segmentation degenerates to seed growing.)
//!
//! The max-flow API (`FlowGraph`) is pub(crate) so other graph-cut functions can
//! build on it; `st_min_cut` is a #[doc(hidden)] hook for integration tests.
use super::{Cx, Img, Kind, check_elements, image, numbers, scalar, text_of, value};
use crate::Result;
use crate::engine::Value;
use std::collections::VecDeque;

// ---------------------------------------------------------------- max-flow --

/// A graph of `n` nodes with source/sink terminal capacities and pairs of
/// opposite arcs between nodes.  Capacities are non-negative f64.
#[derive(Clone, Debug, Default)]
pub(crate) struct FlowGraph {
    source: Vec<f64>,
    sink: Vec<f64>,
    arcs: Vec<(usize, usize, f64, f64)>,
}

/// Result of `FlowGraph::solve`.
#[derive(Clone, Debug)]
pub(crate) struct Cut {
    /// Nodes on the source side of the minimum cut (minimal such set).
    pub(crate) source_side: Vec<bool>,
    /// Maximum flow value = minimum cut capacity.
    pub(crate) flow: f64,
}

const FREE: u8 = 0;
const S: u8 = 1;
const T: u8 = 2;
const TERMINAL: usize = usize::MAX;
const ORPHAN: usize = usize::MAX - 1;
const NONE: usize = usize::MAX - 2;

impl FlowGraph {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            source: vec![0.; n],
            sink: vec![0.; n],
            arcs: Vec::new(),
        }
    }
    pub(crate) fn nodes(&self) -> usize {
        self.source.len()
    }
    /// Adds capacity from the source to `i` and from `i` to the sink.
    pub(crate) fn add_terminal(&mut self, i: usize, to_source: f64, to_sink: f64) {
        self.source[i] += to_source;
        self.sink[i] += to_sink;
    }
    /// Undirected edge of weight `w` between `i` and `j`.
    pub(crate) fn add_edge(&mut self, i: usize, j: usize, w: f64) {
        self.add_arcs(i, j, w, w);
    }
    /// Arc i -> j of capacity `cij` and arc j -> i of capacity `cji`.
    pub(crate) fn add_arcs(&mut self, i: usize, j: usize, cij: f64, cji: f64) {
        self.arcs.push((i, j, cij, cji));
    }

    /// Maximum flow / minimum cut.  `poll` is called with a growing counter so
    /// the caller can cancel long runs.
    pub(crate) fn solve(&self, poll: &mut dyn FnMut(usize) -> Result<()>) -> Result<Cut> {
        let n = self.nodes();
        let bad = |c: f64| c.is_nan() || c < 0.;
        if self.source.iter().chain(&self.sink).any(|&c| bad(c)) {
            return Err("terminal capacities must be non-negative".into());
        }
        // Compressed adjacency; arc a and rev[a] are opposite.
        let mut first = vec![0usize; n + 1];
        for &(i, j, cij, cji) in &self.arcs {
            if i >= n || j >= n {
                return Err("edge node index out of range".into());
            }
            if bad(cij) || bad(cji) {
                return Err("edge capacities must be non-negative".into());
            }
            if i != j {
                first[i + 1] += 1;
                first[j + 1] += 1;
            }
        }
        for i in 0..n {
            first[i + 1] += first[i];
        }
        let m = first[n];
        let mut head = vec![0usize; m];
        let mut cap = vec![0f64; m];
        let mut rev = vec![0usize; m];
        let mut fill = first.clone();
        for &(i, j, cij, cji) in &self.arcs {
            if i == j {
                continue;
            }
            let (a, b) = (fill[i], fill[j]);
            fill[i] += 1;
            fill[j] += 1;
            head[a] = j;
            cap[a] = cij;
            rev[a] = b;
            head[b] = i;
            cap[b] = cji;
            rev[b] = a;
        }
        // Residuals at or below `tol` count as saturated (float leftovers of
        // subtracting equal sums in a different order).
        let scale = self
            .source
            .iter()
            .chain(&self.sink)
            .copied()
            .chain(self.arcs.iter().flat_map(|a| [a.2, a.3]))
            .filter(|c| c.is_finite())
            .fold(0f64, f64::max);
        let tol = scale * 1e-12;
        // Net terminal residual: > 0 towards the source tree, < 0 towards the sink.
        let mut flow = 0.;
        let mut tr = vec![0f64; n];
        let mut tree = vec![FREE; n];
        let mut parent = vec![NONE; n];
        let mut queued = vec![false; n];
        let mut active = VecDeque::new();
        for i in 0..n {
            let (s, t) = (self.source[i], self.sink[i]);
            if s.is_infinite() && t.is_infinite() {
                return Err("a node has infinite capacity to both terminals".into());
            }
            flow += s.min(t);
            tr[i] = if s >= t { s - t } else { -(t - s) };
            if tr[i].abs() > tol {
                tree[i] = if tr[i] > 0. { S } else { T };
                parent[i] = TERMINAL;
                queued[i] = true;
                active.push_back(i);
            }
        }
        let mut orphans: Vec<usize> = Vec::new();
        // Nodes whose path to a terminal was checked in adoption stage `time`.
        let mut stamp = vec![0usize; n];
        let mut time = 0usize;
        let mut steps = 0usize;
        loop {
            // Growth: find an arc from the source tree to the sink tree.
            let mut found = None;
            while let Some(&p) = active.front() {
                poll(steps)?;
                steps += 1;
                if tree[p] != FREE {
                    let tp = tree[p];
                    for a in first[p]..first[p + 1] {
                        let q = head[a];
                        let open = if tp == S { cap[a] } else { cap[rev[a]] };
                        if open <= tol {
                            continue;
                        }
                        if tree[q] == FREE {
                            tree[q] = tp;
                            parent[q] = rev[a];
                            if !queued[q] {
                                queued[q] = true;
                                active.push_back(q);
                            }
                        } else if tree[q] != tp {
                            found = Some(if tp == S { a } else { rev[a] });
                            break;
                        }
                    }
                    if found.is_some() {
                        break;
                    }
                }
                active.pop_front();
                queued[p] = false;
            }
            let Some(bridge) = found else { break };
            // Augmentation along source root -> s_node -> t_node -> sink root.
            let s_node = head[rev[bridge]];
            let t_node = head[bridge];
            let mut b = cap[bridge];
            let mut i = s_node;
            while parent[i] != TERMINAL {
                let e = parent[i];
                b = b.min(cap[rev[e]]);
                i = head[e];
            }
            b = b.min(tr[i]);
            let mut i = t_node;
            while parent[i] != TERMINAL {
                let e = parent[i];
                b = b.min(cap[e]);
                i = head[e];
            }
            b = b.min(-tr[i]);
            if !b.is_finite() {
                return Err("an infinite-capacity path joins the terminals".into());
            }
            cap[bridge] -= b;
            cap[rev[bridge]] += b;
            let mut i = s_node;
            loop {
                let e = parent[i];
                if e == TERMINAL {
                    tr[i] -= b;
                    if tr[i] <= tol {
                        tr[i] = 0.;
                        parent[i] = ORPHAN;
                        orphans.push(i);
                    }
                    break;
                }
                let up = head[e];
                cap[rev[e]] -= b;
                cap[e] += b;
                if cap[rev[e]] <= tol {
                    cap[rev[e]] = 0.;
                    parent[i] = ORPHAN;
                    orphans.push(i);
                }
                i = up;
            }
            let mut i = t_node;
            loop {
                let e = parent[i];
                if e == TERMINAL {
                    tr[i] += b;
                    if tr[i] >= -tol {
                        tr[i] = 0.;
                        parent[i] = ORPHAN;
                        orphans.push(i);
                    }
                    break;
                }
                let up = head[e];
                cap[e] -= b;
                cap[rev[e]] += b;
                if cap[e] <= tol {
                    cap[e] = 0.;
                    parent[i] = ORPHAN;
                    orphans.push(i);
                }
                i = up;
            }
            flow += b;
            // Adoption.
            time += 1;
            while let Some(p) = orphans.pop() {
                poll(steps)?;
                steps += 1;
                let tp = tree[p];
                let mut adopted = None;
                for a in first[p]..first[p + 1] {
                    let q = head[a];
                    if tree[q] != tp {
                        continue;
                    }
                    let open = if tp == S { cap[rev[a]] } else { cap[a] };
                    if open <= tol {
                        continue;
                    }
                    // Does q still reach its terminal without passing an orphan?
                    let mut j = q;
                    let ok = loop {
                        if stamp[j] == time {
                            break true;
                        }
                        match parent[j] {
                            TERMINAL => break true,
                            ORPHAN | NONE => break false,
                            e => j = head[e],
                        }
                    };
                    if ok {
                        let mut j = q;
                        while stamp[j] != time {
                            stamp[j] = time;
                            match parent[j] {
                                TERMINAL => break,
                                e => j = head[e],
                            }
                        }
                        adopted = Some(a);
                        break;
                    }
                }
                if let Some(a) = adopted {
                    parent[p] = a;
                    continue;
                }
                for a in first[p]..first[p + 1] {
                    let q = head[a];
                    if tree[q] != tp {
                        continue;
                    }
                    let open = if tp == S { cap[rev[a]] } else { cap[a] };
                    if open > tol && !queued[q] {
                        queued[q] = true;
                        active.push_back(q);
                    }
                    let e = parent[q];
                    if e != TERMINAL && e != ORPHAN && e != NONE && head[e] == p {
                        parent[q] = ORPHAN;
                        orphans.push(q);
                    }
                }
                tree[p] = FREE;
                parent[p] = NONE;
            }
        }
        // Minimal source side: reachable from the source in the residual graph.
        let mut side = vec![false; n];
        let mut stack: Vec<usize> = (0..n).filter(|&i| tr[i] > tol).collect();
        for &i in &stack {
            side[i] = true;
        }
        while let Some(p) = stack.pop() {
            for a in first[p]..first[p + 1] {
                let q = head[a];
                if !side[q] && cap[a] > tol {
                    side[q] = true;
                    stack.push(q);
                }
            }
        }
        Ok(Cut {
            source_side: side,
            flow,
        })
    }
}

/// Test hook: minimum s-t cut of `n` inner nodes with terminal capacities
/// `source[i]` (s -> i), `sink[i]` (i -> t) and arcs (i, j, cap i->j, cap j->i).
/// Returns the source-side mask and the flow value.
#[doc(hidden)]
pub fn st_min_cut(
    source: &[f64],
    sink: &[f64],
    arcs: &[(usize, usize, f64, f64)],
) -> Result<(Vec<bool>, f64)> {
    if source.len() != sink.len() {
        return Err("source and sink capacity vectors differ in length".into());
    }
    let mut g = FlowGraph::new(source.len());
    for i in 0..source.len() {
        g.add_terminal(i, source[i], sink[i]);
    }
    for &(i, j, cij, cji) in arcs {
        g.add_arcs(i, j, cij, cji);
    }
    let cut = g.solve(&mut |_| Ok(()))?;
    Ok((cut.source_side, cut.flow))
}

// ------------------------------------------------------------ lazysnapping --

/// Largest number of seed colour centres per side (Li et al. use 64 k-means clusters).
const MAX_CENTRES: usize = 64;

/// `BW = lazysnapping(A, L, foremask, backmask, Name, Value)` (masks or linear indices).
// index drives role, graph nodes and seed distances
#[allow(clippy::needless_range_loop)]
pub(super) fn lazysnapping(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() < 4 || !args.len().is_multiple_of(2) {
        return cx.err(
            "expected lazysnapping(A, L, foremask, backmask) or lazysnapping(A, L, foreind, backind) with Name, Value pairs",
        );
    }
    let a: Img = image(cx, &args[0])?;
    let l: Img = image(cx, &args[1])?;
    let volume = l.dims.len() == 3;
    if l.dims.len() > 3 {
        return cx.err("L must be a 2-D label matrix or a 3-D label volume");
    }
    let channels = if a.dims == l.dims {
        1
    } else if a.dims.len() == l.dims.len() + 1
        && a.dims[..l.dims.len()] == l.dims[..]
        && a.dims[l.dims.len()] == 3
    {
        3
    } else {
        return cx.err(format!(
            "L must be the same size as the first {} dimensions of A",
            l.dims.len()
        ));
    };
    if a.data.iter().any(|v| !v.is_finite()) {
        return cx.err("A must contain finite values");
    }
    let n = l.len();
    if n == 0 {
        return cx.err("A and L must not be empty");
    }
    if l.data
        .iter()
        .any(|&v| !v.is_finite() || v < 0. || v.fract() != 0.)
    {
        return cx.err("L must contain nonnegative integer labels");
    }
    // Name-value options.
    let mut conn = if volume { 26 } else { 8 };
    let mut lambda = 500.;
    for pair in args[4..].as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "connectivity" => {
                let c = scalar(cx, &pair[1], "Connectivity")?;
                let ok = if volume {
                    [6., 18., 26.].contains(&c)
                } else {
                    [4., 8.].contains(&c)
                };
                if !ok {
                    return cx.err(if volume {
                        "Connectivity must be 6, 18 or 26 for a volume"
                    } else {
                        "Connectivity must be 4 or 8 for a 2-D image"
                    });
                }
                conn = c as usize;
            }
            "edgeweightscalefactor" => {
                lambda = scalar(cx, &pair[1], "EdgeWeightScaleFactor")?;
                if !(lambda.is_finite() && lambda > 0.) {
                    return cx.err("EdgeWeightScaleFactor must be a positive finite scalar");
                }
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    // Labels -> graph nodes (label 0 is not a node and stays background).
    let max_label = l.data.iter().copied().fold(0., f64::max);
    if max_label > cx.max_elements as f64 {
        return cx.err(format!(
            "label values above {} are not supported",
            cx.max_elements
        ));
    }
    check_elements(cx, max_label as usize + 1)?;
    let mut node_of = vec![usize::MAX; max_label as usize + 1];
    let mut nodes = 0usize;
    for &v in &l.data {
        let k = v as usize;
        if k > 0 && node_of[k] == usize::MAX {
            node_of[k] = nodes;
            nodes += 1;
        }
    }
    let node = |i: usize| -> Option<usize> {
        let k = l.data[i] as usize;
        (k > 0).then(|| node_of[k])
    };
    // Mean colour of each node, colours scaled to [0, 1] by the class range.
    let (low, width) = a.kind.range();
    let mut colour = vec![0f64; nodes * channels];
    let mut size = vec![0usize; nodes];
    for i in 0..n {
        cx.poll(i)?;
        if let Some(k) = node(i) {
            size[k] += 1;
            for c in 0..channels {
                colour[k * channels + c] += (a.data[i + c * n] - low) / width;
            }
        }
    }
    for k in 0..nodes {
        for c in 0..channels {
            colour[k * channels + c] /= size[k] as f64;
        }
    }
    // Seeds.
    let fore = seeds(cx, &args[2], &l, "foreground")?;
    let back = seeds(cx, &args[3], &l, "background")?;
    let mut role = vec![0u8; nodes]; // 1 foreground seed, 2 background seed
    for (pixels, bit) in [(&fore, 1u8), (&back, 2u8)] {
        for &i in pixels {
            if let Some(k) = node(i) {
                role[k] |= bit;
            }
        }
    }
    if let Some(k) = role.iter().position(|&r| r == 3) {
        let label = node_of.iter().position(|&m| m == k).unwrap_or(0);
        return cx.err(format!(
            "foreground and background seeds overlap in label {label}"
        ));
    }
    if !role.contains(&1) {
        return cx.err("the foreground seeds select no labelled pixel");
    }
    if !role.contains(&2) {
        return cx.err("the background seeds select no labelled pixel");
    }
    // Adjacent node pairs under the pixel connectivity.
    let dims = [l.rows(), l.cols(), l.planes()];
    let offsets = forward_offsets(conn);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for z in 0..dims[2] {
        for x in 0..dims[1] {
            for y in 0..dims[0] {
                let i = y + dims[0] * (x + dims[1] * z);
                cx.poll(i)?;
                let Some(ki) = node(i) else { continue };
                for &(dy, dx, dz) in &offsets {
                    let (yy, xx, zz) = (y as isize + dy, x as isize + dx, z as isize + dz);
                    if yy < 0
                        || xx < 0
                        || zz < 0
                        || yy as usize >= dims[0]
                        || xx as usize >= dims[1]
                        || zz as usize >= dims[2]
                    {
                        continue;
                    }
                    let j = yy as usize + dims[0] * (xx as usize + dims[1] * zz as usize);
                    if let Some(kj) = node(j)
                        && kj != ki
                    {
                        pairs.push((ki.min(kj), ki.max(kj)));
                        check_elements(cx, 2 * pairs.len())?;
                    }
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let dist2 = |p: usize, q: &[f64]| -> f64 {
        (0..channels)
            .map(|c| (colour[p * channels + c] - q[c]).powi(2))
            .sum()
    };
    let d2: Vec<f64> = pairs
        .iter()
        .map(|&(p, q)| dist2(p, &colour[q * channels..(q + 1) * channels]))
        .collect();
    // Colours are in [0, 1]; the edge weight uses the 0..255 scale.
    let weights: Vec<f64> = d2
        .iter()
        .map(|&d| (-d * 255. * 255. / lambda).exp())
        .collect();
    // Data term: distance to the nearest seed colour centre of each side.
    let centres = |bit: u8| -> Result<Vec<f64>> {
        let picked: Vec<usize> = (0..nodes).filter(|&k| role[k] == bit).collect();
        let points: Vec<f64> = picked
            .iter()
            .flat_map(|&k| colour[k * channels..(k + 1) * channels].iter().copied())
            .collect();
        kmeans(cx, &points, channels, MAX_CENTRES)
    };
    let (fc, bc) = (centres(1)?, centres(2)?);
    let nearest = |k: usize, cs: &[f64]| -> f64 {
        cs.chunks_exact(channels)
            .map(|c| dist2(k, c).sqrt())
            .fold(f64::INFINITY, f64::min)
    };
    let hard = 1. + weights.iter().sum::<f64>() * 2.;
    let mut g = FlowGraph::new(nodes);
    for k in 0..nodes {
        cx.poll(k)?;
        match role[k] {
            1 => g.add_terminal(k, hard, 0.),
            2 => g.add_terminal(k, 0., hard),
            _ => {
                let (df, db) = (nearest(k, &fc), nearest(k, &bc));
                let (e_fore, e_back) = if df + db > 0. {
                    (df / (df + db), db / (df + db))
                } else {
                    (0.5, 0.5)
                };
                // Cutting the source link labels k background (cost E1(0)).
                g.add_terminal(k, e_back, e_fore);
            }
        }
    }
    for (&(p, q), &w) in pairs.iter().zip(&weights) {
        g.add_edge(p, q, w);
    }
    let cut = g.solve(&mut |i| cx.poll(i))?;
    let bw: Vec<f64> = (0..n)
        .map(|i| f64::from(u8::from(node(i).is_some_and(|k| cut.source_side[k]))))
        .collect();
    value(cx, l.with(bw, Kind::Logical))
}

/// Seed pixels (0-based linear indices into L) from a mask the size of L or a
/// vector of 1-based linear indices.
fn seeds(cx: &Cx, v: &Value, l: &Img, what: &str) -> Result<Vec<usize>> {
    let n = l.len();
    let is_logical = matches!(v, Value::Logical(_));
    let s = image(cx, v).map_err(|_| {
        format!(
            "{}: {what} seeds must be a logical mask or numeric linear indices",
            cx.name
        )
    })?;
    let out: Vec<usize> = if s.dims == l.dims {
        s.data
            .iter()
            .enumerate()
            .filter(|&(_, &x)| x != 0.)
            .map(|(i, _)| i)
            .collect()
    } else if is_logical {
        return cx.err(format!("the {what} mask must be the same size as L"));
    } else {
        let idx = numbers(cx, v, what)?;
        let mut out = Vec::with_capacity(idx.len());
        for x in idx {
            if x.fract() != 0. || x < 1. || x > n as f64 {
                return cx.err(format!(
                    "{what} seed indices must be integers from 1 to {n} (numel(L))"
                ));
            }
            out.push(x as usize - 1);
        }
        out
    };
    if out.is_empty() {
        return cx.err(format!("no {what} seeds given"));
    }
    Ok(out)
}

/// Neighbour offsets (dy, dx, dz) with each neighbour pair listed once.
pub(super) fn forward_offsets(conn: usize) -> Vec<(isize, isize, isize)> {
    let mut out = Vec::new();
    for dz in -1isize..=1 {
        for dx in -1isize..=1 {
            for dy in -1isize..=1 {
                let order = (dz, dx, dy);
                if order <= (0, 0, 0) {
                    continue;
                }
                let nonzero = [dy, dx, dz].iter().filter(|&&d| d != 0).count();
                let keep = match conn {
                    4 | 8 if dz != 0 => false,
                    4 | 6 => nonzero == 1,
                    18 => nonzero <= 2,
                    _ => true,
                };
                if keep {
                    out.push((dy, dx, dz));
                }
            }
        }
    }
    out
}

/// Up to `k` cluster centres of `points` (rows of `dim` values): the points
/// themselves when there are at most `k` distinct ones, else Lloyd k-means
/// (20 iterations) started from `k` points evenly spaced in sorted order.
fn kmeans(cx: &Cx, points: &[f64], dim: usize, k: usize) -> Result<Vec<f64>> {
    let mut rows: Vec<&[f64]> = points.chunks_exact(dim).collect();
    rows.sort_by(|a, b| {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| x.total_cmp(y))
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.dedup();
    if rows.len() <= k {
        return Ok(rows.concat());
    }
    let m = rows.len();
    let mut centres: Vec<f64> = (0..k)
        .flat_map(|c| rows[c * (m - 1) / (k - 1)].to_vec())
        .collect();
    let d2 = |p: &[f64], c: &[f64]| -> f64 { p.iter().zip(c).map(|(a, b)| (a - b).powi(2)).sum() };
    let mut assign = vec![0usize; m];
    for _ in 0..20 {
        cx.check()?;
        for (r, p) in rows.iter().enumerate() {
            assign[r] = (0..k)
                .min_by(|&x, &y| {
                    d2(p, &centres[x * dim..(x + 1) * dim])
                        .total_cmp(&d2(p, &centres[y * dim..(y + 1) * dim]))
                })
                .unwrap_or(0);
        }
        let mut sum = vec![0f64; k * dim];
        let mut count = vec![0usize; k];
        for (r, p) in rows.iter().enumerate() {
            count[assign[r]] += 1;
            for c in 0..dim {
                sum[assign[r] * dim + c] += p[c];
            }
        }
        for j in 0..k {
            if count[j] > 0 {
                for c in 0..dim {
                    centres[j * dim + c] = sum[j * dim + c] / count[j] as f64;
                }
            }
        }
    }
    Ok(centres)
}
