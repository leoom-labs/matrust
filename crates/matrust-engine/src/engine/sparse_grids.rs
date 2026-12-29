//! Numbered grids of plane regions (`numgrid`) and the five-point Laplacian
//! on such a grid (`delsq`).
use super::{Engine, Value, sparse_fns};
use crate::{Matrix, Result, sparse::SparseMatrix};

pub(super) fn call(engine: &mut Engine, name: &str, args: &[Value]) -> Result<Value> {
    if name == "numgrid" {
        numgrid(engine, args)
    } else {
        delsq(engine, args)
    }
}

/// numgrid(R, n): the grid points inside region R of the square from -1 to 1,
/// numbered down the columns; all others, and the border, are zero.
fn numgrid(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    let [region, size] = args else {
        return Err(if args.len() < 2 {
            "Not enough input arguments.".into()
        } else {
            "Too many input arguments.".into()
        });
    };
    let region = engine.text_value(region.clone())?;
    let n = engine.real_arg("numgrid", size)?.as_scalar()?;
    if !(n.is_finite() && n >= 1. && n.fract() == 0.) {
        return Err("numgrid: the grid size must be a positive whole number".into());
    }
    let cells = n * n;
    if cells > crate::matrix::MAX_ELEMENTS as f64 {
        return Err("numgrid: the grid is too large".into());
    }
    engine.preflight_elements(cells as usize)?;
    let n = n as usize;
    // Twice the distance from the middle, in grid steps: whole numbers, so a
    // point exactly on a boundary is never taken as inside.
    let last = n as i64 - 1;
    let place = |index: usize| 2 * index as i64 - last;
    let inside = |row: usize, col: usize| {
        let (y, x) = (place(row), place(col));
        match region.as_str() {
            "S" => true,
            "L" => x > 0 || y < 0,
            _ => x * x + y * y < last * last,
        }
    };
    match region.as_str() {
        "S" | "L" | "D" => {}
        "A" | "B" | "C" | "H" | "N" => {
            return Err(format!(
                "numgrid: region '{region}' is not implemented; use 'S' (square), 'L' (L shape) or 'D' (disc)"
            ));
        }
        _ => {
            return Err(format!(
                "numgrid: unknown region '{region}'; use 'S' (square), 'L' (L shape) or 'D' (disc)"
            ));
        }
    }
    let mut grid = vec![0.; n * n];
    let mut count = 0.;
    for col in 1..n.saturating_sub(1) {
        engine.check_cancel()?;
        for row in 1..n - 1 {
            if inside(row, col) {
                count += 1.;
                grid[col * n + row] = count;
            }
        }
    }
    Ok(Value::Matrix(Matrix::from_column_vec(n, n, grid)?))
}

/// delsq(G): 4 on the diagonal and -1 for every pair of neighbours in G.
fn delsq(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    let [grid] = args else {
        return Err(if args.is_empty() {
            "Not enough input arguments.".into()
        } else {
            "Too many input arguments.".into()
        });
    };
    let grid = engine.real_arg("delsq", grid)?;
    if grid.is_nd() {
        return Err("delsq: the grid must be a matrix".into());
    }
    let (rows, data) = (grid.rows(), grid.data());
    let points = data.iter().filter(|&&number| number != 0.).count();
    engine.preflight_elements(points.saturating_mul(6))?;
    let mut seen = vec![false; points];
    for &number in data.iter().filter(|&&number| number != 0.) {
        let place = (number >= 1. && number <= points as f64 && number.fract() == 0.)
            .then(|| number as usize - 1);
        if place.is_none_or(|place| std::mem::replace(&mut seen[place], true)) {
            return Err(
                "delsq: the points of the grid must be numbered 1, 2, 3, ... as numgrid does"
                    .into(),
            );
        }
    }
    let mut entries = Vec::with_capacity(points * 5);
    for (at, &number) in data.iter().enumerate() {
        if at % 65_536 == 0 {
            engine.check_cancel()?;
        }
        if number == 0. {
            continue;
        }
        let here = number as usize - 1;
        entries.push((here, here, 4.));
        // The neighbours below and to the right; each pair gives two entries.
        let below = ((at + 1) % rows != 0).then_some(at + 1);
        let right = (at + rows < data.len()).then_some(at + rows);
        for other in [below, right].into_iter().flatten() {
            if data[other] != 0. {
                let there = data[other] as usize - 1;
                entries.push((here, there, -1.));
                entries.push((there, here, -1.));
            }
        }
    }
    let matrix = SparseMatrix::from_triplets(points, points, &entries, false, &engine.cancel)?;
    Ok(sparse_fns::wrap(matrix))
}
