//! MATLAB reduction forms: sum/mean(A[,dim]), [M,I] = min/max(A[,[],dim]),
//! min/max(A,B), any/all(A[,dim]) and [r,c,v] = find(A[,n[,'first'|'last']]).
//! Like unique and ismember, `mask[i]` says whether output i is requested.
use super::logical_values::broadcast_error;
use super::{Engine, Value};
use crate::{
    Array, ComplexMatrix, LogicalMatrix, Matrix, Result,
    broadcast2::Broadcast2,
    logical::ArrayRef,
    matrix::{
        Extreme, MAX_ELEMENTS, find_nonzero, find_nonzero_complex, find_shape, truth_along,
        truth_along_complex,
    },
};

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "sum" | "mean" | "min" | "max" | "any" | "all" | "find"
    )
}

/// Character arrays reduce as their stored UTF-16 code values and shape and give double results.
enum Input {
    Real(Matrix),
    Logical(LogicalMatrix),
    Complex(ComplexMatrix),
    Char(Matrix),
}

fn index_value(index: Option<Matrix>) -> Result<Value> {
    Ok(Value::Matrix(match index {
        Some(index) => index,
        None => Matrix::filled(0, 0, 0.)?,
    }))
}

fn extreme(name: &str) -> Extreme {
    if name == "min" {
        Extreme::Min
    } else {
        Extreme::Max
    }
}

/// Two-argument real min: ties (0 and -0) keep the first operand; NaN loses
/// unless both are NaN. Shared with slot loops.
pub(super) fn pair_min(x: f64, y: f64) -> f64 {
    if y < x || x.is_nan() { y } else { x }
}
/// Two-argument real max, with the same tie and NaN rules as `pair_min`.
pub(super) fn pair_max(x: f64, y: f64) -> f64 {
    if y > x || x.is_nan() { y } else { x }
}

impl Engine {
    fn reduction_input(&self, name: &str, value: &Value) -> Result<Input> {
        Ok(match value {
            Value::Matrix(m) => Input::Real(m.clone()),
            Value::Logical(m) => Input::Logical(m.clone()),
            Value::Complex(m) => Input::Complex(m.clone()),
            Value::Container(Array::Typed(t)) if !t.is_integer() => Input::Real(t.to_matrix()?),
            value if value.is_character() => Input::Char(value.clone().matrix(&self.cancel)?),
            // Double-quoted literals keep their earlier code reductions.
            Value::QuotedString(text) => {
                Input::Char(Value::Text(text.clone()).matrix(&self.cancel)?)
            }
            _ => {
                return Err(format!(
                    "{name} requires numeric, logical or character input"
                ));
            }
        })
    }
    /// Real double data: logical and character inputs convert to double.
    fn real_input(&self, name: &str, input: Input) -> Result<Matrix> {
        match input {
            Input::Real(m) | Input::Char(m) => Ok(m),
            Input::Logical(m) => m.to_numeric(&self.cancel),
            Input::Complex(_) => Err(format!(
                "{name} of complex values is not implemented; use real and imag"
            )),
        }
    }
    pub(super) fn reduction_dimension(&self, name: &str, value: &Value) -> Result<usize> {
        let dim = match value {
            Value::Matrix(m) if m.len() == 1 => m.data()[0],
            _ => {
                return Err(format!(
                    "{name} dimension must be a positive integer scalar"
                ));
            }
        };
        if !(dim >= 1. && dim.fract() == 0. && dim <= MAX_ELEMENTS as f64) {
            return Err(format!(
                "{name} dimension must be a positive integer <= {MAX_ELEMENTS}"
            ));
        }
        Ok(dim as usize)
    }
    /// `outputs` is the number of assignment targets (1 for an expression).
    pub fn reduction_call(
        &mut self,
        name: &str,
        args: &[Value],
        outputs: usize,
        mask: [bool; 3],
    ) -> Result<Vec<Value>> {
        self.check_cancel()?;
        let values = match name {
            "sum" | "mean" | "any" | "all" => {
                let (input, dim) = match args {
                    [a] => (a, None),
                    [a, d] => (a, Some(self.reduction_dimension(name, d)?)),
                    _ => {
                        return Err(format!("Invalid arguments for {name}"));
                    }
                };
                let input = self.reduction_input(name, input)?;
                vec![if matches!(name, "sum" | "mean") {
                    let a = self.real_input(name, input)?;
                    Value::Matrix(a.sum_along(dim, name == "mean", &self.cancel)?)
                } else {
                    let all = name == "all";
                    Value::Logical(match input {
                        Input::Real(m) | Input::Char(m) => {
                            truth_along(ArrayRef::Numeric(&m), all, dim, &self.cancel)?
                        }
                        Input::Logical(m) => {
                            truth_along(ArrayRef::Logical(&m), all, dim, &self.cancel)?
                        }
                        Input::Complex(m) => truth_along_complex(&m, all, dim, &self.cancel)?,
                    })
                }]
            }
            "min" | "max" => self.extreme_call(name, args, outputs, mask)?,
            _ => self.find_call(args, outputs, mask)?,
        };
        self.check_cancel()?;
        Ok(values)
    }
    fn extreme_call(
        &mut self,
        name: &str,
        args: &[Value],
        outputs: usize,
        mask: [bool; 3],
    ) -> Result<Vec<Value>> {
        let kind = extreme(name);
        let dim = match args {
            [_] => None,
            [a, b] => {
                if outputs > 1 {
                    return Err(format!(
                        "{name} with two matrices to compare and two output arguments is not supported"
                    ));
                }
                let single = super::complex_values::is_single_value(a)
                    || super::complex_values::is_single_value(b);
                let a = self.reduction_input(name, a)?;
                let b = self.reduction_input(name, b)?;
                return Ok(vec![self.extreme_pair(name, kind, a, b, single)?]);
            }
            [_, b, d] => {
                let empty = match b {
                    Value::Matrix(m) => m.is_empty(),
                    Value::Logical(m) => m.is_empty(),
                    _ => false,
                };
                if !empty {
                    return Err(format!(
                        "{name} with two matrices to compare and a working dimension is not supported"
                    ));
                }
                Some(self.reduction_dimension(name, d)?)
            }
            _ => {
                return Err(format!("Invalid arguments for {name}"));
            }
        };
        Ok(match self.reduction_input(name, &args[0])? {
            Input::Complex(a) => {
                let single = a.is_single();
                let (values, index) = a.extreme_along(kind, dim, mask[1], &self.cancel)?;
                let values = self.narrowed(values)?;
                let values = if single {
                    super::complex_values::cast_single_value(&self.cancel, values)?
                } else {
                    values
                };
                vec![values, index_value(index)?]
            }
            input => {
                let logical = matches!(input, Input::Logical(_));
                let a = self.real_input(name, input)?;
                let (values, index) = a.extreme_along(kind, dim, mask[1], &self.cancel)?;
                vec![self.as_class(values, logical)?, index_value(index)?]
            }
        })
    }
    /// The reference gives a real result when every imaginary part of a complex one is zero.
    pub(super) fn narrowed(&self, m: ComplexMatrix) -> Result<Value> {
        for chunk in m.data().chunks(8192) {
            self.check_cancel()?;
            if chunk.iter().any(|z| z.im != 0.) {
                return Ok(Value::Complex(m));
            }
        }
        Ok(Value::Matrix(m.real(&self.cancel)?))
    }
    /// min/max of logical data is logical; every other input class gives double.
    fn as_class(&self, m: Matrix, logical: bool) -> Result<Value> {
        Ok(if logical {
            Value::Logical(LogicalMatrix::from_numeric(&m, &self.cancel)?)
        } else {
            Value::Matrix(m)
        })
    }
    fn extreme_pair(
        &mut self,
        name: &str,
        kind: Extreme,
        a: Input,
        b: Input,
        single: bool,
    ) -> Result<Value> {
        if matches!(a, Input::Complex(_)) || matches!(b, Input::Complex(_)) {
            let complex = |input: Input| match input {
                Input::Complex(m) => Ok(m),
                real => ComplexMatrix::from_real(&self.real_input(name, real)?, &self.cancel),
            };
            let (mut a, mut b) = (complex(a)?, complex(b)?);
            if single {
                a = a.cast_single(&self.cancel)?;
                b = b.cast_single(&self.cancel)?;
            }
            let shape = Broadcast2::new((a.rows(), a.cols()), (b.rows(), b.cols()))
                .map_err(|message| broadcast_error(self, message))?;
            let n = ComplexMatrix::checked_len(shape.rows, shape.cols)?;
            self.preflight_elements(n * 2)?;
            let value = self.narrowed(a.extreme_pair(&b, kind, &self.cancel)?)?;
            return if single {
                super::complex_values::cast_single_value(&self.cancel, value)
            } else {
                Ok(value)
            };
        }
        if let (Input::Logical(a), Input::Logical(b)) = (&a, &b) {
            let shape = Broadcast2::new((a.rows(), a.cols()), (b.rows(), b.cols()))
                .map_err(|message| broadcast_error(self, message))?;
            self.preflight_elements(shape.len())?;
            let op = match kind {
                Extreme::Min => crate::logical::BooleanOp::And,
                Extreme::Max => crate::logical::BooleanOp::Or,
            };
            return Ok(Value::Logical(a.combine(b, op, &self.cancel)?));
        }
        let (a, b) = (self.real_input(name, a)?, self.real_input(name, b)?);
        let shape = Broadcast2::new((a.rows(), a.cols()), (b.rows(), b.cols()))
            .map_err(|message| broadcast_error(self, message))?;
        self.preflight_elements(shape.len())?;
        let pair = match kind {
            Extreme::Min => shape.zip_real(&a, &b, &self.cancel, pair_min),
            Extreme::Max => shape.zip_real(&a, &b, &self.cancel, pair_max),
        }?;
        Ok(Value::Matrix(pair))
    }
    fn find_call(&self, args: &[Value], outputs: usize, mask: [bool; 3]) -> Result<Vec<Value>> {
        let (limit, last) = match args {
            [_] => (None, false),
            [_, n] | [_, n, _] => {
                let n = match n {
                    Value::Matrix(m) if m.len() == 1 => m.data()[0],
                    _ => f64::NAN,
                };
                if !(n >= 1. && n.fract() == 0. && n <= u32::MAX as f64) {
                    return Err("find count n must be a positive integer scalar".into());
                }
                let direction = match args.get(2) {
                    None => None,
                    Some(
                        d @ (Value::Text(_)
                        | Value::QuotedString(_)
                        | Value::Container(Array::Character(_))),
                    ) => Some(self.text_value(d.clone())?),
                    Some(_) => return Err("find direction must be 'first' or 'last'".into()),
                };
                let last = match direction.as_deref() {
                    None => false,
                    Some(d) if d.eq_ignore_ascii_case("first") => false,
                    Some(d) if d.eq_ignore_ascii_case("last") => true,
                    Some(_) => return Err("find direction must be 'first' or 'last'".into()),
                };
                (Some(n as usize), last)
            }
            _ => return Err("Use find(X), find(X,n) or find(X,n,'first'|'last')".into()),
        };
        let input = self.reduction_input("find", &args[0])?;
        let (rows, cols, found) = match &input {
            Input::Real(m) | Input::Char(m) => (
                m.rows(),
                m.cols(),
                find_nonzero(ArrayRef::Numeric(m), limit, last, &self.cancel)?,
            ),
            Input::Logical(m) => (
                m.rows(),
                m.cols(),
                find_nonzero(ArrayRef::Logical(m), limit, last, &self.cancel)?,
            ),
            Input::Complex(m) => (
                m.rows(),
                m.cols(),
                find_nonzero_complex(m, limit, last, &self.cancel)?,
            ),
        };
        let (out_rows, out_cols) = find_shape(rows, cols, found.len());
        let numbers = |f: &dyn Fn(usize) -> f64| -> Result<Value> {
            self.check_cancel()?;
            let values = found.iter().map(|&i| f(i)).collect();
            Ok(Value::Matrix(Matrix::from_column_vec(
                out_rows, out_cols, values,
            )?))
        };
        if outputs <= 1 {
            return Ok(vec![numbers(&|i| (i + 1) as f64)?]);
        }
        let skipped = || index_value(None);
        let stride = rows.max(1);
        let mut values = vec![
            if mask[0] {
                numbers(&|i| (i % stride + 1) as f64)?
            } else {
                skipped()?
            },
            if mask[1] {
                numbers(&|i| (i / stride + 1) as f64)?
            } else {
                skipped()?
            },
        ];
        if outputs > 2 {
            values.push(match &input {
                _ if !mask[2] => skipped()?,
                Input::Real(m) | Input::Char(m) => numbers(&|i| m.data()[i])?,
                Input::Logical(_) => Value::Logical(LogicalMatrix::filled(
                    out_rows,
                    out_cols,
                    true,
                    &self.cancel,
                )?),
                Input::Complex(m) => {
                    let picked = found.iter().map(|&i| m.data()[i]).collect();
                    self.narrowed(ComplexMatrix::from_column_vec(
                        out_rows,
                        out_cols,
                        picked,
                        &self.cancel,
                    )?)?
                }
            });
        }
        Ok(values)
    }
}
