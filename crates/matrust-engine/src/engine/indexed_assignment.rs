//! Transactional typed indexed assignment, growth and literal [] deletion.
use super::{Engine, Execution, Value, indexing::Indices, stored_array::StoredArray};
use crate::{Array, Complex64, ComplexMatrix, NumericClass};
use crate::{Matrix, Result, matrix::MAX_ELEMENTS, syntax::Expr};
use rayon::prelude::*;

const CHUNK: usize = 8192;

/// An in-place overwrite skips assign_workspace_array. Fall back to that
/// publisher when a workspace needs cleanup or its limits have been lowered.
/// The caller must check that the original binding and shape still match and
/// that the write cannot increase its retained bytes.
pub(super) fn unchanged_write_fits(engine: &mut Engine, name: &str) -> bool {
    Engine::validate_workspace_name(name).is_ok()
        && engine.workspace_count() <= 10_000
        && !engine.logical_variables.contains_key(name)
        && !engine.complex_variables.contains_key(name)
        && (engine.variables.contains_key(name) != engine.container_variables.contains_key(name))
        && (engine.workspace_bytes_upper(0).is_some()
            || engine.workspace_bytes_exact() <= super::limits::memory_bytes(&engine.limits))
}

struct Promotion<'a, E> {
    source: &'a Array,
    element: fn(&Array, usize) -> E,
}

fn covers(indices: &Indices, bound: usize) -> bool {
    if indices.len() != bound {
        return false;
    }
    bound == 0
        || indices.contiguous() == Some(0)
        || matches!(indices, Indices::Stride {start,step:-1,..} if *start==bound-1)
}

fn all(len: usize) -> Indices {
    Indices::Stride {
        start: 0,
        step: 1,
        len,
    }
}

pub(super) fn infer_assignment_colons(
    first: &mut Indices,
    second: Option<&mut Indices>,
    source: (usize, usize),
    colons: (bool, bool),
) -> Result<()> {
    let (rows, cols) = source;
    let vector = rows == 1 || cols == 1;
    match (second, colons) {
        (None, (true, _)) => {
            if rows * cols != 0 && !vector {
                return Err("A new variable assigned through A(:) requires a vector".into());
            }
            *first = all(rows * cols);
        }
        (Some(second), (true, true)) => {
            *first = all(rows);
            *second = all(cols);
        }
        (Some(second), (true, false)) => {
            *first = all(match second.len() {
                0 => 0,
                1 if vector => rows * cols,
                _ => rows,
            });
        }
        (Some(second), (false, true)) => {
            *second = all(match first.len() {
                0 => 0,
                1 if vector => rows * cols,
                _ => cols,
            });
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn complex_assignment_element(source: &Array, index: usize) -> Complex64 {
    let real = match source {
        Array::Numeric(a) => a.data()[index],
        Array::Logical(a) => f64::from(a.data()[index]),
        Array::Character(a) => f64::from(a.units()[index]),
        Array::Typed(a) => a.real(index),
        Array::Complex(a) => return a.data()[index],
        _ => unreachable!("complex assignment source was validated"),
    };
    Complex64::new(real, 0.)
}

fn complex_assignment_single_element(source: &Array, index: usize) -> Complex64 {
    ComplexMatrix::round_to_single(complex_assignment_element(source, index))
}

impl Engine {
    fn replacement_buffer<T: StoredArray>(
        &self,
        len: usize,
        value: impl Fn(usize) -> T::Element + Sync,
    ) -> Result<Vec<T::Element>> {
        if len >= T::PAR_COPY && rayon::current_num_threads() > 1 {
            let mut output = self.stored_buffer::<T>(len, true)?;
            output.par_chunks_mut(CHUNK).enumerate().try_for_each(
                |(block, chunk)| -> Result<()> {
                    self.check_cancel()?;
                    for (i, out) in chunk.iter_mut().enumerate() {
                        *out = value(block * CHUNK + i);
                    }
                    Ok(())
                },
            )?;
            Ok(output)
        } else {
            let mut output = self.stored_buffer::<T>(len, false)?;
            for first in (0..len).step_by(CHUNK) {
                self.check_cancel()?;
                output.extend((first..(first + CHUNK).min(len)).map(&value));
            }
            Ok(output)
        }
    }

    fn copy_for_write<T: StoredArray>(
        &self,
        name: &str,
        shape: (usize, usize),
        len: usize,
    ) -> Result<Vec<T::Element>> {
        let old = T::lookup(self, name);
        let (nr, nc) = old.map_or((0, 0), |m| (m.rows(), m.cols()));
        if len >= T::PAR_COPY && rayon::current_num_threads() > 1 {
            let mut data = self.stored_buffer::<T>(len, true)?;
            data.par_chunks_mut(CHUNK).enumerate().try_for_each(
                |(block, chunk)| -> Result<()> {
                    self.check_cancel()?;
                    if let Some(old) = old {
                        let mut first = block * CHUNK;
                        let mut output = chunk;
                        while !output.is_empty() {
                            let (r, c) = (first % shape.0, first / shape.0);
                            let n = output.len().min(shape.0 - r);
                            let (head, tail) = output.split_at_mut(n);
                            if c < nc && r < nr {
                                let copied = n.min(nr - r);
                                head[..copied]
                                    .copy_from_slice(&old.data()[c * nr + r..c * nr + r + copied]);
                            }
                            output = tail;
                            first += n;
                        }
                    }
                    Ok(())
                },
            )?;
            Ok(data)
        } else {
            let mut data = self.stored_buffer::<T>(len, false)?;
            for c in 0..shape.1 {
                if c < nc {
                    for chunk in
                        old.expect("existing columns").data()[c * nr..(c + 1) * nr].chunks(CHUNK)
                    {
                        self.check_cancel()?;
                        data.extend_from_slice(chunk);
                    }
                }
                let end = (c + 1) * shape.0;
                while data.len() < end {
                    self.check_cancel()?;
                    data.resize((data.len() + CHUNK).min(end), T::Element::default());
                }
            }
            Ok(data)
        }
    }

    fn write_contiguous<T: StoredArray>(
        &self,
        destination: &mut [T::Element],
        values: &T,
        first_value: usize,
    ) -> Result<()> {
        for (block, chunk) in destination.chunks_mut(CHUNK).enumerate() {
            self.check_cancel()?;
            if values.len() == 1 {
                chunk.fill(values.data()[0]);
            } else {
                let first = first_value + block * CHUNK;
                chunk.copy_from_slice(&values.data()[first..first + chunk.len()]);
            }
        }
        Ok(())
    }

    fn index_extent(&self, indices: &Indices) -> Result<usize> {
        if indices.len() == 0 {
            return Ok(0);
        }
        match indices {
            Indices::Stride { len, .. } => Ok(indices.at(0).max(indices.at(len - 1)) + 1),
            Indices::LogicalStride { start, len, .. } => Ok(start + len),
            Indices::Mask(values, _) => Ok(values.last().map_or(0, |i| *i as usize + 1)),
            Indices::Explicit(values) => {
                let mut maximum = 0;
                for chunk in values.data().chunks(CHUNK) {
                    self.check_cancel()?;
                    for &value in chunk {
                        maximum = maximum.max(value as usize);
                    }
                }
                Ok(maximum)
            }
        }
    }

    fn write_budget<T: StoredArray>(
        &mut self,
        name: &str,
        shape: (usize, usize),
    ) -> Result<(usize, bool)> {
        let len = T::checked_len(shape.0, shape.1)?;
        let new_bytes = len.saturating_mul(T::BYTES);
        let direct_fit = if self.workspace_bytes_upper(new_bytes).is_some() {
            self.workspace_bytes_note_growth(new_bytes);
            true
        } else {
            let old = self.array(name).map_or(0, |a| a.retained_bytes());
            let fits = self.workspace_bytes_exact() - old + len * T::BYTES
                <= super::limits::memory_bytes(&self.limits);
            // The cached total is the pre-write one; in-place growth below
            // (grow_unique_linear) returns without republishing, so record the
            // new payload as growth to keep the cached bound an upper bound.
            self.workspace_bytes_note_growth(new_bytes);
            fits
        };
        if !direct_fit {
            let logical = self.obj_workspace_bytes()
                + self
                    .workspace()
                    .values()
                    .map(crate::Array::bytes)
                    .sum::<usize>();
            let old_logical = self.array(name).map_or(0, |a| a.bytes());
            if logical - old_logical + len * T::BYTES > super::limits::memory_bytes(&self.limits) {
                return Err(super::limits::workspace_error(&self.limits));
            }
            // Final assign_workspace_array performs the cancellable fact-only
            // fallback atomically once the dense result has been constructed.
        }
        self.charge(len * T::BYTES.div_ceil(8))?;
        self.check_cancel()?;
        Ok((len, direct_fit))
    }
    fn assign_array<T: StoredArray>(
        &mut self,
        name: &str,
        result: T,
        quiet: bool,
        out: &mut Execution,
    ) -> Result<()> {
        self.assign_workspace_array(name, result.value().array(&self.cancel)?, quiet, out)
    }
    pub(super) fn assign_indexed(
        &mut self,
        name: &str,
        args: &[Expr],
        rhs: &Expr,
        quiet: bool,
        out: &mut Execution,
    ) -> Result<()> {
        // One real double element stored in place (loops such as SOR sweeps).
        if super::scalar_loops::store(self, name, args, rhs, quiet, out)? {
            return Ok(());
        }
        if self.typed_assign_indexed(name, args, rhs, quiet, out)? {
            return Ok(());
        }
        let value = self.eval(rhs, None, out)?;
        let deletion = matches!(rhs,Expr::Matrix(rows) if rows.is_empty());
        self.assign_indexed_value(name, args, value, deletion, quiet, out)
    }
    /// The indexed write once the right side is evaluated.
    pub(super) fn assign_indexed_value(
        &mut self,
        name: &str,
        args: &[Expr],
        mut value: Value,
        deletion: bool,
        quiet: bool,
        out: &mut Execution,
    ) -> Result<()> {
        if super::categorical_fns::assign(self, name, args, value.clone(), deletion, quiet, out)? {
            return Ok(());
        }
        if !deletion && let Some(v) = super::sym::into_numeric_target(self, name, &value)? {
            value = v;
        }
        // A logical target takes a sym right side through double, then the double rules apply
        // (class kept, nonzero = true): `a = [true false]; a(2) = sym(5)` gives `[true true]`.
        if !deletion
            && super::sym::is_sym(&value)
            && matches!(self.array(name), Some(Array::Logical(m)) if !m.is_empty())
        {
            value = super::sym::unary(self, "double", &value)?;
        }
        if super::sym::assign_indexed(self, name, args, &value, deletion, quiet, out)? {
            return Ok(());
        }
        if (super::datetime_fns::is_dt(&value)
            || matches!(
                self.container_variables.get(name),
                Some(crate::Array::Datetime(_) | crate::Array::Duration(_))
            ))
            && self.dtm_assign_indexed(name, args, value.clone(), deletion, quiet, out)?
        {
            return Ok(());
        }
        if let Value::Container(Array::Graphics(handles)) = &value
            && (self.variables.contains_key(name)
                || self
                    .complex_variables
                    .get(name)
                    .is_some_and(|a| !a.is_single())
                || matches!(self.container_variables.get(name), Some(Array::Sparse(a)) if !a.is_logical()))
        {
            self.charge(handles.len())?;
            value = Value::Matrix(handles.to_double(&self.cancel)?);
        }
        if let Some(crate::Array::Sparse(s)) = self.container_variables.get(name) {
            let s = s.clone();
            return super::sparse_fns::assign(self, name, s, args, value, deletion, quiet, out);
        }
        if matches!(self.array(name), Some(crate::Array::Str(_)))
            || (!self.contains_array(name) && super::string_class::is_string(&value))
        {
            let old = match self.array(name) {
                Some(crate::Array::Str(s)) => Some(s),
                _ if self.field_end_target.as_deref() == Some(name) => {
                    Some(crate::StringArray::new(0, 0, vec![])?)
                }
                _ => None,
            };
            let updated = self.str_assign(old, args, value, deletion, out)?;
            return self.assign_workspace_array(name, crate::Array::Str(updated), quiet, out);
        }
        if (super::hooks::hooks().assign_sim_indexed)(
            self,
            name,
            args,
            value.clone(),
            deletion,
            quiet,
            out,
        )? {
            return Ok(());
        }
        let undefined = !self.contains_array(name);
        let field_end = undefined && self.field_end_target.as_deref() == Some(name);
        if undefined
            && (matches!(
                value,
                Value::Container(Array::Struct(_) | Array::Graphics(_))
            ) || (value.is_character() && args.len() <= 2))
        {
            let value = value.array(&self.cancel)?;
            let updated =
                self.cel_assign_end(None, field_end, args, false, value, deletion, out)?;
            return self.assign_workspace_array(name, updated, quiet, out);
        }
        if args.len() > 2 || self.array(name).is_some_and(|a| a.is_nd()) {
            return super::nd::assign(self, name, args, value, deletion, quiet, out);
        }
        if matches!(value, Value::Container(crate::Array::Cell(_))) && undefined {
            let value = value.array(&self.cancel)?;
            let updated =
                self.cel_assign_end(None, field_end, args, false, value, deletion, out)?;
            return self.assign_workspace_array(name, updated, quiet, out);
        }
        if self.complex_variables.contains_key(name) || matches!(value, Value::Complex(_)) {
            let old = self.array(name);
            let single = match &old {
                Some(Array::Complex(a)) => a.is_single(),
                Some(Array::Numeric(_) | Array::Logical(_) | Array::Character(_)) => false,
                Some(Array::Typed(a)) if a.class() == NumericClass::Single => true,
                None => matches!(&value, Value::Complex(a) if a.is_single()),
                _ => return Err(
                    "Complex indexed assignment requires a floating-point, logical, or char target"
                        .into(),
                ),
            };
            let promoted = old
                .as_ref()
                .filter(|a| !matches!(a, Array::Complex(_)) || (single && a.class() != "single"));
            let values = match value {
                Value::Container(Array::Typed(a))
                    if single && a.class() == NumericClass::Single =>
                {
                    ComplexMatrix::checked_len(a.rows(), a.cols())?;
                    self.charge(a.len() * 2)?;
                    let data = self.replacement_buffer::<ComplexMatrix>(a.len(), |i| {
                        Complex64::new(a.real(i), 0.)
                    })?;
                    ComplexMatrix::from_column_vec(a.rows(), a.cols(), data, &self.cancel)?
                        .with_single_class(true)
                }
                value => value.complex(&self.cancel)?,
            };
            let values = if single && !values.is_single() {
                self.charge(values.len() * 2)?;
                values.cast_single(&self.cancel)?
            } else {
                values.with_single_class(single)
            };
            return self.assign_typed(
                name,
                args,
                values,
                deletion,
                quiet,
                out,
                promoted.map(|source| Promotion {
                    source,
                    element: if single {
                        complex_assignment_single_element
                    } else {
                        complex_assignment_element
                    },
                }),
            );
        }
        if self.logical_variables.contains_key(name)
            || (!self.variables.contains_key(name) && matches!(value, Value::Logical(_)))
        {
            if value.is_character() {
                return Err(super::character_values::CHAR_TO_LOGICAL.into());
            }
            let values = value.logical(&self.cancel)?;
            self.assign_typed(name, args, values, deletion, quiet, out, None)
        } else {
            let values = value.matrix(&self.cancel)?;
            self.assign_typed(name, args, values, deletion, quiet, out, None)
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn assign_typed<T: StoredArray>(
        &mut self,
        name: &str,
        args: &[Expr],
        values: T,
        deletion: bool,
        quiet: bool,
        out: &mut Execution,
        promoted: Option<Promotion<'_, T::Element>>,
    ) -> Result<()> {
        if args.is_empty() || args.len() > 2 {
            return Err("Indexed assignment requires one or two subscripts".into());
        }
        let original = promoted
            .as_ref()
            .map(|p| (p.source.rows(), p.source.cols()))
            .or_else(|| T::lookup(self, name).map(|m| (m.rows(), m.cols())));
        let old = original.unwrap_or((0, 0));
        if deletion && original.is_none() {
            return Err("Deletion requires an existing variable".into());
        }
        let (mut rows, mut columns) = {
            let bound = if args.len() == 1 {
                old.0 * old.1
            } else {
                old.0
            };
            let (rows, _) = self.subscript_with_limit(
                &args[0],
                // MATLAB: `end` on an undefined target is an error (recorded fixture
                // tests/fixtures/indexing/indexed-assignment-oracle.mat).
                original.map(|_| bound),
                if deletion { bound } else { MAX_ELEMENTS },
                out,
            )?;
            let columns = if args.len() == 2 {
                Some(
                    self.subscript_with_limit(
                        &args[1],
                        original.map(|_| old.1),
                        if deletion { old.1 } else { MAX_ELEMENTS },
                        out,
                    )?
                    .0,
                )
            } else {
                None
            };

            (rows, columns)
        };
        if deletion {
            let result = self.delete_indexed::<T>(name, args, &rows, columns.as_ref())?;
            return self.assign_array(name, result.inherit_class(&values), quiet, out);
        }

        // Only a truly 0x0 destination infers missing colon dimensions. A 0xN
        // or Nx0 array retains its known dimensions, matching MATLAB.
        if old == (0, 0) && (columns.is_some() || original.is_none()) {
            infer_assignment_colons(
                &mut rows,
                columns.as_mut(),
                (values.rows(), values.cols()),
                (
                    self.colon_subscript(&args[0]),
                    args.get(1).is_some_and(|a| self.colon_subscript(a)),
                ),
            )?;
        }
        let count = if let Some(columns) = &columns {
            Matrix::checked_len(rows.len(), columns.len())?
        } else {
            rows.len()
        };
        if values.len() != 1 {
            if count != values.len() {
                return Err(
                    "Indexed assignment requires matching element counts or a scalar".into(),
                );
            }
            if count != 0
                && let Some(columns) = &columns
            {
                let selected: Vec<_> = [rows.len(), columns.len()]
                    .into_iter()
                    .filter(|n| *n != 1)
                    .collect();
                let source: Vec<_> = [values.rows(), values.cols()]
                    .into_iter()
                    .filter(|n| *n != 1)
                    .collect();
                if selected != source {
                    return Err("Subscripted assignment dimensions must agree".into());
                }
            }
        }
        let extent = self.index_extent(&rows)?;
        let shape = if let Some(columns) = &columns {
            (old.0.max(extent), old.1.max(self.index_extent(columns)?))
        } else if extent > old.0 * old.1 || original.is_none() {
            if old.0 > 1 && old.1 > 1 {
                return Err("Cannot grow a matrix through one ambiguous linear subscript; use row and column indices".into());
            }
            if old.1 == 1 && old.0 != 1 {
                (extent, 1)
            } else {
                (1, extent)
            }
        } else {
            old
        };
        let (len, direct_fit) = self.write_budget::<T>(name, shape)?;
        let full = rows.contiguous() == Some(0)
            && if let Some(columns) = &columns {
                rows.len() == shape.0 && columns.contiguous() == Some(0) && columns.len() == shape.1
            } else {
                rows.len() == len
            };
        // Complete replacement can reuse the RHS allocation, including aliases.
        if full && values.len() == len {
            let result = values.reshape(shape.0, shape.1)?;
            return self.assign_array(name, result.inherit_class(&values), quiet, out);
        }
        let complete = if let Some(columns) = &columns {
            covers(&rows, shape.0) && covers(columns, shape.1)
        } else {
            covers(&rows, len)
        };
        if len == 0 || complete {
            // Complete forward/reverse stride permutations do not need old data.
            let data = if values.len() == 1 {
                let value = values.data()[0];
                self.replacement_buffer::<T>(len, |_| value)?
            } else if columns.is_none() && matches!(rows, Indices::Stride { step: -1, .. }) {
                // Dispatch before the hot loop so a full reverse can vectorize
                // without inspecting the expanded numeric/logical index enum.
                self.replacement_buffer::<T>(len, |i| values.data()[len - 1 - i])?
            } else {
                self.replacement_buffer::<T>(len, |i| {
                    if let Some(columns) = &columns {
                        values.data()[rows.at(i % shape.0) + columns.at(i / shape.0) * shape.0]
                    } else {
                        values.data()[rows.at(i)]
                    }
                })?
            };
            let result = T::from_vec(shape.0, shape.1, data)?;
            return self.assign_array(name, result.inherit_class(&values), quiet, out);
        }
        if count == 0 && shape == old && original.is_some() {
            if !quiet {
                let text = if promoted.is_some() {
                    self.display_text(name, &self.array(name).expect("existing destination"))?
                } else {
                    T::lookup(self, name)
                        .expect("existing destination")
                        .echo(name, &self.display)?
                };
                self.emit(out, text)?;
            }
            return Ok(());
        }
        let address = |i: usize| -> usize {
            if let Some(columns) = &columns {
                rows.at(i % rows.len()) + shape.0 * columns.at(i / rows.len())
            } else {
                rows.at(i)
            }
        };
        let value = |i: usize| values.data()[if values.len() == 1 { 0 } else { i }];

        // Short writes commit only after all validation and cancellation checks.
        // The bounded commit has no fallible work or cancellation point inside.
        if count <= CHUNK && shape == old && original.is_some() && promoted.is_none() {
            let changes: Vec<_> = if let Some(start) = rows.contiguous()
                && columns.as_ref().is_none_or(|c| c.len() == 1)
            {
                let offset = start + columns.as_ref().map_or(0, |c| c.at(0) * shape.0);
                (0..count).map(|i| (offset + i, value(i))).collect()
            } else {
                (0..count).map(|i| (address(i), value(i))).collect()
            };
            self.check_cancel()?;
            if T::lookup_mut(self, name)
                .expect("existing destination")
                .write_unique(&changes)
            {
                if !quiet {
                    let text = T::lookup(self, name)
                        .expect("existing destination")
                        .echo(name, &self.display)?;
                    self.emit(out, text)?;
                }
                return Ok(());
            }
        }
        if count > CHUNK
            && count <= len / 2
            && count <= 2 * 1024 * 1024
            && shape == old
            && promoted.is_none()
            && columns.as_ref().is_none_or(|c| c.len() <= 1024)
            && let Some(start) = rows.contiguous()
        {
            let regions: Vec<_> = if let Some(columns) = &columns {
                (0..columns.len())
                    .map(|c| {
                        let first = columns.at(c) * shape.0 + start;
                        first..first + rows.len()
                    })
                    .collect()
            } else {
                std::iter::once(start..start + rows.len()).collect()
            };
            let cancel = self.cancel.clone();
            let check = || {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    Err("Calculation cancelled".into())
                } else {
                    Ok(())
                }
            };
            if T::lookup_mut(self, name)
                .expect("existing destination")
                .write_unique_regions(&regions, values.data(), check)?
            {
                if !quiet {
                    let text = T::lookup(self, name)
                        .expect("existing destination")
                        .echo(name, &self.display)?;
                    self.emit(out, text)?;
                }
                return Ok(());
            }
        }
        if columns.is_none()
            && original.is_some()
            && promoted.is_none()
            && direct_fit
            && len > old.0 * old.1
            && (shape.0 == 1 || shape.1 == 1)
        {
            let old_len = old.0 * old.1;
            let cancel = self.cancel.clone();
            let check = || {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    Err("Calculation cancelled".into())
                } else {
                    Ok(())
                }
            };
            let grown = if count == 1 {
                let change = [(rows.at(0), values.data()[0])];
                T::lookup_mut(self, name)
                    .expect("existing destination")
                    .grow_unique_linear(shape, &change, check)?
            } else if let Some(start) = rows.contiguous()
                && start >= old_len
            {
                T::lookup_mut(self, name)
                    .expect("existing destination")
                    .grow_unique_linear_slice(shape, start, count, values.data(), check)?
            } else if count <= CHUNK {
                let changes: Vec<_> = if let Some(start) = rows.contiguous() {
                    (0..count).map(|i| (start + i, value(i))).collect()
                } else {
                    (0..count).map(|i| (rows.at(i), value(i))).collect()
                };
                self.check_cancel()?;
                T::lookup_mut(self, name)
                    .expect("existing destination")
                    .grow_unique_linear(shape, &changes, check)?
            } else {
                false
            };
            if grown {
                if !quiet {
                    let text = T::lookup(self, name)
                        .expect("existing destination")
                        .echo(name, &self.display)?;
                    self.emit(out, text)?;
                }
                return Ok(());
            }
        }
        let mut data = if let Some(Promotion { source, element }) = promoted {
            let (rows, cols) = (source.rows(), source.cols());
            if rows == shape.0 {
                self.replacement_buffer::<T>(len, |i| {
                    if i < source.len() {
                        element(source, i)
                    } else {
                        T::Element::default()
                    }
                })?
            } else {
                self.replacement_buffer::<T>(len, |i| {
                    let (r, c) = (i % shape.0, i / shape.0);
                    if r < rows && c < cols {
                        element(source, r + c * rows)
                    } else {
                        T::Element::default()
                    }
                })?
            }
        } else {
            self.copy_for_write::<T>(name, shape, len)?
        };
        if let Some(start) = rows.contiguous() {
            if let Some(columns) = &columns {
                for c in 0..columns.len() {
                    let offset = columns.at(c) * shape.0 + start;
                    self.write_contiguous::<T>(
                        &mut data[offset..offset + rows.len()],
                        &values,
                        c * rows.len(),
                    )?;
                }
            } else {
                self.write_contiguous::<T>(&mut data[start..start + rows.len()], &values, 0)?;
            }
        } else {
            for first in (0..count).step_by(CHUNK) {
                self.check_cancel()?;
                for i in first..(first + CHUNK).min(count) {
                    data[address(i)] = value(i);
                }
            }
        }
        let result = T::from_vec(shape.0, shape.1, data)?;
        self.assign_array(name, result.inherit_class(&values), quiet, out)
    }

    fn delete_indexed<T: StoredArray>(
        &mut self,
        name: &str,
        args: &[Expr],
        rows: &Indices,
        columns: Option<&Indices>,
    ) -> Result<T> {
        let old = &T::lookup(self, name).expect("existing destination");
        let (nr, nc, len) = (old.rows(), old.cols(), old.len());
        if args.len() == 1 && self.colon_subscript(&args[0]) {
            self.write_budget::<T>(name, (0, 0))?;
            return T::from_vec(0, 0, Vec::new());
        }
        let (indices, bound, dimension) = if let Some(columns) = columns {
            if self.colon_subscript(&args[1]) {
                (rows, nr, 0)
            } else if self.colon_subscript(&args[0]) {
                (columns, nc, 1)
            } else {
                return Err("A null assignment requires at least one ':' subscript".into());
            }
        } else {
            (rows, len, 2)
        };
        let mut removed = vec![false; bound];
        let mut nremoved = 0;
        for first in (0..indices.len()).step_by(CHUNK) {
            self.check_cancel()?;
            for i in first..(first + CHUNK).min(indices.len()) {
                let idx = indices.at(i);
                if !removed[idx] {
                    removed[idx] = true;
                    nremoved += 1;
                }
            }
        }
        let shape = match dimension {
            0 => (nr - nremoved, nc),
            1 => (nr, nc - nremoved),
            _ if len == 0 => (nr, nc),
            _ if nc == 1 && nr != 1 => (len - nremoved, 1),
            _ => (1, len - nremoved),
        };
        let (count, _) = self.write_budget::<T>(name, shape)?;
        if count == 0 {
            return T::from_vec(shape.0, shape.1, Vec::new());
        }
        let old = &T::lookup(self, name).expect("existing destination");
        if nremoved == 0 {
            return old.reshape(shape.0, shape.1);
        }
        let mut data = self.stored_buffer::<T>(count, false)?;
        if dimension == 1 {
            for (c, &skip) in removed.iter().enumerate() {
                self.check_cancel()?;
                if !skip {
                    for chunk in old.data()[c * nr..(c + 1) * nr].chunks(CHUNK) {
                        self.check_cancel()?;
                        data.extend_from_slice(chunk);
                    }
                }
            }
        } else {
            for first in (0..len).step_by(CHUNK) {
                self.check_cancel()?;
                for i in first..(first + CHUNK).min(len) {
                    if !removed[if dimension == 0 { i % nr } else { i }] {
                        data.push(old.data()[i]);
                    }
                }
            }
        }
        T::from_vec(shape.0, shape.1, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn replacement_cancels_after_work_starts_without_publishing_data() {
        for threads in [1, 8] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    let mut engine = Engine::default();
                    engine.execute("A=[1 2 3];").unwrap();
                    let original = engine.variables["A"].clone();
                    let cancel = engine.cancellation();
                    let visited = AtomicUsize::new(0);
                    let result = engine.replacement_buffer::<Matrix>(1024 * 1024, |_| {
                        if visited.fetch_add(1, Ordering::Relaxed) == CHUNK - 1 {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        7.
                    });
                    assert!(result.unwrap_err().contains("cancelled"));
                    assert!(visited.load(Ordering::Relaxed) >= CHUNK);
                    assert!(visited.load(Ordering::Relaxed) < 1024 * 1024);
                    assert_eq!(
                        engine.variables["A"].data().as_ptr(),
                        original.data().as_ptr()
                    );
                    assert_eq!(engine.variables["A"].data(), &[1., 2., 3.]);
                });
        }
    }

    #[test]
    fn linear_vector_growth_shapes_gaps_and_bit_identity() {
        // Starting from 1x1, row growth bit-identical to preallocated loop
        let mut grown = Engine::default();
        grown
            .execute("X(1)=1; for i=1:1000, X(i+1)=X(i)+0.01; end")
            .unwrap();
        let mut prealloc = Engine::default();
        prealloc
            .execute("X=zeros(1,1001); X(1)=1; for i=1:1000, X(i+1)=X(i)+0.01; end")
            .unwrap();
        let gx = &grown.variables["X"];
        let px = &prealloc.variables["X"];
        assert_eq!((gx.rows(), gx.cols()), (1, 1001));
        assert_eq!(
            gx.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            px.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
        // Amortized capacity is bounded by len + max(len, 1024)
        assert!(gx.storage_capacity() >= gx.len());
        assert!(gx.storage_capacity() <= gx.len() + gx.len().max(1024));

        // Column vector growth bit-identical to preallocated column loop
        let mut col_grown = Engine::default();
        col_grown
            .execute("C=[1; 1.01]; for i=2:500, C(i+1)=C(i)+0.01; end")
            .unwrap();
        let mut col_pre = Engine::default();
        col_pre
            .execute("C=zeros(501,1); C(1)=1; C(2)=1.01; for i=2:500, C(i+1)=C(i)+0.01; end")
            .unwrap();
        let gc = &col_grown.variables["C"];
        let pc = &col_pre.variables["C"];
        assert_eq!((gc.rows(), gc.cols()), (501, 1));
        assert_eq!(
            gc.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            pc.data().iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );

        // Starting from undefined and from 0x0 empty
        let mut undef = Engine::default();
        undef.execute("for i=1:200, U(i)=i*0.5; end").unwrap();
        assert_eq!(
            (undef.variables["U"].rows(), undef.variables["U"].cols()),
            (1, 200)
        );
        assert_eq!(undef.variables["U"].data()[199], 100.0);

        let mut empty = Engine::default();
        empty.execute("E=[]; for i=1:200, E(i)=i*0.5; end").unwrap();
        assert_eq!(empty.variables["E"].data(), undef.variables["U"].data());

        // Gap growth X(n+3)=v fills zeros between
        let mut gap = Engine::default();
        gap.execute("X=[1 2]; X(5)=9; Y=[1; 2]; Y(5)=9;").unwrap();
        assert_eq!(
            (gap.variables["X"].rows(), gap.variables["X"].cols()),
            (1, 5)
        );
        assert_eq!(gap.variables["X"].data(), &[1., 2., 0., 0., 9.]);
        assert_eq!(
            (gap.variables["Y"].rows(), gap.variables["Y"].cols()),
            (5, 1)
        );
        assert_eq!(gap.variables["Y"].data(), &[1., 2., 0., 0., 9.]);

        // Contiguous slice append and gap-slice append
        let mut slice = Engine::default();
        slice
            .execute("S=[1 2]; S(3:6)=[3 4 5 6]; S(9:10)=[9 10];")
            .unwrap();
        assert_eq!(
            slice.variables["S"].data(),
            &[1., 2., 3., 4., 5., 6., 0., 0., 9., 10.]
        );
    }

    #[test]
    fn linear_vector_growth_amortizes_reallocations_and_preserves_cow() {
        let mut engine = Engine::default();
        engine.execute("X(1)=1;").unwrap();
        let mut reallocs = 0usize;
        let mut last_ptr = engine.variables["X"].data().as_ptr();
        for i in 1..=2000 {
            engine
                .execute(&format!("X({})={};", i + 1, i as f64))
                .unwrap();
            let ptr = engine.variables["X"].data().as_ptr();
            if ptr != last_ptr {
                reallocs += 1;
                last_ptr = ptr;
            }
        }
        // Doubling from 8 to 2048 takes O(log N) reallocations, not O(N).
        assert!(reallocs <= 20, "expected O(log N) reallocs, got {reallocs}");

        // Shared copy: Y = X; X(end+1) = 999 leaves Y unchanged.
        engine.execute("Y = X;").unwrap();
        let y_ptr = engine.variables["Y"].data().as_ptr();
        let y_len = engine.variables["Y"].len();
        engine.execute("X(end+1) = 999;").unwrap();
        assert_eq!(engine.variables["Y"].len(), y_len);
        assert_eq!(engine.variables["Y"].data().as_ptr(), y_ptr);
        assert_eq!(engine.variables["X"].len(), y_len + 1);
        assert_eq!(engine.variables["X"].data()[y_len], 999.0);
        assert_ne!(engine.variables["X"].data().as_ptr(), y_ptr);
    }

    #[test]
    fn linear_vector_growth_non_double_types_unchanged() {
        let mut engine = Engine::default();
        engine
            .execute(
                "L = true; for i=1:10, L(i+1) = mod(i,2)==0; end\n\
                 I = int32(1); for i=1:10, I(i+1) = int32(i+1); end\n\
                 S = single(1); for i=1:10, S(i+1) = single(i+1); end",
            )
            .unwrap();
        assert_eq!(engine.logical_variables["L"].len(), 11);
        assert_eq!(engine.logical_variables["L"].data()[0], 1);
        assert_eq!(engine.logical_variables["L"].data()[1], 0);
        assert_eq!(engine.logical_variables["L"].data()[2], 1);
        assert_eq!(engine.array("I").unwrap().len(), 11);
        assert_eq!(engine.array("S").unwrap().len(), 11);
    }

    #[test]
    fn linear_vector_growth_cancels_cleanly_on_large_gap() {
        let mut engine = Engine::default();
        engine.execute("X = [1 2 3];").unwrap();
        let cancel = engine.cancellation();
        let mut ticks = 0usize;
        let result = engine.variables.get_mut("X").unwrap().grow_unique_linear(
            (1, 100_000),
            &[(99_999, 42.0)],
            || {
                ticks += 1;
                if ticks == 3 {
                    cancel.store(true, Ordering::Relaxed);
                    return Err("Calculation cancelled".into());
                }
                Ok(())
            },
        );
        assert!(result.unwrap_err().contains("cancelled"));
        assert_eq!(
            (engine.variables["X"].rows(), engine.variables["X"].cols()),
            (1, 3)
        );
        assert_eq!(engine.variables["X"].data(), &[1., 2., 3.]);
    }
}

#[cfg(test)]
mod complex_cancellation_tests {
    use super::*;
    use crate::{Complex64, ComplexMatrix};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn complex_replacement_cancels_after_copy_progress_and_retries_without_publishing() {
        // Inject through the existing replacement value callback, with no test
        // branch in production kernels and no timing-dependent cancellation.
        for workers in [1, 8] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| {
                    let mut engine = Engine::default();
                    engine.execute("Z=complex([1 2],[-0 3]);Alias=Z;").unwrap();
                    let original = engine.complex_variables["Z"].clone();
                    let before = original
                        .data()
                        .iter()
                        .map(|v| (v.re.to_bits(), v.im.to_bits()))
                        .collect::<Vec<_>>();
                    let cancel = engine.cancellation();
                    let visited = AtomicUsize::new(0);
                    let count = 1024 * 1024;
                    let result = engine.replacement_buffer::<ComplexMatrix>(count, |i| {
                        if visited.fetch_add(1, Ordering::Relaxed) == CHUNK - 1 {
                            cancel.store(true, Ordering::Relaxed);
                        }
                        Complex64::new(i as f64, -(i as f64))
                    });
                    assert!(result.unwrap_err().contains("cancelled"));
                    assert!(cancel.load(Ordering::Relaxed));
                    assert!((CHUNK..count).contains(&visited.load(Ordering::Relaxed)));
                    for name in ["Z", "Alias"] {
                        assert!(engine.complex_variables[name].shares_storage(&original));
                        assert_eq!(
                            engine.complex_variables[name]
                                .data()
                                .iter()
                                .map(|v| (v.re.to_bits(), v.im.to_bits()))
                                .collect::<Vec<_>>(),
                            before
                        );
                    }
                    cancel.store(false, Ordering::Relaxed);
                    let retry = engine
                        .replacement_buffer::<ComplexMatrix>(count, |i| {
                            Complex64::new(i as f64, -(i as f64))
                        })
                        .unwrap();
                    assert_eq!(retry.len(), count);
                    for (i, value) in retry.iter().enumerate() {
                        assert_eq!(
                            (value.re.to_bits(), value.im.to_bits()),
                            ((i as f64).to_bits(), (-(i as f64)).to_bits())
                        );
                    }
                    // The real script commit path is also retried after cancellation.
                    engine.execute("Z(:)=complex(7,-8);").unwrap();
                    assert!(
                        engine.complex_variables["Z"]
                            .data()
                            .iter()
                            .all(|v| *v == Complex64::new(7., -8.))
                    );
                    assert!(engine.complex_variables["Alias"].shares_storage(&original));
                });
        }
    }
}
