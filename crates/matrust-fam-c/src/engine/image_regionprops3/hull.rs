//! Convex hull of a region's voxel centres (exact integer Quickhull,
//! Barber, Dobkin & Huhdanpaa 1996), its extreme vertices and the voxels
//! whose centres lie inside it (ConvexImage). Flat and collinear regions use
//! the 2-D hull in their plane.
use super::super::image_basic as basic;
use super::{BoxInfo, Engine};
use crate::Result;
use std::collections::{HashMap, HashSet};

/// Planes x cells evaluated for ConvexImage before the call is rejected.
const MAX_RASTER_WORK: u64 = 1 << 32;

pub(super) struct Convex {
    /// Extreme vertices as 1-based [x y z], ordered by linear voxel index.
    pub(super) vertices: Vec<[i64; 3]>,
    /// Box-local column-major mask of voxels whose centres are in the hull.
    pub(super) image: Vec<bool>,
    pub(super) volume: usize,
}

type P = [i64; 3];
type V = [i128; 3];

fn sub(a: P, b: P) -> V {
    [0, 1, 2].map(|k| i128::from(a[k]) - i128::from(b[k]))
}

fn cross(u: V, v: V) -> V {
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

fn dot(u: V, v: V) -> i128 {
    u[0] * v[0] + u[1] * v[1] + u[2] * v[2]
}

fn widen(p: P) -> V {
    p.map(i128::from)
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn reduce(n: V) -> V {
    let g = gcd(gcd(n[0], n[1]), n[2]);
    if g > 1 { n.map(|x| x / g) } else { n }
}

struct Face {
    v: [u32; 3],
    n: V,
    d: i128,
    outside: Vec<u32>,
    alive: bool,
}

impl Face {
    fn new(pts: &[P], v: [u32; 3]) -> Self {
        let [a, b, c] = v.map(|i| pts[i as usize]);
        let n = reduce(cross(sub(b, a), sub(c, a)));
        Face {
            v,
            n,
            d: dot(n, widen(a)),
            outside: Vec::new(),
            alive: true,
        }
    }
    fn dist(&self, p: P) -> i128 {
        dot(self.n, widen(p)) - self.d
    }
    fn edges(&self) -> [(u32, u32); 3] {
        let [a, b, c] = self.v;
        [(a, b), (b, c), (c, a)]
    }
}

/// Region voxels that can be hull vertices: extreme along every axis line.
fn candidates(size: [usize; 3], mask: &[bool]) -> Vec<P> {
    let [h, w, d] = size;
    let idx = |r: usize, c: usize, p: usize| r + h * (c + w * p);
    let mut keep = vec![[false; 3]; mask.len()];
    // axis 0: rows within (c, p); axis 1: cols within (r, p); axis 2: pages within (r, c)
    for p in 0..d {
        for c in 0..w {
            let line: Vec<usize> = (0..h).filter(|&r| mask[idx(r, c, p)]).collect();
            if let (Some(&a), Some(&b)) = (line.first(), line.last()) {
                keep[idx(a, c, p)][0] = true;
                keep[idx(b, c, p)][0] = true;
            }
        }
        for r in 0..h {
            let line: Vec<usize> = (0..w).filter(|&c| mask[idx(r, c, p)]).collect();
            if let (Some(&a), Some(&b)) = (line.first(), line.last()) {
                keep[idx(r, a, p)][1] = true;
                keep[idx(r, b, p)][1] = true;
            }
        }
    }
    for c in 0..w {
        for r in 0..h {
            let line: Vec<usize> = (0..d).filter(|&p| mask[idx(r, c, p)]).collect();
            if let (Some(&a), Some(&b)) = (line.first(), line.last()) {
                keep[idx(r, c, a)][2] = true;
                keep[idx(r, c, b)][2] = true;
            }
        }
    }
    let mut out = Vec::new();
    for p in 0..d {
        for c in 0..w {
            for r in 0..h {
                if keep[idx(r, c, p)] == [true; 3] {
                    // local [x y z]
                    out.push([c as i64, r as i64, p as i64]);
                }
            }
        }
    }
    out
}

pub(super) fn convex(e: &Engine, dims: [usize; 3], b: &BoxInfo, mask: &[bool]) -> Result<Convex> {
    let _ = dims;
    let pts = candidates(b.size, mask);
    let ext = [b.size[1] as i64, b.size[0] as i64, b.size[2] as i64];
    let (verts, image) = match initial(&pts) {
        Init::Full(simplex) => {
            let faces = quickhull(e, &pts, simplex)?;
            let verts = extreme(&pts, &faces);
            let image = raster3(e, &faces, ext)?;
            (verts, image)
        }
        Init::Point => (vec![pts[0]], mask.to_vec()),
        Init::Flat(normal) => flat(e, &pts, normal, ext)?,
    };
    let mut vertices: Vec<P> = verts;
    vertices.sort_by_key(|p| (p[2], p[0], p[1]));
    let vertices = vertices
        .into_iter()
        .map(|p| {
            [
                p[0] + b.min[1] as i64 + 1,
                p[1] + b.min[0] as i64 + 1,
                p[2] + b.min[2] as i64 + 1,
            ]
        })
        .collect();
    let volume = image.iter().filter(|&&x| x).count();
    Ok(Convex {
        vertices,
        image,
        volume,
    })
}

enum Init {
    Point,
    /// All points in one plane (or line) with this nonzero normal.
    Flat(V),
    Full([u32; 4]),
}

fn initial(pts: &[P]) -> Init {
    let argmax = |f: &dyn Fn(P) -> i128| -> (usize, i128) {
        let mut best = (0, -1);
        for (i, &p) in pts.iter().enumerate() {
            let v = f(p);
            if v > best.1 {
                best = (i, v);
            }
        }
        best
    };
    let i0 = (0..pts.len()).min_by_key(|&i| pts[i]).expect("non-empty");
    let p0 = pts[i0];
    let (i1, d1) = argmax(&|p| {
        let u = sub(p, p0);
        dot(u, u)
    });
    if d1 == 0 {
        return Init::Point;
    }
    let u = sub(pts[i1], p0);
    let (i2, d2) = argmax(&|p| {
        let c = cross(u, sub(p, p0));
        dot(c, c)
    });
    if d2 == 0 {
        // Collinear: any normal perpendicular to the line.
        let k = (0..3).min_by_key(|&k| u[k].abs()).expect("3 axes");
        let mut axis = [0i128; 3];
        axis[k] = 1;
        return Init::Flat(reduce(cross(u, axis)));
    }
    let n = cross(u, sub(pts[i2], p0));
    let (i3, d3) = argmax(&|p| dot(n, sub(p, p0)).abs());
    if d3 == 0 {
        return Init::Flat(reduce(n));
    }
    Init::Full([i0, i1, i2, i3].map(|i| i as u32))
}

fn quickhull(e: &Engine, pts: &[P], s: [u32; 4]) -> Result<Vec<Face>> {
    let mut faces: Vec<Face> = Vec::new();
    for skip in 0..4 {
        let mut v: Vec<u32> = (0..4).filter(|&k| k != skip).map(|k| s[k]).collect();
        let rest = pts[s[skip] as usize];
        let f = Face::new(pts, [v[0], v[1], v[2]]);
        if f.dist(rest) > 0 {
            v.swap(1, 2);
        }
        faces.push(Face::new(pts, [v[0], v[1], v[2]]));
    }
    let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        for ed in f.edges() {
            edges.insert(ed, i);
        }
    }
    for (i, &p) in pts.iter().enumerate() {
        if s.contains(&(i as u32)) {
            continue;
        }
        if let Some(f) = faces.iter_mut().find(|f| f.dist(p) > 0) {
            f.outside.push(i as u32);
        }
    }
    let mut pending: Vec<usize> = (0..4).collect();
    let mut stamp: Vec<u32> = vec![0; 4];
    let mut round = 0u32;
    while let Some(fi) = pending.pop() {
        if !faces[fi].alive || faces[fi].outside.is_empty() {
            continue;
        }
        round += 1;
        basic::poll(e, round as usize)?;
        let eye = *faces[fi]
            .outside
            .iter()
            .max_by_key(|&&i| faces[fi].dist(pts[i as usize]))
            .expect("non-empty");
        let ep = pts[eye as usize];
        let mut visible = vec![fi];
        stamp[fi] = round;
        let mut horizon: Vec<(u32, u32)> = Vec::new();
        let mut k = 0;
        while k < visible.len() {
            let g = visible[k];
            k += 1;
            for (a, bb) in faces[g].edges() {
                let h = edges[&(bb, a)];
                if stamp[h] == round {
                    continue;
                }
                if faces[h].dist(ep) > 0 {
                    stamp[h] = round;
                    visible.push(h);
                } else {
                    horizon.push((a, bb));
                }
            }
        }
        let mut orphans: Vec<u32> = Vec::new();
        for &g in &visible {
            let f = &mut faces[g];
            f.alive = false;
            orphans.append(&mut f.outside);
            for ed in f.edges() {
                edges.remove(&ed);
            }
        }
        let first = faces.len();
        for &(a, bb) in &horizon {
            let f = Face::new(pts, [a, bb, eye]);
            let id = faces.len();
            for ed in f.edges() {
                edges.insert(ed, id);
            }
            faces.push(f);
            stamp.push(0);
        }
        for i in orphans {
            if i == eye {
                continue;
            }
            let p = pts[i as usize];
            if let Some(f) = faces[first..].iter_mut().find(|f| f.dist(p) > 0) {
                f.outside.push(i);
            }
        }
        for (id, face) in faces.iter().enumerate().skip(first) {
            if !face.outside.is_empty() {
                pending.push(id);
            }
        }
    }
    faces.retain(|f| f.alive);
    Ok(faces)
}

/// Hull vertices whose incident facet normals span 3-D (true corners, not
/// points on a flat facet or along an edge).
fn extreme(pts: &[P], faces: &[Face]) -> Vec<P> {
    let mut normals: HashMap<u32, Vec<V>> = HashMap::new();
    for f in faces {
        for &v in &f.v {
            normals.entry(v).or_default().push(f.n);
        }
    }
    let mut out = Vec::new();
    for (v, ns) in normals {
        let n1 = ns[0];
        let Some(n2) = ns.iter().copied().find(|&n| cross(n1, n) != [0; 3]) else {
            continue;
        };
        let c = cross(n1, n2);
        if ns.iter().any(|&n| dot(c, n) != 0) {
            out.push(pts[v as usize]);
        }
    }
    out
}

fn floor_div(a: i128, b: i128) -> i128 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

fn ceil_div(a: i128, b: i128) -> i128 {
    -floor_div(-a, b)
}

/// Voxels of the box whose centres satisfy every hull plane n.p <= d.
fn raster3(e: &Engine, faces: &[Face], ext: [i64; 3]) -> Result<Vec<bool>> {
    let planes: Vec<(V, i128)> = faces
        .iter()
        .map(|f| (f.n, f.d))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let [w, h, d] = ext.map(|x| x as usize);
    let work = (planes.len() as u64).saturating_mul((w * h) as u64);
    if work > MAX_RASTER_WORK {
        return Err(format!(
            "regionprops3: the convex image work exceeds the {MAX_RASTER_WORK}-unit limit; use smaller regions"
        ));
    }
    let mut image = vec![false; w * h * d];
    for x in 0..w {
        basic::poll_column(e, x, h * planes.len().max(1))?;
        for y in 0..h {
            let (mut lo, mut hi) = (0i128, d as i128 - 1);
            for &(n, off) in &planes {
                let rhs = off - n[0] * x as i128 - n[1] * y as i128;
                if n[2] > 0 {
                    hi = hi.min(floor_div(rhs, n[2]));
                } else if n[2] < 0 {
                    lo = lo.max(ceil_div(rhs, n[2]));
                } else if rhs < 0 {
                    hi = -1;
                }
                if lo > hi {
                    break;
                }
            }
            for z in lo.max(0)..=hi {
                image[y + h * (x + w * z as usize)] = true;
            }
        }
    }
    Ok(image)
}

/// Strict 2-D convex hull (Andrew's monotone chain), counter-clockwise,
/// collinear points removed; returns indices into `q`.
fn hull2(q: &[[i128; 2]]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..q.len()).collect();
    idx.sort_by_key(|&i| q[i]);
    idx.dedup_by_key(|i| q[*i]);
    if idx.len() < 3 {
        return idx;
    }
    let turn = |o: usize, a: usize, b: usize| {
        (q[a][0] - q[o][0]) * (q[b][1] - q[o][1]) - (q[a][1] - q[o][1]) * (q[b][0] - q[o][0])
    };
    let mut out: Vec<usize> = Vec::with_capacity(2 * idx.len());
    for pass in 0..2 {
        let start = out.len();
        let seq: Vec<usize> = if pass == 0 {
            idx.clone()
        } else {
            idx.iter().rev().copied().collect()
        };
        for &i in &seq {
            while out.len() >= start + 2 && turn(out[out.len() - 2], out[out.len() - 1], i) <= 0 {
                out.pop();
            }
            out.push(i);
        }
        out.pop();
    }
    out
}

/// Planar or collinear regions: the 2-D hull in the plane n.p = n.p0.
fn flat(e: &Engine, pts: &[P], n: V, ext: [i64; 3]) -> Result<(Vec<P>, Vec<bool>)> {
    let a = (0..3).max_by_key(|&k| n[k].abs()).expect("3 axes");
    let (u, v) = match a {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let off = dot(n, widen(pts[0]));
    let proj: Vec<[i128; 2]> = pts
        .iter()
        .map(|p| [i128::from(p[u]), i128::from(p[v])])
        .collect();
    let hull = hull2(&proj);
    let verts: Vec<P> = hull.iter().map(|&i| pts[i]).collect();
    let hq: Vec<[i128; 2]> = hull.iter().map(|&i| proj[i]).collect();
    let inside = |q: [i128; 2]| -> bool {
        match hq.len() {
            1 => q == hq[0],
            2 => {
                let (s, t) = (hq[0], hq[1]);
                let (dx, dy) = (t[0] - s[0], t[1] - s[1]);
                let (qx, qy) = (q[0] - s[0], q[1] - s[1]);
                dx * qy - dy * qx == 0 && {
                    let dp = dx * qx + dy * qy;
                    dp >= 0 && dp <= dx * dx + dy * dy
                }
            }
            k => (0..k).all(|i| {
                let (s, t) = (hq[i], hq[(i + 1) % k]);
                (t[0] - s[0]) * (q[1] - s[1]) - (t[1] - s[1]) * (q[0] - s[0]) >= 0
            }),
        }
    };
    let [w, h, d] = ext.map(|x| x as usize);
    let work = (hq.len() as u64).saturating_mul((ext[u] * ext[v]) as u64);
    if work > MAX_RASTER_WORK {
        return Err(format!(
            "regionprops3: the convex image work exceeds the {MAX_RASTER_WORK}-unit limit; use smaller regions"
        ));
    }
    let mut image = vec![false; w * h * d];
    for i in 0..ext[u] {
        basic::poll_column(e, i as usize, (ext[v] as usize) * hq.len().max(1))?;
        for j in 0..ext[v] {
            let rhs = off - n[u] * i128::from(i) - n[v] * i128::from(j);
            if rhs % n[a] != 0 {
                continue;
            }
            let t = rhs / n[a];
            if t < 0 || t >= i128::from(ext[a]) || !inside([i128::from(i), i128::from(j)]) {
                continue;
            }
            let mut p = [0usize; 3];
            p[u] = i as usize;
            p[v] = j as usize;
            p[a] = t as usize;
            image[p[1] + h * (p[0] + w * p[2])] = true;
        }
    }
    Ok((verts, image))
}
