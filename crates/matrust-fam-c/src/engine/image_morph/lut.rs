//! Binary neighbourhood lookup tables and bit packing: `makelut`, `bwlookup`,
//! `applylut`, `bwhitmiss`, `bwpack`, `bwunpack`.
//!
//! Clean room: behaviour from the public documentation of these functions
//! (index weights, output classes, sizes). Neighbourhood index of a pixel:
//! element i of the n-by-n block (column-major) has weight 2^(i-1); the 3-by-3
//! block is centred on the pixel, the 2-by-2 block has the pixel in its upper
//! left corner (origin floor((n+1)/2)); pixels outside the image are 0.
//! Hit-or-miss follows its documented equivalent imerode(BW,SE1) & imerode(~BW,SE2),
//! so a pixel outside the image never rules a match out.
use super::strel::{Se, se_arg};
use super::{Cx, Img, Kind, check_elements, image_2d, mask_2d, mask_value, numbers, value};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};

/// Side of a lookup table's block from its length.
fn side(cx: &Cx, len: usize) -> Result<usize> {
    match len {
        16 => Ok(2),
        512 => Ok(3),
        _ => cx.err(format!("LUT must have 16 or 512 elements (got {len})")),
    }
}

/// `lut = makelut(fun, n, P1, ...)`: entry k+1 is fun(block) for the logical
/// n-by-n block whose bits are k.
pub(super) fn makelut(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    let [fun, n, extra @ ..] = args else {
        return Err("makelut: expected makelut(fun, n, ...)".into());
    };
    let Value::Container(Array::Handle(handle)) = fun else {
        return Err("makelut: fun must be a function handle".into());
    };
    let n = match n {
        Value::Matrix(m) if m.data().len() == 1 => m.data()[0],
        Value::Container(Array::Typed(t)) => match t.to_f64_vec_within(4).as_deref() {
            Ok([v]) => *v,
            _ => f64::NAN,
        },
        _ => f64::NAN,
    };
    let n = if n == 2. {
        2
    } else if n == 3. {
        3
    } else {
        return Err("makelut: n must be 2 or 3".into());
    };
    let cells = n * n;
    let entries = 1usize << cells;
    let mut lut = Vec::with_capacity(entries);
    for k in 0..entries {
        e.check_cancel()?;
        let bits = (0..cells).map(|i| u8::from((k >> i) & 1 == 1)).collect();
        let block = LogicalMatrix::from_column_vec(n, n, bits, &e.cancel)?;
        let mut call_args = Vec::with_capacity(1 + extra.len());
        call_args.push(Value::Logical(block));
        call_args.extend_from_slice(extra);
        // Same call pattern as invoke_handle_raw in src/engine/pde_solve.rs:751:
        // the table's own evaluations do not count against the caller's budget.
        let evaluated = e.evaluated_elements;
        let result = e.call_handle(handle, call_args, 1, None, out);
        e.evaluated_elements = evaluated;
        let result = result?
            .into_iter()
            .next()
            .ok_or("makelut: fun must return a value")?;
        let v = match &result {
            Value::Matrix(m) => m.data().to_vec(),
            Value::Logical(l) => l.data().iter().map(|&b| f64::from(b)).collect(),
            Value::Container(Array::Typed(t)) => t.to_f64_vec_within(2)?,
            Value::Container(Array::Numeric(m)) => m.data().to_vec(),
            Value::Container(Array::Logical(l)) => l.data().iter().map(|&b| f64::from(b)).collect(),
            _ => return Err("makelut: fun must return a real numeric or logical scalar".into()),
        };
        let [v] = v.as_slice() else {
            return Err("makelut: fun must return a scalar".into());
        };
        lut.push(*v);
    }
    Ok(Value::Matrix(Matrix::from_column_vec(entries, 1, lut)?))
}

/// Neighbourhood index of every pixel for an n-by-n block (n = 2 or 3).
fn indices(cx: &Cx, rows: usize, cols: usize, mask: &[bool], n: usize) -> Result<Vec<usize>> {
    // (drow, dcol) of block element i, column-major; the origin is
    // element (floor((n+1)/2), floor((n+1)/2)), i.e. offset (n-1)/2.
    let o = (n as isize - 1) / 2;
    let offsets: Vec<(isize, isize)> = (0..n * n)
        .map(|i| ((i % n) as isize - o, (i / n) as isize - o))
        .collect();
    let mut idx = Vec::with_capacity(rows * cols);
    for c in 0..cols {
        for r in 0..rows {
            let p = c * rows + r;
            cx.poll(p)?;
            let mut k = 0usize;
            for (bit, &(dr, dc)) in offsets.iter().enumerate() {
                let (rr, cc) = (r as isize + dr, c as isize + dc);
                if rr >= 0
                    && cc >= 0
                    && (rr as usize) < rows
                    && (cc as usize) < cols
                    && mask[cc as usize * rows + rr as usize]
                {
                    k |= 1 << bit;
                }
            }
            idx.push(k);
        }
    }
    Ok(idx)
}

/// `A = bwlookup(BW, lut)` (class of lut) and `A = applylut(BW, lut)`
/// (logical when lut is all 0/1, uint8 when all integers in 0..255, else double).
pub(super) fn bwlookup(cx: &Cx, args: &[Value], legacy: bool) -> Result<Value> {
    let [bw, lut] = args else {
        return cx.err("expected two inputs (BW, LUT)");
    };
    let (rows, cols, mask) = mask_2d(cx, bw)?;
    let lut = super::image(cx, lut)?;
    let n = side(cx, lut.len())?;
    let kind = if legacy {
        if lut.data.iter().all(|&v| v == 0. || v == 1.) {
            Kind::Logical
        } else if lut
            .data
            .iter()
            .all(|&v| v.fract() == 0. && (0. ..=255.).contains(&v))
        {
            Kind::Int(NumericClass::Uint8)
        } else {
            Kind::Double
        }
    } else {
        lut.kind
    };
    check_elements(cx, rows * cols)?;
    let idx = indices(cx, rows, cols, &mask, n)?;
    let data = idx.into_iter().map(|k| lut.data[k]).collect();
    value(
        cx,
        Img {
            dims: vec![rows, cols],
            data,
            kind,
        },
    )
}

/// `BW2 = bwhitmiss(BW, SE1, SE2)` or `bwhitmiss(BW, INTERVAL)`.
pub(super) fn bwhitmiss(cx: &Cx, args: &[Value]) -> Result<Value> {
    let (hit, miss) = match args {
        [_, se1, se2] => (se_arg(cx, se1)?, se_arg(cx, se2)?),
        [_, interval] => {
            let dims = interval.dims();
            if dims.len() > 2 {
                return cx.err("INTERVAL must be a 2-D array");
            }
            let v = numbers(cx, interval, "INTERVAL")?;
            if v.iter().any(|&x| x != 0. && x != 1. && x != -1.) {
                return cx.err("INTERVAL must contain only 1, 0 and -1");
            }
            let (rows, cols) = (dims[0], dims[1]);
            let hit = Se {
                rows,
                cols,
                mask: v.iter().map(|&x| x == 1.).collect(),
            };
            let miss = Se {
                rows,
                cols,
                mask: v.iter().map(|&x| x == -1.).collect(),
            };
            (hit, miss)
        }
        _ => return cx.err("expected bwhitmiss(BW, SE1, SE2) or bwhitmiss(BW, INTERVAL)"),
    };
    let (rows, cols, mask) = mask_2d(cx, &args[0])?;
    check_elements(cx, rows * cols)?;
    let hit = hit.offsets();
    let miss = miss.offsets();
    // Erosion semantics: a neighbour outside the image satisfies both tests.
    let all = |r: usize, c: usize, offs: &[(isize, isize)], want: bool| {
        offs.iter().all(|&(dr, dc)| {
            let (rr, cc) = (r as isize + dr, c as isize + dc);
            rr < 0
                || cc < 0
                || rr as usize >= rows
                || cc as usize >= cols
                || mask[cc as usize * rows + rr as usize] == want
        })
    };
    let mut res = Vec::with_capacity(rows * cols);
    for c in 0..cols {
        for r in 0..rows {
            cx.poll(c * rows + r)?;
            res.push(all(r, c, &hit, true) && all(r, c, &miss, false));
        }
    }
    mask_value(cx, rows, cols, &res)
}

/// `BWP = bwpack(BW)`: uint32 words, 32 rows per word, least significant bit first.
pub(super) fn bwpack(cx: &Cx, args: &[Value]) -> Result<Value> {
    let [bw] = args else {
        return cx.err("expected one input (BW)");
    };
    let (rows, cols, mask) = mask_2d(cx, bw)?;
    let words = rows.div_ceil(32);
    check_elements(cx, words * cols)?;
    let mut data = vec![0u32; words * cols];
    for c in 0..cols {
        cx.poll(c * rows)?;
        for r in 0..rows {
            if mask[c * rows + r] {
                data[c * words + r / 32] |= 1 << (r % 32);
            }
        }
    }
    let t = TypedArray::from_reals(
        NumericClass::Uint32,
        words,
        cols,
        data.into_iter().map(f64::from),
    )?;
    Ok(Value::Container(Array::Typed(t)))
}

/// `BW = bwunpack(BWP, M)`: inverse of bwpack; M defaults to 32*size(BWP,1).
pub(super) fn bwunpack(cx: &Cx, args: &[Value]) -> Result<Value> {
    let (packed, m) = match args {
        [p] => (p, None),
        [p, m] => (p, Some(m)),
        _ => return cx.err("expected bwunpack(BWP) or bwunpack(BWP, M)"),
    };
    let img = image_2d(cx, packed)?;
    if img.kind != Kind::Int(NumericClass::Uint32) {
        return cx.err("BWP must be a uint32 array");
    }
    let (words, cols) = (img.rows(), img.cols());
    let rows = match m {
        None => words * 32,
        Some(m) => {
            let m = super::scalar(cx, m, "M")?;
            if !(m >= 0. && m.fract() == 0.) {
                return cx.err("M must be a nonnegative integer");
            }
            if m > (words * 32) as f64 {
                return cx.err(format!("M must not exceed 32*size(BWP,1) = {}", words * 32));
            }
            m as usize
        }
    };
    check_elements(cx, rows * cols)?;
    let mut res = Vec::with_capacity(rows * cols);
    for c in 0..cols {
        cx.poll(c * rows)?;
        for r in 0..rows {
            let w = img.data[c * words + r / 32] as u32;
            res.push((w >> (r % 32)) & 1 == 1);
        }
    }
    mask_value(cx, rows, cols, &res)
}
