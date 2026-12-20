//! Lee, Kashyap & Chu (1994), CVGIP 56:462-478: directional boundary
//! candidates, Euler invariance and connected-neighbour sequential rechecks.
//! Clean-room implementation: cubical cells derive the Euler change directly;
//! no imported algorithm code or Euler tables. Recheck endpoints as well, so
//! an even-width component cannot disappear during simultaneous thinning.
use super::nd::{Grid, Offset, visit, workspace};
use super::{Cx, Img, Kind, scalar, text_of, value};
use crate::Result;
use crate::engine::Value;

const CENTER: u32 = 1 << 13;

struct Topology {
    adjacency: [u32; 27],
    cells: Vec<(u32, i32)>,
}
impl Topology {
    fn new() -> Self {
        let mut adjacency = [0u32; 27];
        let coords = |i: usize| [i % 3, i / 3 % 3, i / 9];
        for (i, a) in adjacency.iter_mut().enumerate() {
            for j in 0..27 {
                if j != 13
                    && j != i
                    && coords(i)
                        .iter()
                        .zip(coords(j))
                        .all(|(&x, y)| x.abs_diff(y) <= 1)
                {
                    *a |= 1 << j;
                }
            }
        }
        // A central cube contributes -1 to Euler characteristic. Removing it
        // contributes +1. Its faces/edges/vertices disappear only if no other
        // occupied cube shares the cell. The remaining signed sum is Δχ.
        let mut cells = Vec::with_capacity(26);
        for free in 0u32..7 {
            let fixed: Vec<usize> = (0..3).filter(|k| free & (1 << k) == 0).collect();
            for signs in 0..1usize << fixed.len() {
                let mut sharing = 0u32;
                for subset in 1..1usize << fixed.len() {
                    let mut c = [1isize; 3];
                    for (j, &k) in fixed.iter().enumerate() {
                        if subset & (1 << j) != 0 {
                            c[k] += if signs & (1 << j) == 0 { -1 } else { 1 };
                        }
                    }
                    sharing |= 1 << (c[0] + 3 * c[1] + 9 * c[2]);
                }
                let sign = if free.count_ones().is_multiple_of(2) {
                    -1
                } else {
                    1
                };
                cells.push((sharing, sign));
            }
        }
        Self { adjacency, cells }
    }
    fn euler_invariant(&self, bits: u32) -> bool {
        let mut delta = 1;
        for &(sharing, sign) in &self.cells {
            if bits & sharing == 0 {
                delta += sign;
            }
        }
        delta == 0
    }
    fn connected(&self, bits: u32) -> bool {
        let target = bits & !CENTER;
        if target == 0 {
            return false;
        }
        let mut frontier: u32 = 1 << target.trailing_zeros();
        let mut reached = frontier;
        while frontier != 0 {
            let i = frontier.trailing_zeros() as usize;
            frontier &= frontier - 1;
            let next = self.adjacency[i] & target & !reached;
            reached |= next;
            frontier |= next;
        }
        reached == target
    }
}

fn sample(cx: &Cx, grid: &Grid, mask: &[bool], p: usize, visits: &mut usize) -> Result<u32> {
    let coords = grid.coordinates(p);
    let mut bits = CENTER;
    for off in &grid.offsets {
        visit(cx, visits)?;
        if let Some(q) = grid.step(p, &coords, off)
            && mask[q]
        {
            let r = off.delta[0] + 1;
            let c = off.delta[1] + 1;
            let z = off.delta.get(2).copied().unwrap_or(0) + 1;
            bits |= 1 << (r + 3 * c + 9 * z);
        }
    }
    Ok(bits)
}

/// C-order candidate visits, while the image itself stays column-major.
fn scan_index(mut t: usize, dims: &[usize]) -> usize {
    let mut coords = [0; 3];
    for k in (0..dims.len()).rev() {
        coords[k] = t % dims[k];
        t /= dims[k];
    }
    coords[0] + dims[0] * (coords[1] + dims[1] * coords[2])
}

fn thin(cx: &Cx, grid: &Grid, mask: &mut [bool], visits: &mut usize) -> Result<()> {
    if mask.is_empty() {
        return Ok(());
    }
    let topology = Topology::new();
    // Derive the 512 binary neighbourhood decisions, then reuse the existing
    // column-major LUT kernel for 2-D candidate passes. Sequential rechecks
    // still read the current mask after preceding candidates were removed.
    let lut = if grid.dims.len() == 2 {
        let table = (0u32..512)
            .map(|pattern| {
                let bits = pattern << 9;
                f64::from(u8::from(
                    bits & CENTER != 0
                        && bits.count_ones() > 2
                        && topology.euler_invariant(bits)
                        && topology.connected(bits),
                ))
            })
            .collect();
        Some(super::double(512, 1, table)?)
    } else {
        None
    };
    let dirs: &[(usize, isize)] = if grid.dims.len() == 2 {
        &[(0, -1), (0, 1), (1, 1), (1, -1)]
    } else {
        &[(1, 1), (1, -1), (2, 1), (2, -1), (0, 1), (0, -1)]
    };
    let directions: Vec<&Offset> = dirs
        .iter()
        .map(|&(axis, sign)| {
            grid.offsets
                .iter()
                .find(|o| o.axes == 1 && o.delta[axis] == sign)
                .unwrap()
        })
        .collect();
    let mut candidates = Vec::with_capacity(mask.len());
    loop {
        cx.check()?;
        let mut changed = false;
        for &dir in &directions {
            candidates.clear();
            let deletable = if let Some(table) = &lut {
                cx.check()?;
                *visits = visits.saturating_add(mask.len().saturating_mul(9));
                visit(cx, visits)?;
                let input = super::mask_value(cx, grid.dims[0], grid.dims[1], mask)?;
                match super::lut::bwlookup(cx, &[input, table.clone()], false)? {
                    Value::Matrix(m) => Some(m),
                    _ => unreachable!("double lookup table produces a double image"),
                }
            } else {
                None
            };
            for t in 0..mask.len() {
                visit(cx, visits)?;
                let p = scan_index(t, &grid.dims);
                if !mask[p] {
                    continue;
                }
                let coords = grid.coordinates(p);
                if grid.step(p, &coords, dir).is_some_and(|q| mask[q]) {
                    continue;
                }
                if let Some(table) = &deletable {
                    if table.data()[p] != 0. {
                        candidates.push(p);
                    }
                } else {
                    let bits = sample(cx, grid, mask, p, visits)?;
                    if bits.count_ones() > 2
                        && topology.euler_invariant(bits)
                        && topology.connected(bits)
                    {
                        candidates.push(p);
                    }
                }
            }
            for &p in &candidates {
                let bits = sample(cx, grid, mask, p, visits)?;
                // Full simple-point and endpoint recheck prevents deleting a
                // component or opening a tunnel after adjacent candidates move.
                if bits.count_ones() > 2
                    && topology.connected(bits)
                    && topology.euler_invariant(bits)
                {
                    mask[p] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(());
        }
    }
}

/// Suppress a diagonal shortcut when an occupied intermediate voxel already
/// connects the pair. This contracts triangle edges around digital junctions,
/// while retaining genuine 8/26-connected diagonal branches and unit lengths.
fn branch_neighbors(grid: &Grid, mask: &[bool], p: usize, out: &mut Vec<usize>) {
    out.clear();
    let coords = grid.coordinates(p);
    for off in &grid.offsets {
        let Some(q) = grid.step(p, &coords, off) else {
            continue;
        };
        if !mask[q] {
            continue;
        }
        let shortcut = off.axes > 1
            && grid.offsets.iter().any(|mid| {
                mid.axes < off.axes
                    && mid
                        .delta
                        .iter()
                        .zip(&off.delta)
                        .all(|(&a, &b)| a == 0 || a == b)
                    && grid.step(p, &coords, mid).is_some_and(|s| mask[s])
            });
        if !shortcut {
            out.push(q);
        }
    }
}

fn prune(cx: &Cx, grid: &Grid, mask: &mut [bool], min: f64, visits: &mut usize) -> Result<()> {
    if min <= 1. {
        return Ok(());
    }
    let mut degree = vec![0u8; mask.len()];
    let mut neighbors = Vec::with_capacity(grid.offsets.len());
    let mut path = Vec::new();
    let mut remove = vec![false; mask.len()];
    loop {
        remove.fill(false);
        for p in 0..mask.len() {
            visit(cx, visits)?;
            degree[p] = 0;
            if mask[p] {
                branch_neighbors(grid, mask, p, &mut neighbors);
                degree[p] = neighbors.len() as u8;
            }
        }
        let mut changed = false;
        for start in 0..mask.len() {
            visit(cx, visits)?;
            if degree[start] != 1 {
                continue;
            }
            path.clear();
            let (mut p, mut prev) = (start, usize::MAX);
            loop {
                visit(cx, visits)?;
                path.push(p);
                branch_neighbors(grid, mask, p, &mut neighbors);
                let Some(q) = neighbors.iter().copied().find(|&q| q != prev) else {
                    break;
                };
                if degree[q] >= 3 {
                    // Do not prune whole isolated endpoint-to-endpoint objects.
                    if (path.len() as f64) < min {
                        for &r in &path {
                            remove[r] = true;
                        }
                        changed = true;
                    }
                    break;
                }
                if degree[q] != 2 {
                    break;
                }
                prev = p;
                p = q;
            }
        }
        if !changed {
            return Ok(());
        }
        for (p, &delete) in remove.iter().enumerate() {
            if delete {
                mask[p] = false;
            }
        }
    }
}

pub(super) fn bwskel(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() != 1 && args.len() != 3 {
        return cx.err("expected bwskel(BW) or bwskel(BW, 'MinBranchLength', N)");
    }
    let Value::Logical(bw) = &args[0] else {
        return cx.err("BW must be a 2-D or 3-D logical array");
    };
    if bw.dims().len() > 3 {
        return cx.err("BW must be a 2-D or 3-D logical array");
    }
    let min = if args.len() == 3 {
        if !text_of(&args[1]).is_some_and(|s| s.eq_ignore_ascii_case("MinBranchLength")) {
            return cx.err("unknown option; expected 'MinBranchLength'");
        }
        let v = scalar(cx, &args[2], "MinBranchLength")?;
        if !v.is_finite() || v < 0. || v.fract() != 0. {
            return cx.err("MinBranchLength must be a finite nonnegative integer");
        }
        v
    } else {
        0.
    };
    workspace(cx, bw.data().len(), 8)?;
    let grid = Grid::new(cx, &bw.dims(), None, false)?;
    let mut mask: Vec<bool> = bw.data().iter().map(|&b| b != 0).collect();
    let mut visits = 0;
    thin(cx, &grid, &mut mask, &mut visits)?;
    prune(cx, &grid, &mut mask, min, &mut visits)?;
    let data = mask.into_iter().map(|b| f64::from(u8::from(b))).collect();
    value(
        cx,
        Img {
            dims: bw.dims().to_vec(),
            data,
            kind: Kind::Logical,
        },
    )
}
