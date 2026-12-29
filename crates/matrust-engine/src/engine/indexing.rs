//! Compact index descriptions: colon/ranges never need an index-sized allocation.
//! Explicit numeric subscripts retain their immutable buffer after validation.
use super::{Engine, Execution, Value, stored_array::StoredArray};
use crate::{Matrix, Result, matrix::MAX_ELEMENTS, syntax::Expr};
use rayon::prelude::*;
use std::mem::MaybeUninit;

const CHUNK: usize = 8192;

/// Mask elements that scan in parallel (1e6 on an i7-12700KF: 1.4 ms to 0.4 ms).
const PAR_MASK: usize = 512 * 1024;

pub enum Indices {
    Stride {
        start: usize,
        step: isize,
        len: usize,
    },
    Explicit(Matrix),
    Mask(Vec<u32>, bool),
    LogicalStride {
        start: usize,
        len: usize,
        vector: bool,
    },
}

impl Indices {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            Self::Stride { len, .. } => *len,
            Self::Explicit(m) => m.len(),
            Self::Mask(v, _) => v.len(),
            Self::LogicalStride { len, .. } => *len,
        }
    }

    pub fn at(&self, i: usize) -> usize {
        match self {
            Self::Stride { start, step, .. } => (*start as isize + *step * i as isize) as usize,
            Self::Explicit(m) => m.data()[i] as usize - 1,
            Self::Mask(v, _) => v[i] as usize,
            Self::LogicalStride { start, .. } => *start + i,
        }
    }

    pub fn contiguous(&self) -> Option<usize> {
        match self {
            Self::Stride { start, step: 1, .. } => Some(*start),
            Self::LogicalStride { start, .. } => Some(*start),
            Self::Mask(v, _) if v.is_empty() || v.last().unwrap() - v[0] + 1 == v.len() as u32 => {
                Some(v.first().copied().unwrap_or(0) as usize)
            }
            _ => None,
        }
    }
}

/// Count canonical (zero or one) mask bytes, eight lanes at a time. A lane
/// holds at most 255, so each group of words is folded before it can carry.
fn count_true(bytes: &[u8]) -> usize {
    let (words, tail) = bytes.as_chunks::<8>();
    let mut count = tail.iter().map(|&v| usize::from(v)).sum::<usize>();
    for group in words.chunks(255) {
        let lanes = group
            .iter()
            .fold(0u64, |sum, &word| sum + u64::from_le_bytes(word));
        count += lanes
            .to_le_bytes()
            .iter()
            .map(|&v| usize::from(v))
            .sum::<usize>();
    }
    count
}

/// Fill from a nearly full mask by copying runs of all-true words. `bytes`
/// must end with a true value, so every candidate write has a slot.
fn fill_runs<T>(
    bytes: &[u8],
    first: usize,
    output: &mut [T],
    at: impl Fn(usize) -> T,
    copy: impl Fn(usize, &mut [T]),
) {
    let (words, tail) = bytes.as_chunks::<8>();
    let (mut next, mut from, mut run) = (0, first, 0);
    for &word in words {
        if word == [1; 8] {
            run += 8;
            continue;
        }
        copy(from, &mut output[next..next + run]);
        next += run;
        from += run;
        run = 0;
        for v in word {
            output[next] = at(from);
            next += usize::from(v);
            from += 1;
        }
    }
    copy(from, &mut output[next..next + run]);
    next += run;
    from += run;
    for &v in tail {
        output[next] = at(from);
        next += usize::from(v);
        from += 1;
    }
}

struct MaskSelection<'a> {
    mask: &'a crate::LogicalMatrix,
    chunks: Vec<(usize, usize, usize)>,
    count: usize,
    parallel: bool,
}

impl<'a> MaskSelection<'a> {
    fn scan(engine: &mut Engine, mask: &'a crate::LogicalMatrix, maximum: usize) -> Result<Self> {
        engine.check_cancel()?;
        let summarize = |(block, bytes): (usize, &[u8])| -> Result<(usize, usize, usize)> {
            engine.check_cancel()?;
            let count = count_true(bytes);
            if count == 0 {
                return Ok((0, 0, 0));
            }
            let first = if count == bytes.len() {
                0
            } else {
                bytes.iter().position(|v| *v != 0).unwrap()
            };
            let last = if count == bytes.len() {
                bytes.len() - 1
            } else {
                bytes.iter().rposition(|v| *v != 0).unwrap()
            };
            Ok((count, block * CHUNK + first, block * CHUNK + last))
        };
        let parallel = mask.len() >= PAR_MASK && rayon::current_num_threads() > 1;
        let chunks = if parallel {
            mask.data()
                .par_chunks(CHUNK)
                .enumerate()
                .map(summarize)
                .collect::<Result<Vec<_>>>()?
        } else {
            mask.data()
                .chunks(CHUNK)
                .enumerate()
                .map(summarize)
                .collect::<Result<Vec<_>>>()?
        };
        let count = chunks.iter().map(|c| c.0).sum::<usize>();
        let last = chunks.iter().rfind(|c| c.0 != 0).map_or(0, |c| c.2);
        if count > 0 && last >= maximum {
            return Err(engine.raise(
                "Logical index contains a true value outside the array bounds".into(),
                "MATLAB:badsubscript".into(),
            ));
        }
        Ok(Self {
            mask,
            chunks,
            count,
            parallel,
        })
    }

    fn stride(&self) -> Option<Indices> {
        let first = self.chunks.iter().find(|c| c.0 != 0).map_or(0, |c| c.1);
        let last = self.chunks.iter().rfind(|c| c.0 != 0).map_or(0, |c| c.2);
        let vector = self.mask.rows() == 1 || self.mask.cols() == 1;
        (self.count == 0 || last - first + 1 == self.count).then_some(Indices::LogicalStride {
            start: first,
            len: self.count,
            vector,
        })
    }

    /// Fill an empty buffer that already has capacity for every hit. A linear
    /// read writes values directly; multi-axis indexing and assignments still
    /// need the exact same positions for random access.
    ///
    /// Each chunk clears its own slots just before filling them. That keeps
    /// the zeros in cache and off the serial path: clearing a whole 8 MB
    /// result first cost about a quarter of the time at 50-99.9%.
    fn fill<T: Copy + Default + Send>(
        &self,
        engine: &Engine,
        output: &mut Vec<T>,
        at: impl Fn(usize) -> T + Sync,
        copy: impl Fn(usize, &mut [T]) + Sync,
    ) -> Result<()> {
        assert!(output.is_empty());
        if !self.parallel {
            // No slice table or unsafe initialization needed on one worker.
            // Initialize only the chunk about to be written, as in a serial
            // linear read. Discard partial results on cancellation.
            let result = self
                .chunks
                .iter()
                .enumerate()
                .try_for_each(|(block, chunk)| {
                    let start = output.len();
                    output.resize(start + chunk.0, T::default());
                    self.fill_chunk(engine, block, &mut output[start..], &at, &copy)
                })
                .and_then(|()| engine.check_cancel());
            if result.is_err() {
                output.clear();
            }
            return result;
        }
        let mut rest = &mut output.spare_capacity_mut()[..self.count];
        let outputs: Vec<_> = self
            .chunks
            .iter()
            .map(|c| {
                let (head, tail) = std::mem::take(&mut rest).split_at_mut(c.0);
                rest = tail;
                head
            })
            .collect();
        // The counts must cover every slot for `set_len` below.
        assert!(rest.is_empty());
        let fill = |(block, slots): (usize, &mut [MaybeUninit<T>])| -> Result<()> {
            slots.fill(MaybeUninit::new(T::default()));
            // SAFETY: the line above initialized every slot of this slice.
            let slots = unsafe { slots.assume_init_mut() };
            self.fill_chunk(engine, block, slots, &at, &copy)
        };
        outputs.into_par_iter().enumerate().try_for_each(fill)?;
        engine.check_cancel()?;
        // SAFETY: the disjoint slices cover the first `count` slots exactly.
        // Every chunk succeeded, and each one initialized its whole slice
        // first. Errors and panics leave the length at zero.
        unsafe { output.set_len(self.count) };
        Ok(())
    }

    /// Fill the slots of one mask chunk; `output` holds exactly its hits.
    fn fill_chunk<T>(
        &self,
        engine: &Engine,
        block: usize,
        output: &mut [T],
        at: impl Fn(usize) -> T,
        copy: impl Fn(usize, &mut [T]),
    ) -> Result<()> {
        engine.check_cancel()?;
        let mut next = 0;
        let (count, first, last) = self.chunks[block];
        if count == 0 {
            return Ok(());
        }
        // Restrict loads to the validated bounds. A mask may legally
        // extend beyond the source when its excess entries are false.
        let bytes = &self.mask.data()[first..=last];
        if count * 16 < bytes.len() {
            // For sparse selections visit only source cache lines with
            // hits. Each canonical mask byte is exactly zero or one.
            let (words, tail) = bytes.as_chunks::<8>();
            for (word, &part) in words.iter().enumerate() {
                let mut bits = u64::from_le_bytes(part);
                while bits != 0 {
                    output[next] = at(first + 8 * word + bits.trailing_zeros() as usize / 8);
                    next += 1;
                    bits &= bits - 1;
                }
            }
            for (i, &v) in tail.iter().enumerate() {
                if v != 0 {
                    output[next] = at(first + 8 * words.len() + i);
                    next += 1;
                }
            }
        } else if (bytes.len() - count) * 48 < bytes.len() {
            // Below about 98% the run branch mispredicts too often.
            fill_runs(bytes, first, output, at, copy);
        } else {
            for (i, &v) in bytes.iter().enumerate() {
                // The last byte is true, so there is always a slot.
                output[next] = at(first + i);
                next += usize::from(v);
            }
        }
        Ok(())
    }

    fn indices(self, engine: &Engine) -> Result<Indices> {
        if let Some(indices) = self.stride() {
            return Ok(indices);
        }
        let mut positions = Vec::with_capacity(self.count);
        self.fill(
            engine,
            &mut positions,
            |i| i as u32,
            |first, run| {
                for (i, position) in run.iter_mut().enumerate() {
                    *position = (first + i) as u32;
                }
            },
        )?;
        Ok(Indices::Mask(
            positions,
            self.mask.rows() == 1 || self.mask.cols() == 1,
        ))
    }
}

impl Engine {
    /// `:` or a char `':'` (literal or variable): both select every element.
    pub(super) fn colon_subscript(&self, arg: &Expr) -> bool {
        match arg {
            Expr::All => true,
            Expr::String(s) => s == ":",
            Expr::Name(name) => matches!(
                self.container_variables.get(name),
                Some(crate::Array::Character(a)) if a.units() == [u16::from(b':')]
            ),
            _ => false,
        }
    }

    /// `start:step:stop` as a value: integer or single operands keep their
    /// class, character operands make a character row.
    pub(super) fn range_value(
        &mut self,
        start: &Expr,
        step: Option<&Expr>,
        stop: &Expr,
        end: Option<usize>,
        out: &mut Execution,
    ) -> Result<Value> {
        let (first, step, last) = self.range_operands(start, step, stop, end, out)?;
        if super::datetime_fns::is_dt(&first)
            || super::datetime_fns::is_dt(&last)
            || step.as_ref().is_some_and(super::datetime_fns::is_dt)
        {
            return self.dtm_range(first, step, last);
        }
        if [Some(&first), step.as_ref(), Some(&last)]
            .into_iter()
            .flatten()
            .any(super::sym::is_sym)
        {
            return super::sym::range(self, &first, step.as_ref(), &last);
        }
        if typed_range_operands(&first, step.as_ref(), &last) {
            return self.typed_range(first, step, last);
        }
        let (start, step, count, character) = self.range_scalars(first, step, last)?;
        if character {
            return self.character_range(start, step, count);
        }
        Ok(Value::Matrix(self.range_matrix(start, step, count)?))
    }
    pub(super) fn range_parameters(
        &mut self,
        start: &Expr,
        step: Option<&Expr>,
        stop: &Expr,
        end: Option<usize>,
        out: &mut Execution,
    ) -> Result<(f64, f64, usize, bool)> {
        let (first, step, last) = self.range_operands(start, step, stop, end, out)?;
        self.range_scalars(first, step, last)
    }
    /// Colon operands in evaluation order: start, stop, then step.
    pub(super) fn range_operands(
        &mut self,
        start: &Expr,
        step: Option<&Expr>,
        stop: &Expr,
        end: Option<usize>,
        out: &mut Execution,
    ) -> Result<(Value, Option<Value>, Value)> {
        let first = self.eval(start, end, out)?;
        let last = self.eval(stop, end, out)?;
        let step = step.map(|s| self.eval(s, end, out)).transpose()?;
        Ok((first, step, last))
    }
    /// Start, step, element count and whether any operand is character, for
    /// double/logical/character colon operands.
    pub(super) fn range_scalars(
        &self,
        first: Value,
        step: Option<Value>,
        last: Value,
    ) -> Result<(f64, f64, usize, bool)> {
        if super::datetime_fns::is_dt(&first) || super::datetime_fns::is_dt(&last) {
            // Ranges, for-loops and concatenation take the datetime path
            // first; what reaches here is a subscript.
            return Err(
                "Subscripts must be numeric; a datetime or duration range cannot index an array"
                    .into(),
            );
        }
        let character = first.is_character()
            || last.is_character()
            || step.as_ref().is_some_and(Value::is_character);
        let first_m = first.matrix(&self.cancel)?;
        let last_m = last.matrix(&self.cancel)?;
        let step_m = step.map(|s| s.matrix(&self.cancel)).transpose()?;
        if first_m.is_empty() || last_m.is_empty() || step_m.as_ref().is_some_and(Matrix::is_empty)
        {
            return Ok((0.0, 1.0, 0, character));
        }
        let start = first_m.data()[0];
        let stop = last_m.data()[0];
        let step = step_m.map_or(1.0, |m| m.data()[0]);
        // Same order as matbuild_colon / Octave 10.3: NaN wins, a zero step is
        // empty (even with Inf bounds), a backward span is empty, an
        // indeterminate Inf combination is NaN, and only an infinite count errors.
        if start.is_nan() || stop.is_nan() || step.is_nan() {
            return Ok((f64::NAN, 1.0, 1, false));
        }
        if step == 0.0 {
            return Ok((start, step, 0, character));
        }
        let span = (stop - start) / step;
        let count = if span < 0.0 {
            0.0
        } else {
            (span + 4.0 * f64::EPSILON * span.abs().max(1.0)).floor() + 1.0
        };
        if count.is_nan() {
            return Ok((f64::NAN, 1.0, 1, false));
        }
        if count.is_infinite() {
            return Err("Maximum variable size allowed by the program is exceeded.".into());
        }
        if count > MAX_ELEMENTS as f64 {
            return Err("Range exceeds matrix element limit".into());
        }
        if character {
            crate::CharacterRow::checked_len(1, count as usize)?;
            if start.fract() != 0.
                || stop.fract() != 0.
                || step.fract() != 0.
                || !(0. ..=65535.).contains(&start)
                || !(0. ..=65535.).contains(&stop)
            {
                return Err(
                    "Character ranges require integer UTF-16 bounds 0..65535 and an integer step"
                        .into(),
                );
            }
        }
        Ok((start, step, count as usize, character))
    }

    pub(super) fn range_matrix(&self, start: f64, step: f64, count: usize) -> Result<Matrix> {
        let mut data = Vec::with_capacity(count);
        for first in (0..count).step_by(CHUNK) {
            self.check_cancel()?;
            data.extend((first..(first + CHUNK).min(count)).map(|i| {
                // 1:Inf:2 has one element. 0*Inf is NaN, so the first element is the start.
                if i == 0 && !step.is_finite() {
                    start
                } else {
                    start + i as f64 * step
                }
            }));
        }
        Matrix::from_column_vec(1, count, data)
    }

    pub fn subscript(
        &mut self,
        arg: &Expr,
        bound: usize,
        out: &mut Execution,
    ) -> Result<(Indices, (usize, usize))> {
        self.subscript_with_limit(arg, Some(bound), bound, out)
    }

    pub(super) fn subscript_with_limit(
        &mut self,
        arg: &Expr,
        bound: Option<usize>,
        maximum: usize,
        out: &mut Execution,
    ) -> Result<(Indices, (usize, usize))> {
        if self.colon_subscript(arg) {
            let bound = bound.unwrap_or(0);
            return Ok((
                Indices::Stride {
                    start: 0,
                    step: 1,
                    len: bound,
                },
                (bound, 1),
            ));
        }
        let values = if let Expr::Range(start, step, stop) = arg {
            let (start, step, len, _) =
                self.range_parameters(start, step.as_deref(), stop, bound, out)?;
            // Charge the logical range just as eval would, even without its allocation.
            self.charge(len)?;
            self.check_cancel()?;
            if len == 0 {
                return Ok((
                    Indices::Stride {
                        start: 0,
                        step: 1,
                        len,
                    },
                    (1, 0),
                ));
            }
            if start.fract() == 0.0 && (len == 1 || step.fract() == 0.0) {
                let last = start + (len - 1) as f64 * step;
                if start < 1.0 || start > maximum as f64 || last < 1.0 || last > maximum as f64 {
                    return Err(self.raise(
                        format!("Index must be an integer between 1 and {maximum}"),
                        "MATLAB:badsubscript".into(),
                    ));
                }
                // For two or more values both endpoints bound the step and all
                // intermediate integer arithmetic to +/- MAX_ELEMENTS.
                return Ok((
                    Indices::Stride {
                        start: start as usize - 1,
                        step: if len == 1 { 1 } else { step as isize },
                        len,
                    },
                    (1, len),
                ));
            }
            self.range_matrix(start, step, len)?
        } else {
            let evaluated = self.eval(arg, bound, out)?;
            return subscript_value_with_limit(self, evaluated, bound, maximum);
        };
        validate_index_matrix(self, values, maximum)
    }

    fn append_slice<T: Copy>(&self, output: &mut Vec<T>, input: &[T]) -> Result<()> {
        for chunk in input.chunks(CHUNK) {
            self.check_cancel()?;
            output.extend_from_slice(chunk);
        }
        Ok(())
    }

    fn parallel_gather<T: StoredArray>(
        &self,
        m: &T,
        rows: &Indices,
        columns: Option<&Indices>,
        count: usize,
    ) -> Result<Vec<T::Element>> {
        let mut data = self.stored_buffer::<T>(count, true)?;
        data.par_chunks_mut(CHUNK)
            .enumerate()
            .try_for_each(|(chunk, output)| -> Result<()> {
                self.check_cancel()?;
                if let Some(columns) = columns {
                    // Split only at column boundaries, avoiding division for every sample.
                    let mut first = chunk * CHUNK;
                    let mut output = output;
                    while !output.is_empty() {
                        let row = first % rows.len();
                        let col = first / rows.len();
                        let n = output.len().min(rows.len() - row);
                        let (head, tail) = output.split_at_mut(n);
                        let offset = columns.at(col) * m.rows();
                        if let Some(start) = rows.contiguous() {
                            head.copy_from_slice(
                                &m.data()[offset + start + row..offset + start + row + n],
                            );
                        } else {
                            for (i, value) in head.iter_mut().enumerate() {
                                *value = m.data()[offset + rows.at(row + i)];
                            }
                        }
                        first += n;
                        output = tail;
                    }
                } else if let Indices::Mask(positions, _) = rows {
                    let source = m.data();
                    for (value, &at) in output.iter_mut().zip(&positions[chunk * CHUNK..]) {
                        *value = source[at as usize];
                    }
                } else {
                    for (i, value) in output.iter_mut().enumerate() {
                        *value = m.data()[rows.at(chunk * CHUNK + i)];
                    }
                }
                Ok(())
            })?;
        Ok(data)
    }

    pub(super) fn index_array<T: StoredArray>(
        &mut self,
        m: &T,
        args: &[Expr],
        out: &mut Execution,
        container_diagnostics: bool,
    ) -> Result<T> {
        let wrapped: Vec<SubscriptArg<'_>> = args.iter().map(SubscriptArg::Expr).collect();
        index_array_args(self, m, &wrapped, out, container_diagnostics)
    }

    /// `A(idx)` with an N-D index array takes the index's full shape (folded here,
    /// restored by the caller); every other result keeps its two-dimensional shape.
    fn index_array_folded<T: StoredArray>(
        &mut self,
        m: &T,
        args: &[SubscriptArg<'_>],
        out: &mut Execution,
        container_diagnostics: bool,
        nd_shape: &mut Option<Vec<usize>>,
    ) -> Result<T> {
        if args.is_empty() || args.len() > 2 {
            return Err("Indexing requires one or two subscripts".into());
        }
        let bound = if args.len() == 1 { m.len() } else { m.rows() };
        let (rows, mut shape) = if container_diagnostics {
            super::cell_ops::cel_subscript_arg(self, &args[0], bound, bound, out)?
        } else if T::BYTES == 8
            && bound >= CHUNK
            && let [SubscriptArg::Expr(expr)] = args
            && !matches!(expr, Expr::Range(..))
            && !self.colon_subscript(expr)
        {
            // Evaluate only once. Keep range, colon and container diagnostics
            // on their ordinary paths. Non-logical values are validated below.
            let value = self.eval(expr, Some(bound), out)?;
            if let Value::Logical(mask) = &value {
                let selection = MaskSelection::scan(self, mask, bound)?;
                let count = selection.count;
                if let Some(indices) = selection.stride() {
                    (indices, (count, 1))
                } else {
                    let shape = if m.rows() == 1 {
                        (1, count)
                    } else {
                        (count, 1)
                    };
                    T::checked_len(shape.0, shape.1)?;
                    self.preflight_elements(count)?;
                    self.check_cancel()?;
                    let mut data = self.stored_buffer::<T>(count, false)?;
                    let source = m.data();
                    let at = |i: usize| source[i];
                    let copy = |first: usize, run: &mut [T::Element]| {
                        run.copy_from_slice(&source[first..first + run.len()]);
                    };
                    selection.fill(self, &mut data, at, copy)?;
                    return T::from_vec(shape.0, shape.1, data);
                }
            } else {
                subscript_value_with_limit(self, value, Some(bound), bound)?
            }
        } else {
            subscript_arg_with_limit(self, &args[0], Some(bound), bound, out)?
        };
        if args.len() == 1
            && let Indices::Explicit(values) = &rows
            && values.is_nd()
        {
            *nd_shape = Some(values.dims().into_owned());
        }
        let columns = if args.len() == 2 {
            let (columns, _) = if container_diagnostics {
                super::cell_ops::cel_subscript_arg(self, &args[1], m.cols(), m.cols(), out)?
            } else {
                subscript_arg_with_limit(self, &args[1], Some(m.cols()), m.cols(), out)?
            };
            shape = (rows.len(), columns.len());
            Some(columns)
        } else {
            // The source-orientation rule is for vector indices; an N-D index keeps its shape.
            if nd_shape.is_none()
                && !is_colon_arg(self, &args[0])
                && (m.rows() == 1 || m.cols() == 1)
                && match &rows {
                    // A logical mask selects a vector of hits. The mask's own shape
                    // does not matter: a vector source keeps its orientation
                    // (Octave 10.3; MathWorks logical indexing).
                    Indices::Mask(_, _) | Indices::LogicalStride { .. } => true,
                    _ => shape.0 == 1 || shape.1 == 1,
                }
            {
                shape = if m.rows() == 1 {
                    (1, rows.len())
                } else {
                    (rows.len(), 1)
                };
            }
            None
        };
        let count = T::checked_len(shape.0, shape.1)?;
        // Reject oversized evaluation before allocating the result. eval charges
        // the returned matrix once; this is a preflight, not another charge.
        self.preflight_elements(count * T::BYTES.div_ceil(8))?;
        self.check_cancel()?;
        let contiguous = if let Some(columns) = &columns {
            if rows.contiguous() == Some(0) && rows.len() == m.rows() {
                columns.contiguous().map(|c| c * m.rows())
            } else {
                None
            }
        } else {
            rows.contiguous()
        };
        let stride = if columns.is_none() {
            match &rows {
                Indices::Stride { start, step, .. } if matches!(*step, 1 | 2) => {
                    Some((*start, *step as usize))
                }
                _ => None,
            }
        } else {
            None
        };
        if contiguous == Some(0) && count == m.len() {
            return m.reshape(shape.0, shape.1);
        }
        // Only the real double mask gather has a measured lower cutoff.
        let parallel_from = match (&rows, &columns) {
            (Indices::Mask(..), None) if T::BYTES == 8 => T::PAR_COPY / 4,
            _ => T::PAR_COPY,
        };
        if contiguous.is_none() && count >= parallel_from && rayon::current_num_threads() > 1 {
            let data = self.parallel_gather(m, &rows, columns.as_ref(), count)?;
            let mut result = T::from_vec(shape.0, shape.1, data)?;
            if let Some((start, step)) = stride {
                result.inherit_stride(m, start, step);
            }
            return Ok(result);
        }
        let mut data = self.stored_buffer::<T>(count, false)?;
        if count == 0 {
            return T::from_vec(shape.0, shape.1, data);
        }
        if let Some(start) = contiguous {
            self.append_slice(&mut data, &m.data()[start..start + count])?;
        } else if let Some(columns) = &columns {
            for c in 0..columns.len() {
                self.check_cancel()?;
                let offset = columns.at(c) * m.rows();
                if let Some(start) = rows.contiguous() {
                    self.append_slice(
                        &mut data,
                        &m.data()[offset + start..offset + start + rows.len()],
                    )?;
                } else {
                    for first in (0..rows.len()).step_by(CHUNK) {
                        self.check_cancel()?;
                        data.extend(
                            (first..(first + CHUNK).min(rows.len()))
                                .map(|r| m.data()[offset + rows.at(r)]),
                        );
                    }
                }
            }
        } else if let Indices::Mask(positions, _) = &rows {
            let source = m.data();
            for chunk in positions.chunks(CHUNK) {
                self.check_cancel()?;
                data.extend(chunk.iter().map(|&at| source[at as usize]));
            }
        } else {
            for first in (0..rows.len()).step_by(CHUNK) {
                self.check_cancel()?;
                data.extend((first..(first + CHUNK).min(rows.len())).map(|i| m.data()[rows.at(i)]));
            }
        }
        let mut result = T::from_vec(shape.0, shape.1, data)?;
        if let Some(start) = contiguous {
            result.inherit_contiguous(m, start);
        } else if let Some((start, step)) = stride {
            result.inherit_stride(m, start, step);
        }
        Ok(result)
    }
}

/// Whether an integer or single operand makes `start:step:stop` typed.
pub(super) fn typed_range_operands(first: &Value, step: Option<&Value>, last: &Value) -> bool {
    use super::typed_values::is_typed;
    is_typed(first) || is_typed(last) || step.is_some_and(is_typed)
}

/// An indexing subscript either deferred as an expression (preserving `:` / `end`
/// / fast range paths) or already expanded from a comma-separated list.
pub(super) enum SubscriptArg<'a> {
    Expr(&'a Expr),
    Value(Value),
}

fn expand_end_bound(dims: &[usize], pos: usize, remaining: usize) -> Option<usize> {
    let min_total = pos.saturating_add(1).saturating_add(remaining);
    if min_total <= 1 {
        dims.iter().try_fold(1usize, |acc, &d| acc.checked_mul(d))
    } else if pos + 1 < min_total {
        Some(dims.get(pos).copied().unwrap_or(1))
    } else if pos < dims.len() {
        dims[pos..]
            .iter()
            .try_fold(1usize, |acc, &d| acc.checked_mul(d))
    } else {
        Some(1)
    }
}

/// Expand comma-separated list arguments (such as `C{:}`, `S(k).SubarrayIdx{:}`,
/// or `S.idx`) in an indexing subscript list in left-to-right order while
/// resolving `end` against the target dimensions and keeping trailing
/// non-expanding expressions deferred for fast colon/range paths.
pub(super) fn expand_subscripts<'a>(
    engine: &mut Engine,
    args: &'a [Expr],
    dims: &[usize],
    out: &mut Execution,
) -> Result<Vec<SubscriptArg<'a>>> {
    let mut expanded = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        let remaining = args.len() - 1 - i;
        if arg.may_expand() {
            let end = expand_end_bound(dims, expanded.len(), remaining);
            let list = engine.eval_list(arg, end, out)?;
            if expanded.len().saturating_add(list.len()) > 32 {
                return Err("Indexing requires between one and 32 subscripts".into());
            }
            expanded.extend(list.into_iter().map(SubscriptArg::Value));
        } else if !engine.colon_subscript(arg) && args[i + 1..].iter().any(Expr::may_expand) {
            // Evaluate eagerly before any later cs-list so side effects stay left-to-right.
            let end = expand_end_bound(dims, expanded.len(), remaining);
            let value = engine.eval(arg, end, out)?;
            if expanded.len() >= 32 {
                return Err("Indexing requires between one and 32 subscripts".into());
            }
            expanded.push(SubscriptArg::Value(value));
        } else {
            if expanded.len() >= 32 {
                return Err("Indexing requires between one and 32 subscripts".into());
            }
            expanded.push(SubscriptArg::Expr(arg));
        }
    }
    Ok(expanded)
}

pub(super) fn is_colon_arg(engine: &Engine, arg: &SubscriptArg<'_>) -> bool {
    match arg {
        SubscriptArg::Expr(expr) => engine.colon_subscript(expr),
        SubscriptArg::Value(val) => val.is_colon_character(),
    }
}

pub(super) fn subscript_arg_with_limit(
    engine: &mut Engine,
    arg: &SubscriptArg<'_>,
    bound: Option<usize>,
    maximum: usize,
    out: &mut Execution,
) -> Result<(Indices, (usize, usize))> {
    match arg {
        SubscriptArg::Expr(expr) => engine.subscript_with_limit(expr, bound, maximum, out),
        SubscriptArg::Value(val) => subscript_value_with_limit(engine, val.clone(), bound, maximum),
    }
}

pub(super) fn subscript_value_with_limit(
    engine: &mut Engine,
    evaluated: Value,
    bound: Option<usize>,
    maximum: usize,
) -> Result<(Indices, (usize, usize))> {
    let values = match super::sparse_fns::index_value(engine, evaluated)? {
        Value::Logical(mask) => {
            let indices = MaskSelection::scan(engine, &mask, maximum)?.indices(engine)?;
            let count = indices.len();
            return Ok((indices, (count, 1)));
        }
        value if value.is_colon_character() => {
            let len = bound.unwrap_or(0);
            let all = Indices::Stride {
                start: 0,
                step: 1,
                len,
            };
            return Ok((all, (len, 1)));
        }
        value => value.matrix(&engine.cancel)?,
    };
    validate_index_matrix(engine, values, maximum)
}

fn validate_index_matrix(
    engine: &mut Engine,
    values: Matrix,
    maximum: usize,
) -> Result<(Indices, (usize, usize))> {
    for chunk in values.data().chunks(CHUNK) {
        engine.check_cancel()?;
        for &x in chunk {
            if !x.is_finite() || x.fract() != 0.0 || x < 1.0 || x > maximum as f64 {
                return Err(engine.raise(
                    format!("Index must be an integer between 1 and {maximum}"),
                    "MATLAB:badsubscript".into(),
                ));
            }
        }
    }
    let shape = (values.rows(), values.cols());
    if values.len() == 1 {
        Ok((
            Indices::Stride {
                start: values.data()[0] as usize - 1,
                step: 1,
                len: 1,
            },
            shape,
        ))
    } else {
        Ok((Indices::Explicit(values), shape))
    }
}

pub(super) fn index_array_args<T: StoredArray>(
    engine: &mut Engine,
    m: &T,
    args: &[SubscriptArg<'_>],
    out: &mut Execution,
    container_diagnostics: bool,
) -> Result<T> {
    let mut nd_shape = None;
    let result = engine
        .index_array_folded(m, args, out, container_diagnostics, &mut nd_shape)?
        .inherit_class(m)
        .inherit_index_provenance(m);
    match nd_shape {
        Some(dims) => result.with_nd_dims(&dims),
        None => Ok(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn cancelled_mask_fill_never_exposes_reserved_slots() {
        for threads in [1, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                // Dense, half full and sparse chunks use different kernels.
                for step in [100, 2, 40] {
                    let len = PAR_MASK + 5;
                    let bytes = (0..len).map(|i| u8::from((i % step == 0) == (step != 100)));
                    let mask =
                        crate::LogicalMatrix::from_canonical_vec(len, 1, bytes.collect()).unwrap();
                    let mut engine = Engine::default();
                    let selection = MaskSelection::scan(&mut engine, &mask, len).unwrap();
                    assert_eq!(selection.parallel, threads > 1);
                    let copy = |first: usize, run: &mut [usize]| {
                        for (i, value) in run.iter_mut().enumerate() {
                            *value = first + i;
                        }
                    };
                    let mut output = Vec::with_capacity(selection.count);
                    let stop = |i: usize| {
                        engine.cancel.store(true, Ordering::Relaxed);
                        i
                    };
                    assert!(selection.fill(&engine, &mut output, stop, copy).is_err());
                    assert!(output.is_empty());

                    engine.cancel.store(false, Ordering::Relaxed);
                    selection.fill(&engine, &mut output, |i| i, copy).unwrap();
                    let hits = (0..len).filter(|&i| mask.data()[i] != 0);
                    assert!(hits.eq(output.iter().copied()));
                }
            });
        }
    }
}
