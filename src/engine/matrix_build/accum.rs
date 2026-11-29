//! `accumarray`: grouping of VAL by the rows of SUBS. Real VAL with a built-in
//! reduction keeps its own loop; complex VAL, the sparse output flag and
//! general function handles group the observations first.
use super::{Reduction, arity, matrix_value};
use crate::engine::{Engine, Execution, Value};
use crate::sparse;
use crate::{Array, CellArray, Complex64, ComplexMatrix, LogicalMatrix, Matrix, Result};
use std::sync::Arc;

const REDUCTIONS: &str =
    "accumarray supports only the functions sum, max, min and prod (given as text, e.g. 'max')";

/// Function argument of accumarray: a built-in reduction, or a handle to call per group.
enum Fun {
    Builtin(Reduction),
    Handle(crate::FunctionHandle),
}

fn accum_fun(value: Option<&Value>) -> Result<Fun> {
    let named = |name: &str| match name {
        "sum" => Some(Reduction::Sum),
        "max" => Some(Reduction::Max),
        "min" => Some(Reduction::Min),
        "prod" => Some(Reduction::Prod),
        _ => None,
    };
    Ok(match value {
        None => Fun::Builtin(Reduction::Sum),
        Some(Value::Matrix(m)) if m.is_empty() => Fun::Builtin(Reduction::Sum),
        Some(Value::Text(name) | Value::QuotedString(name)) => {
            Fun::Builtin(named(name).ok_or(REDUCTIONS)?)
        }
        Some(Value::Container(Array::Handle(h))) => match h.anonymous_parts() {
            None => match named(h.func2str()) {
                Some(r) => Fun::Builtin(r),
                None => Fun::Handle(h.clone()),
            },
            Some(_) => Fun::Handle(h.clone()),
        },
        Some(_) => return Err(REDUCTIONS.into()),
    })
}

/// True when the call needs to evaluate a function handle (anonymous or not a
/// built-in reduction), so it must run with an execution context.
pub(in crate::engine) fn accum_needs_call(args: &[Value]) -> bool {
    matches!(accum_fun(args.get(3)), Ok(Fun::Handle(_)))
}

/// The output slot (column-major) of every observation and the output size.
struct Layout {
    slots: Vec<usize>,
    size: (usize, usize),
    dims: Vec<usize>,
}

fn accum_shape(value: Value, dims: &[usize]) -> Result<Value> {
    if dims.len() <= 2 {
        return Ok(value);
    }
    Ok(match value {
        Value::Matrix(a) => Value::Matrix(a.with_dims(dims)?),
        Value::Complex(a) => Value::Complex(a.with_dims(dims)?),
        Value::Logical(a) => Value::Logical(a.with_dims(dims)?),
        _ => return Err("accumarray: unsupported N-D output".into()),
    })
}

/// Observation order grouped by slot: stable, so each group keeps input order.
fn accum_groups(slots: &[usize]) -> Result<Vec<u32>> {
    if slots.len() > u32::MAX as usize {
        return Err("accumarray: too many rows in SUBS for this form".into());
    }
    let mut order: Vec<u32> = (0..slots.len() as u32).collect();
    order.sort_by_key(|&o| slots[o as usize]);
    Ok(order)
}

fn reduce_real(reduction: Reduction, current: f64, v: f64) -> f64 {
    match reduction {
        Reduction::Sum => current + v,
        Reduction::Prod => current * v,
        // max/min ignore NaN unless the group is all NaN
        Reduction::Max => {
            if current.is_nan() || !(v.is_nan() || current >= v) {
                v
            } else {
                current
            }
        }
        Reduction::Min => {
            if current.is_nan() || !(v.is_nan() || current <= v) {
                v
            } else {
                current
            }
        }
    }
}

/// MATLAB orders complex values by magnitude, then by phase angle in (-pi, pi].
fn complex_greater(a: Complex64, b: Complex64) -> bool {
    let (ma, mb) = (a.norm(), b.norm());
    ma > mb || (ma == mb && a.arg() > b.arg())
}

fn reduce_complex(reduction: Reduction, current: Complex64, v: Complex64) -> Complex64 {
    let nan = |z: Complex64| z.re.is_nan() || z.im.is_nan();
    match reduction {
        Reduction::Sum => current + v,
        Reduction::Prod => current * v,
        Reduction::Max | Reduction::Min => {
            if nan(v) {
                return current;
            }
            if nan(current) {
                return v;
            }
            let replace = if matches!(reduction, Reduction::Max) {
                complex_greater(v, current)
            } else {
                complex_greater(current, v)
            };
            if replace { v } else { current }
        }
    }
}

impl Engine {
    /// SUBS, VAL shape and SZ checks shared by every accumarray form.
    fn accum_layout(&self, args: &[Value], vals_shape: (usize, usize)) -> Result<Layout> {
        let Value::Matrix(subs) = &args[0] else {
            return Err(
                "First input SUBS must be a real, full, numeric matrix or a cell vector.".into(),
            );
        };
        // Rows of SUBS are observations; a single row of 2+ entries is one subscript.
        let (observations, d) = (subs.rows(), subs.cols());
        if d > 32 {
            return Err("accumarray: at most 32 dimensions are supported".into());
        }
        if d == 0 {
            return Err(
                "First input SUBS must be a real, full, numeric matrix with at least one column."
                    .into(),
            );
        }
        for &v in subs.data() {
            if !(v >= 1. && v.fract() == 0. && v < 4.0e15) {
                return Err("First input SUBS must contain positive integer subscripts.".into());
            }
        }
        let vals_len = vals_shape.0 * vals_shape.1;
        if !(vals_len == 1 || vals_len == observations) || (vals_shape.0 > 1 && vals_shape.1 > 1) {
            return Err("Second input VAL must be a vector with one element for each row in SUBS, or a scalar.".into());
        }
        let mut extent = vec![0usize; d];
        for (column, slot) in extent.iter_mut().enumerate() {
            *slot = subs.data()[column * observations..(column + 1) * observations]
                .iter()
                .fold(0., |a: f64, &b| a.max(b)) as usize;
        }
        if d == 1 {
            extent.push(1);
        }
        let dims = match args.get(2) {
            Some(v) if !matches!(v, Value::Matrix(m) if m.is_empty()) => {
                let s = self.matbuild_real("accumarray", v)?;
                let ok = s
                    .data()
                    .iter()
                    .all(|&x| x >= 0. && x.fract() == 0. && x < 4.0e15);
                if d == 1 && !(ok && s.len() == 2 && s.data()[1] == 1.) {
                    return Err("When SUBS is a column vector, the third input SZ must be of the form [N 1].".into());
                }
                if !ok || s.len() != d.max(2) || (s.rows() > 1 && s.cols() > 1) {
                    return Err("Third input SZ must have one element per column of SUBS.".into());
                }
                let dims: Vec<usize> = s.data().iter().map(|&x| x as usize).collect();
                if dims.iter().zip(&extent).any(|(&a, &b)| a < b) {
                    return Err(
                        "First input SUBS and third input SZ must satisfy ALL(MAX(SUBS)<=SZ)."
                            .into(),
                    );
                }
                dims
            }
            _ => extent,
        };
        let count = dims
            .iter()
            .try_fold(1usize, |a, &b| a.checked_mul(b))
            .ok_or("accumarray: output size overflows the addressable element count")?;
        let cols = dims[1..]
            .iter()
            .try_fold(1usize, |a, &b| a.checked_mul(b))
            .ok_or("accumarray: output size overflows the addressable element count")?;
        let size = (dims[0], cols);
        let mut slots = Vec::with_capacity(observations);
        for o in 0..observations {
            if o % 8192 == 0 {
                self.check_cancel()?;
            }
            let mut stride = 1usize;
            let mut slot = 0usize;
            for (column, &len) in dims.iter().take(d).enumerate() {
                slot += (subs.data()[column * observations + o] as usize - 1) * stride;
                stride *= len;
            }
            debug_assert!(slot < count);
            slots.push(slot);
        }
        // Trailing singleton dims do not make the output N-D (subs [1 1 1] give a 2-D result).
        let mut dims = dims;
        while dims.len() > 2 && dims.last() == Some(&1) {
            dims.pop();
        }
        Ok(Layout { slots, size, dims })
    }

    fn accum_sparse_flag(&self, args: &[Value]) -> Result<bool> {
        match args.get(5) {
            None => Ok(false),
            Some(Value::Matrix(m)) if m.is_empty() => Ok(false),
            Some(v) => {
                let x = self.matbuild_scalar("accumarray", v).map_err(
                    |_| "Sixth input ISSPARSE must be a real scalar logical or numeric value.",
                )?;
                if x.is_nan() {
                    return Err("NaN cannot be converted to logical".into());
                }
                Ok(x != 0.)
            }
        }
    }

    /// `accumarray` without an execution context: built-in reductions only.
    pub(super) fn matbuild_accumarray(&mut self, args: &[Value]) -> Result<Value> {
        arity(args, 2, 6)?;
        if let Value::Complex(vals) = &args[1] {
            return self.accum_complex(args, vals);
        }
        let vals = self.matbuild_real("accumarray", &args[1])?;
        let layout = self.accum_layout(args, (vals.rows(), vals.cols()))?;
        let Fun::Builtin(reduction) = accum_fun(args.get(3))? else {
            return Err("accumarray: this function handle needs an evaluation context".into());
        };
        let fill = match args.get(4) {
            None => 0.,
            Some(Value::Matrix(m)) if m.is_empty() => 0.,
            Some(v) => self.matbuild_scalar("accumarray", v)?,
        };
        let value_at = |o: usize| {
            if vals.len() == 1 {
                vals.data()[0]
            } else {
                vals.data()[o]
            }
        };
        let Layout { slots, size, dims } = layout;
        if self.accum_sparse_flag(args)? {
            if dims.len() > 2 {
                return Err("accumarray: sparse output requires at most two dimensions".into());
            }
            if fill != 0. {
                return Err("accumarray: a sparse output needs fill value 0".into());
            }
            sparse::check_shape(size.0, size.1, slots.len() as u64)?;
            super::super::sparse_fns::preflight_csc(self, size.1, slots.len())?;
            let order = accum_groups(&slots)?;
            let mut b = sparse::Builder::new(size.0, size.1, false, 0)?;
            let mut column = 0;
            let mut i = 0;
            while i < order.len() {
                if i % 8192 == 0 {
                    self.check_cancel()?;
                }
                let slot = slots[order[i] as usize];
                let mut acc = value_at(order[i] as usize);
                i += 1;
                while i < order.len() && slots[order[i] as usize] == slot {
                    acc = reduce_real(reduction, acc, value_at(order[i] as usize));
                    i += 1;
                }
                while column < slot / size.0.max(1) {
                    b.end_column();
                    column += 1;
                }
                b.push(slot % size.0, acc)?;
            }
            while column < size.1 {
                b.end_column();
                column += 1;
            }
            self.sparse.seen = true;
            return Ok(Value::Container(Array::Sparse(b.finish())));
        }
        self.matbuild_budget(size.0, size.1)?;
        let mut cells = vec![f64::NAN; size.0 * size.1];
        let mut seen = vec![false; size.0 * size.1];
        for (o, &slot) in slots.iter().enumerate() {
            if o % 8192 == 0 {
                self.check_cancel()?;
            }
            let v = value_at(o);
            if !seen[slot] {
                seen[slot] = true;
                cells[slot] = v;
                continue;
            }
            cells[slot] = reduce_real(reduction, cells[slot], v);
        }
        for (cell, &hit) in cells.iter_mut().zip(&seen) {
            if !hit {
                *cell = fill;
            }
        }
        accum_shape(matrix_value(size.0, size.1, cells)?, &dims)
    }

    /// Complex double VAL with a built-in reduction. A result whose imaginary
    /// parts are all zero is real, as for other complex arithmetic.
    fn accum_complex(&mut self, args: &[Value], vals: &ComplexMatrix) -> Result<Value> {
        let Layout { slots, size, dims } = self.accum_layout(args, (vals.rows(), vals.cols()))?;
        let Fun::Builtin(reduction) = accum_fun(args.get(3))? else {
            return Err("accumarray: this function handle needs an evaluation context".into());
        };
        let fill = self.accum_complex_fill(args.get(4))?;
        if self.accum_sparse_flag(args)? {
            if dims.len() > 2 {
                return Err("accumarray: sparse output requires at most two dimensions".into());
            }
            return Err(
                "accumarray: complex sparse output is not supported yet (sparse arrays hold real or logical values)"
                    .into(),
            );
        }
        self.matbuild_budget(size.0, size.1)?;
        let n = size.0 * size.1;
        self.preflight_elements(n.saturating_mul(2).saturating_add(n.div_ceil(8)))?;
        let data = vals.data();
        let value_at = |o: usize| if data.len() == 1 { data[0] } else { data[o] };
        let mut cells = vec![Complex64::new(f64::NAN, 0.); size.0 * size.1];
        let mut seen = vec![false; size.0 * size.1];
        for (o, &slot) in slots.iter().enumerate() {
            if o % 8192 == 0 {
                self.check_cancel()?;
            }
            let v = value_at(o);
            if !seen[slot] {
                seen[slot] = true;
                cells[slot] = v;
            } else {
                cells[slot] = reduce_complex(reduction, cells[slot], v);
            }
        }
        for (cell, &hit) in cells.iter_mut().zip(&seen) {
            if !hit {
                *cell = fill;
            }
        }
        accum_shape(
            self.narrowed(ComplexMatrix::from_column_vec(
                size.0,
                size.1,
                cells,
                &self.cancel,
            )?)?,
            &dims,
        )
    }

    fn accum_complex_fill(&self, v: Option<&Value>) -> Result<Complex64> {
        Ok(match v {
            None => Complex64::new(0., 0.),
            Some(Value::Matrix(m)) if m.is_empty() => Complex64::new(0., 0.),
            Some(Value::Complex(z)) if z.len() == 1 => z.data()[0],
            Some(v) => Complex64::new(self.matbuild_scalar("accumarray", v)?, 0.),
        })
    }

    /// `accumarray(subs, val, sz, fun, ...)` with a function handle that is not
    /// a built-in reduction: `fun` gets each group's values as a column vector
    /// (in input order) and must return a scalar; a 1x1 cell result gives a
    /// cell array output (`@(x){x}`).
    pub(in crate::engine) fn matbuild_accumarray_apply(
        &mut self,
        args: &[Value],
        out: &mut Execution,
    ) -> Result<Value> {
        arity(args, 2, 6)?;
        let Fun::Handle(handle) = accum_fun(args.get(3))? else {
            return self.matbuild_accumarray(args);
        };
        let complex = match &args[1] {
            Value::Complex(z) => Some(z.clone()),
            _ => None,
        };
        let real = match &complex {
            Some(_) => None,
            None => Some(self.matbuild_real("accumarray", &args[1])?),
        };
        let shape = match (&complex, &real) {
            (Some(z), _) => (z.rows(), z.cols()),
            (_, Some(m)) => (m.rows(), m.cols()),
            _ => unreachable!(),
        };
        let Layout { slots, size, dims } = self.accum_layout(args, shape)?;
        let sparse_out = self.accum_sparse_flag(args)?;
        if sparse_out && dims.len() > 2 {
            return Err("accumarray: sparse output requires at most two dimensions".into());
        }
        let order = accum_groups(&slots)?;
        // Group results in slot order.
        let mut results: Vec<(usize, Value)> = Vec::new();
        let mut i = 0;
        while i < order.len() {
            self.check_cancel()?;
            let slot = slots[order[i] as usize];
            let start = i;
            while i < order.len() && slots[order[i] as usize] == slot {
                i += 1;
            }
            let members = &order[start..i];
            let group = match (&complex, &real) {
                (Some(z), _) => {
                    let d = z.data();
                    let at = |o: u32| if d.len() == 1 { d[0] } else { d[o as usize] };
                    // MATLAB passes complex VAL as complex data, also when real-valued.
                    Value::Complex(ComplexMatrix::from_column_vec(
                        members.len(),
                        1,
                        members.iter().map(|&o| at(o)).collect(),
                        &self.cancel,
                    )?)
                }
                (_, Some(m)) => {
                    let d = m.data();
                    let at = |o: u32| if d.len() == 1 { d[0] } else { d[o as usize] };
                    Value::Matrix(Matrix::from_column_vec(
                        members.len(),
                        1,
                        members.iter().map(|&o| at(o)).collect(),
                    )?)
                }
                _ => unreachable!(),
            };
            let mut value = self.call_handle(&handle, vec![group], 1, None, out)?;
            if value.is_empty() || matches!(value[0], Value::Void) {
                return Err("accumarray: the function must return a value".into());
            }
            results.push((slot, value.swap_remove(0)));
        }
        let is_cell = results
            .first()
            .is_some_and(|(_, v)| matches!(v, Value::Container(Array::Cell(_))));
        if is_cell {
            if dims.len() > 2 {
                return Err("accumarray: N-D cell output is not supported yet".into());
            }
            if sparse_out {
                return Err("accumarray: a cell output cannot be sparse".into());
            }
            self.matbuild_budget(size.0, size.1)?;
            let fill: Arc<Array> = match args.get(4) {
                None => Arc::new(Array::Numeric(Matrix::filled(0, 0, 0.)?)),
                Some(v) => Arc::new(v.clone().array(&self.cancel)?),
            };
            let mut cells = vec![fill; size.0 * size.1];
            for (slot, v) in results {
                let Value::Container(Array::Cell(c)) = v else {
                    return Err("accumarray: the function must return a 1x1 cell for every group when any group returns a cell".into());
                };
                if c.len() != 1 {
                    return Err(
                        "accumarray: the function must return a scalar (1x1 cell) for every group"
                            .into(),
                    );
                }
                cells[slot] = c.get_linear(0)?.clone();
            }
            return Ok(Value::Container(Array::Cell(CellArray::from_shared(
                size.0,
                size.1,
                cells,
                &self.cancel,
            )?)));
        }
        let logical =
            !results.is_empty() && results.iter().all(|(_, v)| matches!(v, Value::Logical(_)));
        let mut cells = Vec::with_capacity(results.len());
        let mut any_complex = false;
        for (slot, v) in results {
            let z = match &v {
                Value::Matrix(m) if m.len() == 1 => Complex64::new(m.data()[0], 0.),
                Value::Logical(m) if m.len() == 1 => Complex64::new(f64::from(m.data()[0]), 0.),
                Value::Complex(m) if m.len() == 1 => {
                    any_complex = true;
                    m.data()[0]
                }
                Value::Matrix(_) | Value::Logical(_) | Value::Complex(_) => {
                    return Err("accumarray: the function must return a scalar for every group; use @(x){x} to collect groups in a cell array".into());
                }
                _ => {
                    return Err(
                        "accumarray: the function must return a double, logical or cell value"
                            .into(),
                    );
                }
            };
            cells.push((slot, z));
        }
        let fill = self.accum_complex_fill(args.get(4))?;
        if sparse_out {
            if any_complex || fill.im != 0. {
                return Err("accumarray: complex sparse output is not supported yet (sparse arrays hold real or logical values)".into());
            }
            if fill.re != 0. {
                return Err("accumarray: a sparse output needs fill value 0".into());
            }
            sparse::check_shape(size.0, size.1, cells.len() as u64)?;
            super::super::sparse_fns::preflight_csc(self, size.1, cells.len())?;
            let mut b = sparse::Builder::new(size.0, size.1, logical, cells.len())?;
            let mut column = 0;
            for (slot, z) in cells {
                while column < slot / size.0.max(1) {
                    b.end_column();
                    column += 1;
                }
                b.push(slot % size.0, z.re)?;
            }
            while column < size.1 {
                b.end_column();
                column += 1;
            }
            self.sparse.seen = true;
            return Ok(Value::Container(Array::Sparse(b.finish())));
        }
        self.matbuild_budget(size.0, size.1)?;
        self.preflight_elements((size.0 * size.1).saturating_mul(2))?;
        let mut data = vec![fill; size.0 * size.1];
        for (slot, z) in cells {
            data[slot] = z;
        }
        if logical && fill.im == 0. && (fill.re == 0. || fill.re == 1.) {
            let bytes = data.iter().map(|z| u8::from(z.re != 0.)).collect();
            return accum_shape(
                Value::Logical(LogicalMatrix::from_column_vec(
                    size.0,
                    size.1,
                    bytes,
                    &self.cancel,
                )?),
                &dims,
            );
        }
        if any_complex || fill.im != 0. {
            return accum_shape(
                self.narrowed(ComplexMatrix::from_column_vec(
                    size.0,
                    size.1,
                    data,
                    &self.cancel,
                )?)?,
                &dims,
            );
        }
        accum_shape(
            matrix_value(size.0, size.1, data.iter().map(|z| z.re).collect())?,
            &dims,
        )
    }
}
