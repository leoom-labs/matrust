//! Bounded column-major neighbourhoods and an indexed min-heap shared by
//! skeletonisation, geodesic distance and noninteractive hole filling.
use super::{Cx, check_elements, numbers, scalar};
use crate::Result;
use crate::engine::Value;

pub(super) const MAX_DIMS: usize = 10;
pub(super) const MAX_VISITS: usize = 1 << 28;

pub(super) fn workspace(cx: &Cx, n: usize, units: usize) -> Result<()> {
    check_elements(
        cx,
        n.checked_mul(units)
            .ok_or("image workspace size overflow")?,
    )
}

#[derive(Clone)]
pub(super) struct Offset {
    pub delta: Vec<isize>,
    pub linear: isize,
    pub axes: usize,
}

pub(super) struct Grid {
    pub dims: Vec<usize>,
    pub offsets: Vec<Offset>,
}

impl Grid {
    pub fn new(cx: &Cx, dims: &[usize], conn: Option<&Value>, minimal: bool) -> Result<Self> {
        if !(2..=MAX_DIMS).contains(&dims.len()) {
            return cx.err(format!("images must have 2 to {MAX_DIMS} dimensions"));
        }
        let nd = dims.len();
        let mut raw = Vec::new();
        let limit = match conn {
            None if minimal => 1,
            None => nd,
            Some(v) if v.dims().iter().product::<usize>() == 1 => {
                match (nd, scalar(cx, v, "connectivity")?) {
                    (2, 4.) | (3, 6.) => 1,
                    (2, 8.) | (3, 18.) => 2,
                    (3, 26.) => 3,
                    _ => return cx.err("connectivity must be 4/8 for 2-D, 6/18/26 for 3-D, or a symmetric 3x3(x3) array"),
                }
            }
            Some(v) => {
                let shape = v.dims();
                if shape.len() != nd || shape.iter().any(|&d| d != 3) {
                    return cx.err("connectivity array must have size 3 in each image dimension");
                }
                let data = numbers(cx, v, "connectivity")?;
                if data.iter().any(|&v| v != 0. && v != 1.)
                    || data[data.len() / 2] != 1.
                    || data.iter().zip(data.iter().rev()).any(|(a, b)| a != b)
                {
                    return cx.err(
                        "connectivity must contain 0/1, have a true center, and be symmetric",
                    );
                }
                for (i, &v) in data.iter().enumerate() {
                    if v != 0. && i != data.len() / 2 {
                        let mut t = i;
                        let d = (0..nd)
                            .map(|_| {
                                let x = (t % 3) as isize - 1;
                                t /= 3;
                                x
                            })
                            .collect();
                        raw.push(d);
                    }
                }
                0
            }
        };
        if limit == 1 {
            for k in 0..nd {
                for d in [-1, 1] {
                    let mut off = vec![0; nd];
                    off[k] = d;
                    raw.push(off);
                }
            }
        } else if limit > 1 {
            for i in 0..3usize.pow(nd as u32) {
                let mut t = i;
                let d: Vec<isize> = (0..nd)
                    .map(|_| {
                        let x = (t % 3) as isize - 1;
                        t /= 3;
                        x
                    })
                    .collect();
                let axes = d.iter().filter(|&&x| x != 0).count();
                if axes > 0 && axes <= limit {
                    raw.push(d);
                }
            }
        }
        workspace(cx, raw.len(), nd + 3)?;
        let mut strides = vec![1usize; nd];
        for k in 1..nd {
            strides[k] = strides[k - 1]
                .checked_mul(dims[k - 1])
                .ok_or("image stride overflow")?;
        }
        let offsets = raw
            .into_iter()
            .map(|delta| {
                let linear = delta
                    .iter()
                    .zip(&strides)
                    .map(|(&d, &s)| d * s as isize)
                    .sum();
                let axes = delta.iter().filter(|&&x| x != 0).count();
                Offset {
                    delta,
                    linear,
                    axes,
                }
            })
            .collect();
        Ok(Self {
            dims: dims.to_vec(),
            offsets,
        })
    }

    pub fn coordinates(&self, mut p: usize) -> [usize; MAX_DIMS] {
        let mut coords = [0; MAX_DIMS];
        for (k, &d) in self.dims.iter().enumerate() {
            coords[k] = p % d;
            p /= d;
        }
        coords
    }

    pub fn step(&self, p: usize, coords: &[usize], off: &Offset) -> Option<usize> {
        for (k, &d) in off.delta.iter().enumerate() {
            let v = coords[k] as isize + d;
            if v < 0 || v >= self.dims[k] as isize {
                return None;
            }
        }
        Some((p as isize + off.linear) as usize)
    }

    pub fn border(&self, coords: &[usize]) -> bool {
        self.dims
            .iter()
            .enumerate()
            .any(|(k, &d)| coords[k] == 0 || coords[k] + 1 == d)
    }
}

/// One entry per pixel, including during decrease-key. Scratch stays O(pixels),
/// unlike a lazy heap which can retain an entry for every traversed edge.
pub(super) struct Front {
    pub distance: Vec<f64>,
    heap: Vec<usize>,
    position: Vec<usize>,
}
impl Front {
    pub fn new(distance: Vec<f64>) -> Self {
        let n = distance.len();
        Self {
            distance,
            heap: Vec::with_capacity(n),
            position: vec![usize::MAX; n],
        }
    }
    fn less(&self, a: usize, b: usize) -> bool {
        self.distance[a]
            .total_cmp(&self.distance[b])
            .then(a.cmp(&b))
            .is_lt()
    }
    fn swap(&mut self, a: usize, b: usize) {
        self.heap.swap(a, b);
        self.position[self.heap[a]] = a;
        self.position[self.heap[b]] = b;
    }
    pub fn set(&mut self, p: usize, d: f64) {
        self.distance[p] = d;
        let mut k = self.position[p];
        if k == usize::MAX {
            k = self.heap.len();
            self.heap.push(p);
            self.position[p] = k;
        }
        while k > 0 {
            let parent = (k - 1) / 2;
            if !self.less(self.heap[k], self.heap[parent]) {
                break;
            }
            self.swap(k, parent);
            k = parent;
        }
    }
    pub fn pop(&mut self) -> Option<(usize, f64)> {
        let p = *self.heap.first()?;
        let last = self.heap.pop().unwrap();
        self.position[p] = usize::MAX;
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.position[last] = 0;
            let mut k = 0;
            loop {
                let left = 2 * k + 1;
                if left >= self.heap.len() {
                    break;
                }
                let right = left + 1;
                let child =
                    if right < self.heap.len() && self.less(self.heap[right], self.heap[left]) {
                        right
                    } else {
                        left
                    };
                if !self.less(self.heap[child], self.heap[k]) {
                    break;
                }
                self.swap(k, child);
                k = child;
            }
        }
        Some((p, self.distance[p]))
    }
}

pub(super) fn visit(cx: &Cx, count: &mut usize) -> Result<()> {
    *count += 1;
    cx.poll(*count)?;
    if *count > MAX_VISITS {
        return cx.err("neighbourhood work limit exceeded; use a smaller image");
    }
    Ok(())
}
