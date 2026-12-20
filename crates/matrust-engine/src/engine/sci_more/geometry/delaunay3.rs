//! 3-D Delaunay tetrahedralization (Bowyer-Watson with exact predicates and
//! Devillers-Teillaud symbolic perturbation) and a 3-D KD-tree for nearest
//! neighbor queries.
use crate::Result;
use crate::engine::Engine;
use std::collections::HashMap;

pub(in crate::engine) type P3 = [f64; 3];

const INF: u32 = u32::MAX;
const NONE: u32 = u32::MAX;

/// For a positively oriented tetrahedron `[v0, v1, v2, v3]` (`orient3d_pos > 0`),
/// `FACES[k]` lists the three vertices opposite `v[k]` oriented with their
/// normal pointing INWARD toward `v[k]` (so `orient3d_pos(FACES[k], v[k]) > 0`
/// and `orient3d_pos(FACES[k], p) < 0` iff `p` is strictly outside face `k`).
pub(in crate::engine) const FACES: [[usize; 3]; 4] = [[1, 3, 2], [0, 2, 3], [0, 3, 1], [0, 1, 2]];

#[inline]
fn coord3(p: P3) -> robust::Coord3D<f64> {
    robust::Coord3D {
        x: p[0],
        y: p[1],
        z: p[2],
    }
}

/// Exact signed 6x volume: `((b - a) x (c - a)) . (d - a)`.
/// Positive when `(a, b, c, d)` is positively oriented in MATLAB's convention.
#[inline]
pub(in crate::engine) fn orient3d_pos(a: P3, b: P3, c: P3, d: P3) -> f64 {
    -robust::orient3d(coord3(a), coord3(b), coord3(c), coord3(d))
}

/// Exact insphere predicate for a positively oriented tetrahedron `(a, b, c, d)`:
/// positive when `e` lies strictly inside the circumsphere, negative outside,
/// zero when co-spherical.
#[inline]
pub(in crate::engine) fn insphere_pos(a: P3, b: P3, c: P3, d: P3, e: P3) -> f64 {
    -robust::insphere(coord3(a), coord3(b), coord3(c), coord3(d), coord3(e))
}

#[inline]
fn cmp_p3(a: &P3, b: &P3) -> std::cmp::Ordering {
    a[0].total_cmp(&b[0])
        .then_with(|| a[1].total_cmp(&b[1]))
        .then_with(|| a[2].total_cmp(&b[2]))
}

/// Returns true iff `e` is inside the circumsphere of the positively oriented
/// tetrahedron `(a, b, c, d)`. Co-spherical configurations (`insphere_pos == 0`)
/// are broken deterministically by Devillers-Teillaud symbolic perturbation:
/// points are ordered lexicographically by `(x, y, z)`, and the largest point
/// is perturbed outward on the paraboloid.
fn in_sphere_sos(a: P3, b: P3, c: P3, d: P3, e: P3) -> bool {
    let s = insphere_pos(a, b, c, d, e);
    if s != 0.0 {
        return s > 0.0;
    }
    let mut order = [(a, 0u8), (b, 1), (c, 2), (d, 3), (e, 4)];
    order.sort_by(|x, y| cmp_p3(&x.0, &y.0));
    // Check from largest to smallest; perturbing the largest point outward
    // (+eps on lifted height) gives sign:
    //   e (4): -orient3d_pos(a, b, c, d) < 0 -> false
    //   d (3): +orient3d_pos(a, b, c, e)
    //   c (2): +orient3d_pos(a, b, e, d)
    //   b (1): +orient3d_pos(a, e, c, d)
    //   a (0): +orient3d_pos(e, b, c, d)
    for idx in (0..5).rev() {
        let o = match order[idx].1 {
            4 => return false,
            3 => orient3d_pos(a, b, c, e),
            2 => orient3d_pos(a, b, e, d),
            1 => orient3d_pos(a, e, c, d),
            _ => orient3d_pos(e, b, c, d),
        };
        if o != 0.0 {
            return o > 0.0;
        }
    }
    false
}

/// Exact non-collinearity test for three 3-D points using exact 2-D orientation
/// on all three coordinate planes.
fn non_collinear(a: P3, b: P3, c: P3) -> bool {
    let o2 = |u: [f64; 2], v: [f64; 2], w: [f64; 2]| {
        robust::orient2d(
            robust::Coord { x: u[0], y: u[1] },
            robust::Coord { x: v[0], y: v[1] },
            robust::Coord { x: w[0], y: w[1] },
        ) != 0.0
    };
    o2([a[0], a[1]], [b[0], b[1]], [c[0], c[1]])
        || o2([a[1], a[2]], [b[1], b[2]], [c[1], c[2]])
        || o2([a[2], a[0]], [b[2], b[0]], [c[2], c[0]])
}

/// Unique 3-D points: the index of each point's first occurrence, in order.
pub(in crate::engine) fn first_occurrences3(pts: &[P3]) -> (Vec<usize>, Vec<usize>) {
    let mut seen: HashMap<(u64, u64, u64), usize> = HashMap::with_capacity(pts.len());
    let mut unique = Vec::with_capacity(pts.len());
    let mut owner = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        let key = (
            (p[0] + 0.0).to_bits(),
            (p[1] + 0.0).to_bits(),
            (p[2] + 0.0).to_bits(),
        );
        let o = *seen.entry(key).or_insert_with(|| {
            unique.push(i);
            i
        });
        owner.push(o);
    }
    (unique, owner)
}

#[inline]
fn split_by_3(x: u32) -> u64 {
    let mut x = (x as u64) & 0x1f_ffff;
    x = (x | (x << 32)) & 0x1f_0000_0000_ffff;
    x = (x | (x << 16)) & 0x1f_0000_ff00_00ff;
    x = (x | (x << 8)) & 0x100f_00f0_0f00_f00f;
    x = (x | (x << 4)) & 0x10c3_0c30_c30c_30c3;
    x = (x | (x << 2)) & 0x1249_2492_4924_9249;
    x
}

#[inline]
fn morton3(p: P3, lo: P3, inv_span: P3) -> u64 {
    let q = |axis: usize| -> u32 {
        let t = ((p[axis] - lo[axis]) * inv_span[axis]).clamp(0.0, 1.0);
        (t * 2_097_151.0) as u32
    };
    split_by_3(q(0)) | (split_by_3(q(1)) << 1) | (split_by_3(q(2)) << 2)
}

/// Deterministic Biased Randomized Insertion Order (BRIO) with 3-D Morton
/// spatial sorting inside each round.
fn brio_morton_order(pts: &[P3], unique: &[usize]) -> Vec<usize> {
    let n = unique.len();
    if n <= 4 {
        return unique.to_vec();
    }
    let mut lo = pts[unique[0]];
    let mut hi = lo;
    for &i in unique {
        let p = pts[i];
        for a in 0..3 {
            if p[a] < lo[a] {
                lo[a] = p[a];
            }
            if p[a] > hi[a] {
                hi[a] = p[a];
            }
        }
    }
    let inv_span = [0, 1, 2].map(|a| {
        let s = hi[a] - lo[a];
        if s > 0.0 && s.is_finite() {
            1.0 / s
        } else {
            0.0
        }
    });

    let rounds = if n <= 64 {
        1u32
    } else {
        (usize::BITS - n.leading_zeros())
            .saturating_sub(4)
            .clamp(1, 14)
    };
    let mut keyed: Vec<(u32, u64, usize)> = Vec::with_capacity(n);
    for (pos, &idx) in unique.iter().enumerate() {
        // Deterministic hash for BRIO round assignment (higher round = inserted earlier).
        let h = ((pos as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as u32;
        let round = if rounds == 1 {
            0
        } else {
            h.trailing_zeros().min(rounds - 1)
        };
        let code = morton3(pts[idx], lo, inv_span);
        // Sort by descending round, then ascending Morton code, then index.
        keyed.push((rounds - 1 - round, code, idx));
    }
    keyed.sort_unstable();
    keyed.into_iter().map(|(_, _, idx)| idx).collect()
}

#[derive(Clone, Copy)]
pub(in crate::engine) struct Tet3 {
    pub(in crate::engine) v: [u32; 4],
    /// `n[k]`: neighbor across face opposite `v[k]`.
    pub(in crate::engine) n: [u32; 4],
}

pub(in crate::engine) struct Delaunay3 {
    pub(in crate::engine) pts: Vec<P3>,
    pub(in crate::engine) tets: Vec<Tet3>,
    pub(in crate::engine) alive: Vec<bool>,
    pub(in crate::engine) real_count: usize,
    last: usize,
}

impl Delaunay3 {
    /// Builds a 3-D Delaunay tetrahedralization over `order` (indices into `pts`,
    /// which must be finite and unique). Returns `Ok(None)` when fewer than 4
    /// points are provided or all points are coplanar.
    pub(in crate::engine) fn build_bounded(
        pts: Vec<P3>,
        order: &[usize],
        engine: &Engine,
        arena_limit: usize,
    ) -> Result<Option<Self>> {
        if order.len() < 4 {
            return Ok(None);
        }
        let sorted = brio_morton_order(&pts, order);
        let i0 = sorted[0];
        let Some(&i1) = sorted[1..].iter().find(|&&i| pts[i] != pts[i0]) else {
            return Ok(None);
        };
        let Some(&i2) = sorted[1..]
            .iter()
            .find(|&&i| i != i1 && non_collinear(pts[i0], pts[i1], pts[i]))
        else {
            return Ok(None);
        };
        let Some(&i3) = sorted[1..].iter().find(|&&i| {
            i != i1 && i != i2 && orient3d_pos(pts[i0], pts[i1], pts[i2], pts[i]) != 0.0
        }) else {
            return Ok(None);
        };
        let (v0, v1, v2, v3) = if orient3d_pos(pts[i0], pts[i1], pts[i2], pts[i3]) > 0.0 {
            (i0 as u32, i1 as u32, i2 as u32, i3 as u32)
        } else {
            (i0 as u32, i1 as u32, i3 as u32, i2 as u32)
        };
        if arena_limit < 5 {
            return Err("Delaunay tetrahedra exceed the workspace limit".into());
        }

        let est = (sorted.len() * 8).min(arena_limit).max(16);
        let mut d = Delaunay3 {
            pts,
            tets: Vec::with_capacity(est),
            alive: Vec::with_capacity(est),
            real_count: 0,
            last: 0,
        };
        // Tet 0: real [v0, v1, v2, v3]
        // Tet 1 (opp v0, face [v1, v3, v2]): ghost [v1, v2, v3, INF]
        // Tet 2 (opp v1, face [v0, v2, v3]): ghost [v0, v3, v2, INF]
        // Tet 3 (opp v2, face [v0, v3, v1]): ghost [v0, v1, v3, INF]
        // Tet 4 (opp v3, face [v0, v1, v2]): ghost [v0, v2, v1, INF]
        d.tets.push(Tet3 {
            v: [v0, v1, v2, v3],
            n: [1, 2, 3, 4],
        });
        d.tets.push(Tet3 {
            v: [v1, v2, v3, INF],
            n: [2, 3, 4, 0],
        });
        d.tets.push(Tet3 {
            v: [v0, v3, v2, INF],
            n: [1, 4, 3, 0],
        });
        d.tets.push(Tet3 {
            v: [v0, v1, v3, INF],
            n: [1, 2, 4, 0],
        });
        d.tets.push(Tet3 {
            v: [v0, v2, v1, INF],
            n: [1, 3, 2, 0],
        });
        d.alive.resize(5, true);

        let mut mark = vec![0u32; 5];
        let mut stamp = 0u32;
        let mut free_list: Vec<u32> = Vec::new();
        let mut cavity: Vec<u32> = Vec::with_capacity(64);
        let mut boundary: Vec<([u32; 3], u32, u8)> = Vec::with_capacity(128);
        let mut new_tets: Vec<(u32, u8)> = Vec::with_capacity(128);
        let mut link_edges: Vec<(u64, u32, u8)> = Vec::with_capacity(384);

        for (step, &idx) in sorted.iter().enumerate() {
            if step & 63 == 0 {
                engine.check_cancel()?;
            }
            let u = idx as u32;
            if u == v0 || u == v1 || u == v2 || u == v3 {
                continue;
            }
            d.insert(
                u,
                engine,
                arena_limit,
                &mut mark,
                &mut stamp,
                &mut free_list,
                &mut cavity,
                &mut boundary,
                &mut new_tets,
                &mut link_edges,
            )?;
        }
        d.compact(engine)?;
        Ok(Some(d))
    }

    #[inline]
    pub(in crate::engine) fn is_ghost(&self, t: usize) -> bool {
        self.tets[t].v[3] == INF
    }

    #[inline]
    fn conflict_real(&self, t: usize, p: P3) -> bool {
        let [a, b, c, d] = self.tets[t].v;
        in_sphere_sos(
            self.pts[a as usize],
            self.pts[b as usize],
            self.pts[c as usize],
            self.pts[d as usize],
            p,
        )
    }

    #[inline]
    fn conflict(&self, t: usize, p: P3) -> bool {
        let [a, b, c, d] = self.tets[t].v;
        if d == INF {
            let o = orient3d_pos(
                self.pts[a as usize],
                self.pts[b as usize],
                self.pts[c as usize],
                p,
            );
            if o > 0.0 {
                true
            } else if o < 0.0 {
                false
            } else {
                // Coplanar with hull face: agree with the adjacent real tet.
                self.conflict_real(self.tets[t].n[3] as usize, p)
            }
        } else {
            in_sphere_sos(
                self.pts[a as usize],
                self.pts[b as usize],
                self.pts[c as usize],
                self.pts[d as usize],
                p,
            )
        }
    }

    /// Walks from `self.last` to a real tet containing `p` (boundary included),
    /// or a ghost tet if `p` lies outside the convex hull.
    pub(in crate::engine) fn locate(&self, p: P3) -> usize {
        let mut t = self.last;
        if t >= self.tets.len() || !self.alive[t] {
            t = (0..self.tets.len())
                .rev()
                .find(|&i| self.alive[i] && !self.is_ghost(i))
                .unwrap_or(0);
        } else if self.is_ghost(t) {
            t = self.tets[t].n[3] as usize;
        }
        let limit = 4 * self.tets.len() + 64;
        'walk: for step in 0..limit {
            let v = self.tets[t].v;
            for j in 0..4 {
                let k = (j + step) & 3;
                let [i0, i1, i2] = FACES[k];
                if orient3d_pos(
                    self.pts[v[i0] as usize],
                    self.pts[v[i1] as usize],
                    self.pts[v[i2] as usize],
                    p,
                ) < 0.0
                {
                    t = self.tets[t].n[k] as usize;
                    if self.is_ghost(t) {
                        return t;
                    }
                    continue 'walk;
                }
            }
            return t;
        }
        // Fallback linear scan (never reached on valid Delaunay meshes).
        (0..self.tets.len())
            .find(|&i| self.alive[i] && !self.is_ghost(i) && self.contains(i, p))
            .or_else(|| (0..self.tets.len()).find(|&i| self.alive[i] && self.conflict(i, p)))
            .unwrap_or(0)
    }

    #[inline]
    pub(in crate::engine) fn contains(&self, t: usize, p: P3) -> bool {
        let v = self.tets[t].v;
        (0..4).all(|k| {
            let [i0, i1, i2] = FACES[k];
            orient3d_pos(
                self.pts[v[i0] as usize],
                self.pts[v[i1] as usize],
                self.pts[v[i2] as usize],
                p,
            ) >= 0.0
        })
    }

    #[inline]
    pub(in crate::engine) fn barycentric(&self, t: usize, p: P3) -> [f64; 4] {
        let v = self.tets[t].v;
        let pts = v.map(|idx| self.pts[idx as usize]);
        let vol = orient3d_pos(pts[0], pts[1], pts[2], pts[3]);
        [
            orient3d_pos(pts[1], pts[3], pts[2], p) / vol,
            orient3d_pos(pts[0], pts[2], pts[3], p) / vol,
            orient3d_pos(pts[0], pts[3], pts[1], p) / vol,
            orient3d_pos(pts[0], pts[1], pts[2], p) / vol,
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn insert(
        &mut self,
        i: u32,
        engine: &Engine,
        arena_limit: usize,
        mark: &mut Vec<u32>,
        stamp: &mut u32,
        free_list: &mut Vec<u32>,
        cavity: &mut Vec<u32>,
        boundary: &mut Vec<([u32; 3], u32, u8)>,
        new_tets: &mut Vec<(u32, u8)>,
        link_edges: &mut Vec<(u64, u32, u8)>,
    ) -> Result<()> {
        let p = self.pts[i as usize];
        let mut start = self.locate(p);
        if !self.conflict(start, p) {
            // If `p` sits on a face/edge/hull-plane, check adjacent tets first
            // before falling back to a scan.
            let mut found = None;
            for &nb in &self.tets[start].n {
                if nb != NONE && self.alive[nb as usize] && self.conflict(nb as usize, p) {
                    found = Some(nb as usize);
                    break;
                }
            }
            start = match found {
                Some(t) => t,
                None => {
                    match (0..self.tets.len()).find(|&t| self.alive[t] && self.conflict(t, p)) {
                        Some(t) => t,
                        None => return Ok(()),
                    }
                }
            };
        }

        if *stamp >= u32::MAX - 4 {
            mark.fill(0);
            *stamp = 0;
        }
        *stamp += 2;
        let in_mark = *stamp;
        let out_mark = *stamp + 1;

        cavity.clear();
        boundary.clear();
        cavity.push(start as u32);
        mark[start] = in_mark;

        let mut head = 0;
        while head < cavity.len() {
            let t = cavity[head] as usize;
            head += 1;
            if head & 255 == 0 {
                engine.check_cancel()?;
            }
            let tv = self.tets[t].v;
            let tn = self.tets[t].n;
            for k in 0..4 {
                let s = tn[k] as usize;
                let m = mark[s];
                let inside = if m == in_mark {
                    true
                } else if m == out_mark {
                    false
                } else if self.conflict(s, p) {
                    mark[s] = in_mark;
                    cavity.push(s as u32);
                    true
                } else {
                    mark[s] = out_mark;
                    false
                };
                if !inside {
                    let [i0, i1, i2] = FACES[k];
                    let face = [tv[i0], tv[i1], tv[i2]];
                    let sv = self.tets[s].v;
                    let opp_slot = (0..4u8)
                        .find(|&slot| {
                            let x = sv[slot as usize];
                            x != face[0] && x != face[1] && x != face[2]
                        })
                        .expect("shared face opposite vertex");
                    boundary.push((face, s as u32, opp_slot));
                }
            }
        }

        // Retire cavity tets and push them onto the free list.
        for &t in cavity.iter() {
            self.alive[t as usize] = false;
            free_list.push(t);
        }

        let need = boundary.len().saturating_sub(free_list.len());
        if self.tets.len().saturating_add(need) > arena_limit {
            return Err("Delaunay tetrahedra exceed the workspace limit".into());
        }

        new_tets.clear();
        link_edges.clear();

        for &([a, b, c], outer, outer_slot) in boundary.iter() {
            // Keep INF in slot 3 using an even permutation of [a, b, c, i].
            let (v, p_slot) = if a == INF {
                ([i, c, b, INF], 0u8)
            } else if b == INF {
                ([c, i, a, INF], 1u8)
            } else if c == INF {
                ([b, a, i, INF], 2u8)
            } else {
                ([a, b, c, i], 3u8)
            };
            let mut n = [NONE; 4];
            n[p_slot as usize] = outer;
            let t = if let Some(slot) = free_list.pop() {
                self.tets[slot as usize] = Tet3 { v, n };
                self.alive[slot as usize] = true;
                slot
            } else {
                let slot = self.tets.len() as u32;
                self.tets.push(Tet3 { v, n });
                self.alive.push(true);
                mark.push(0);
                slot
            };
            self.tets[outer as usize].n[outer_slot as usize] = t;
            new_tets.push((t, p_slot));

            for k in 0..4u8 {
                if k == p_slot {
                    continue;
                }
                let [i0, i1, i2] = FACES[k as usize];
                let f = [v[i0], v[i1], v[i2]];
                // Extract the two vertices of face `k` other than `i`.
                let (u, w) = if f[0] == i {
                    (f[1], f[2])
                } else if f[1] == i {
                    (f[0], f[2])
                } else {
                    (f[0], f[1])
                };
                let key = ((u.min(w) as u64) << 32) | (u.max(w) as u64);
                link_edges.push((key, t, k));
            }
        }

        link_edges.sort_unstable_by_key(|&(key, _, _)| key);
        let mut idx = 0;
        while idx + 1 < link_edges.len() {
            let (k1, t1, s1) = link_edges[idx];
            let (k2, t2, s2) = link_edges[idx + 1];
            if k1 == k2 {
                self.tets[t1 as usize].n[s1 as usize] = t2;
                self.tets[t2 as usize].n[s2 as usize] = t1;
                idx += 2;
            } else {
                idx += 1;
            }
        }

        self.last = new_tets
            .iter()
            .find(|&&(t, _)| !self.is_ghost(t as usize))
            .map_or(new_tets[0].0 as usize, |&(t, _)| t as usize);
        Ok(())
    }

    fn compact(&mut self, engine: &Engine) -> Result<()> {
        let mut real = Vec::new();
        let mut ghosts = Vec::new();
        for t in 0..self.tets.len() {
            if t & 1023 == 0 {
                engine.check_cancel()?;
            }
            if self.alive[t] {
                if self.is_ghost(t) {
                    ghosts.push(t);
                } else {
                    real.push(t);
                }
            }
        }
        real.sort_unstable_by_key(|&t| {
            let mut v = self.tets[t].v;
            v.sort_unstable();
            [v[3], v[2], v[1], v[0]]
        });
        let active = real.len() + ghosts.len();
        let mut ids = vec![NONE; self.tets.len()];
        for (new_id, &old_id) in real.iter().chain(&ghosts).enumerate() {
            ids[old_id] = new_id as u32;
        }
        let mut tets = Vec::with_capacity(active);
        for (new_id, &old_id) in real.iter().chain(&ghosts).enumerate() {
            if new_id & 1023 == 0 {
                engine.check_cancel()?;
            }
            let mut tet = self.tets[old_id];
            tet.n = tet
                .n
                .map(|nb| if nb == NONE { NONE } else { ids[nb as usize] });
            if new_id < real.len() {
                // Put the smallest vertex index first via an even permutation
                // so positive orientation is preserved.
                let min_k = (0..4).min_by_key(|&k| tet.v[k]).unwrap();
                let perm: [usize; 4] = match min_k {
                    0 => [0, 1, 2, 3],
                    1 => [1, 0, 3, 2],
                    2 => [2, 0, 1, 3],
                    _ => [3, 0, 2, 1],
                };
                tet.v = perm.map(|k| tet.v[k]);
                tet.n = perm.map(|k| tet.n[k]);
            }
            tets.push(tet);
        }
        self.real_count = real.len();
        self.last = 0;
        self.tets = tets;
        self.alive = vec![true; active];
        Ok(())
    }

    pub(in crate::engine) fn real_tets(&self) -> &[Tet3] {
        &self.tets[..self.real_count]
    }

    pub(in crate::engine) fn ghost_tets(&self) -> &[Tet3] {
        &self.tets[self.real_count..]
    }

    pub(in crate::engine) fn total_volume(&self) -> f64 {
        let mut sum = 0.0;
        for tet in self.real_tets() {
            let [a, b, c, d] = tet.v.map(|i| self.pts[i as usize]);
            sum += orient3d_pos(a, b, c, d);
        }
        sum / 6.0
    }

    pub(in crate::engine) fn bytes(&self) -> usize {
        size_of::<Self>()
            + size_of::<P3>() * self.pts.capacity()
            + size_of::<Tet3>() * self.tets.capacity()
            + size_of::<bool>() * self.alive.capacity()
    }
}

/// Static flat 3-D KD-tree for exact Euclidean nearest-neighbor queries.
pub(in crate::engine) struct KdTree3 {
    nodes: Vec<KdNode>,
}

struct KdNode {
    point: P3,
    idx: u32,
    axis: u8,
    left: u32,
    right: u32,
}

impl KdTree3 {
    pub(in crate::engine) fn build(pts: &[P3]) -> Self {
        if pts.is_empty() {
            return Self { nodes: Vec::new() };
        }
        let mut items: Vec<(P3, u32)> = pts
            .iter()
            .enumerate()
            .map(|(i, &p)| (p, i as u32))
            .collect();
        let mut nodes = Vec::with_capacity(pts.len());
        Self::build_rec(&mut items, &mut nodes);
        Self { nodes }
    }

    fn build_rec(items: &mut [(P3, u32)], nodes: &mut Vec<KdNode>) -> u32 {
        if items.is_empty() {
            return NONE;
        }
        if items.len() == 1 {
            let id = nodes.len() as u32;
            nodes.push(KdNode {
                point: items[0].0,
                idx: items[0].1,
                axis: 0,
                left: NONE,
                right: NONE,
            });
            return id;
        }
        let mut lo = items[0].0;
        let mut hi = lo;
        for &(p, _) in items.iter() {
            for a in 0..3 {
                if p[a] < lo[a] {
                    lo[a] = p[a];
                }
                if p[a] > hi[a] {
                    hi[a] = p[a];
                }
            }
        }
        let mut axis = 0usize;
        let mut best_span = hi[0] - lo[0];
        for a in 1..3 {
            let span = hi[a] - lo[a];
            if span > best_span {
                best_span = span;
                axis = a;
            }
        }
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| a.0[axis].total_cmp(&b.0[axis]));
        let (point, idx) = items[mid];
        let id = nodes.len() as u32;
        nodes.push(KdNode {
            point,
            idx,
            axis: axis as u8,
            left: NONE,
            right: NONE,
        });
        let left = Self::build_rec(&mut items[..mid], nodes);
        let right = Self::build_rec(&mut items[mid + 1..], nodes);
        nodes[id as usize].left = left;
        nodes[id as usize].right = right;
        id
    }

    /// Returns `(vertex_index, euclidean_distance)` of the exact nearest point
    /// (breaking exact distance ties toward the smallest vertex index).
    pub(in crate::engine) fn nearest(&self, q: P3) -> Option<(usize, f64)> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_idx = u32::MAX;
        let mut best_d2 = f64::INFINITY;
        // Explicit stack of (node_id, split_plane_dist2).
        let mut stack = [(0u32, 0.0f64); 64];
        let mut top = 1usize;
        stack[0] = (0, 0.0);
        while top > 0 {
            top -= 1;
            let (id, plane_d2) = stack[top];
            if plane_d2 > best_d2 {
                continue;
            }
            let node = &self.nodes[id as usize];
            let dx = node.point[0] - q[0];
            let dy = node.point[1] - q[1];
            let dz = node.point[2] - q[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < best_d2 || (d2 == best_d2 && node.idx < best_idx) {
                best_d2 = d2;
                best_idx = node.idx;
            }
            let diff = q[node.axis as usize] - node.point[node.axis as usize];
            let (near, far) = if diff <= 0.0 {
                (node.left, node.right)
            } else {
                (node.right, node.left)
            };
            let diff2 = diff * diff;
            if far != NONE && diff2 <= best_d2 {
                stack[top] = (far, diff2);
                top += 1;
            }
            if near != NONE {
                stack[top] = (near, 0.0);
                top += 1;
            }
        }
        Some((best_idx as usize, best_d2.sqrt()))
    }

    pub(in crate::engine) fn bytes(&self) -> usize {
        size_of::<Self>() + size_of::<KdNode>() * self.nodes.capacity()
    }
}

/// Exact squared Euclidean distance from point `p` to 3-D triangle `(a, b, c)`
/// (Ericson, *Real-Time Collision Detection*, Section 5.1.5).
pub(in crate::engine) fn point_triangle_dist2(p: P3, a: P3, b: P3, c: P3) -> f64 {
    let sub = |u: P3, v: P3| [u[0] - v[0], u[1] - v[1], u[2] - v[2]];
    let dot = |u: P3, v: P3| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let dist2 = |u: P3, v: P3| {
        let d = sub(u, v);
        dot(d, d)
    };
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return dist2(p, a);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return dist2(p, b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        let q = [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]];
        return dist2(p, q);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return dist2(p, c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        let q = [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]];
        return dist2(p, q);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = [
            b[0] + w * (c[0] - b[0]),
            b[1] + w * (c[1] - b[1]),
            b[2] + w * (c[2] - b[2]),
        ];
        return dist2(p, q);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    let q = [
        a[0] + ab[0] * v + ac[0] * w,
        a[1] + ab[1] * v + ac[1] * w,
        a[2] + ab[2] * v + ac[2] * w,
    ];
    dist2(p, q)
}
