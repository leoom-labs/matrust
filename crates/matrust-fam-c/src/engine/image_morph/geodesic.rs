//! Geodesic graph distances: Dijkstra with axis, unit diagonal, or Euclidean
//! neighbour weights. The mask is borrowed; paths never leave true pixels.
use super::fill::locations;
use super::nd::{Front, Grid, visit, workspace};
use super::{Cx, Img, Kind, numbers, text_of, value};
use crate::Result;
use crate::engine::Value;

pub(super) fn bwdistgeodesic(cx: &Cx, args: &[Value]) -> Result<Value> {
    if !(2..=4).contains(&args.len()) {
        return cx
            .err("expected (BW, mask), (BW, ind), or (BW, C, R), with optional trailing method");
    }
    let Value::Logical(bw) = &args[0] else {
        return cx.err("BW must be a logical array");
    };
    let n = bw.data().len();
    workspace(cx, n, 8)?;
    let mut rest = &args[1..];
    let method = if let Some(s) = rest.last().and_then(text_of) {
        rest = &rest[..rest.len() - 1];
        s.to_ascii_lowercase()
    } else {
        "chessboard".to_owned()
    };
    if !matches!(
        method.as_str(),
        "cityblock" | "chessboard" | "quasi-euclidean"
    ) {
        return cx.err("method must be 'cityblock', 'chessboard', or 'quasi-euclidean'");
    }
    let grid = Grid::new(cx, &bw.dims(), None, method == "cityblock")?;
    let seeds = match rest {
        [Value::Logical(mask)] => {
            if mask.dims() != bw.dims() {
                return cx.err("seed mask must have the same size as BW");
            }
            let mut seeds = Vec::new();
            for (p, &b) in mask.data().iter().enumerate() {
                cx.poll(p)?;
                if b != 0 {
                    seeds.push(p);
                }
            }
            seeds
        }
        [indices] => locations(cx, indices, &bw.dims(), false)?,
        [c, r] => {
            if bw.dims().len() != 2 {
                return cx.err("C,R seeds require a 2-D image");
            }
            for v in [c, r] {
                let d = v.dims();
                if d.len() != 2 || (d[0] > 1 && d[1] > 1) {
                    return cx.err("C and R must be vectors");
                }
                workspace(cx, d.iter().product(), 2)?;
            }
            let cols = numbers(cx, c, "C")?;
            let rows = numbers(cx, r, "R")?;
            if rows.len() != cols.len() {
                return cx.err("C and R must have the same length");
            }
            let mut seeds = Vec::with_capacity(rows.len());
            for (i, (&r, &c)) in rows.iter().zip(&cols).enumerate() {
                cx.poll(i)?;
                if !r.is_finite()
                    || !c.is_finite()
                    || r < 1.
                    || c < 1.
                    || r.fract() != 0.
                    || c.fract() != 0.
                    || r > bw.dims()[0] as f64
                    || c > bw.dims()[1] as f64
                {
                    return cx.err(
                        "C and R must contain valid positive integer column and row subscripts",
                    );
                }
                seeds.push((c as usize - 1) * bw.dims()[0] + r as usize - 1);
            }
            seeds
        }
        _ => return cx.err("expected one seed mask/index vector, or C and R vectors"),
    };
    let distance = bw
        .data()
        .iter()
        .map(|&b| if b == 0 { f64::NAN } else { f64::INFINITY })
        .collect();
    let mut front = Front::new(distance);
    for p in seeds {
        // A seed outside the foreground contributes no traversable source.
        if bw.data()[p] != 0 {
            front.set(p, 0.);
        }
    }
    let weights: Vec<f64> = grid
        .offsets
        .iter()
        .map(|o| {
            if method == "quasi-euclidean" {
                (o.axes as f64).sqrt()
            } else {
                1.
            }
        })
        .collect();
    let mut visits = 0;
    while let Some((p, d)) = front.pop() {
        let coords = grid.coordinates(p);
        for (off, &weight) in grid.offsets.iter().zip(&weights) {
            visit(cx, &mut visits)?;
            if let Some(q) = grid.step(p, &coords, off)
                && bw.data()[q] != 0
            {
                let candidate = d + weight;
                if candidate < front.distance[q] {
                    front.set(q, candidate);
                }
            }
        }
    }
    value(
        cx,
        Img {
            dims: bw.dims().to_vec(),
            data: front.distance,
            kind: Kind::Single,
        },
    )
}
