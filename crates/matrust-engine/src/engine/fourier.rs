use super::{Engine, Value, nd};
use crate::{
    Array, Matrix, Result,
    dsp::{self, FftOptions, TransformDirection},
};
use std::sync::{Arc, atomic::AtomicBool};

/// At most one immutable plan per engine, shared cheaply by engine clones.
#[derive(Clone, Default)]
struct FourierPlan(Option<Arc<dyn rustfft::Fft<f64>>>);

fn integer(value: &Value) -> Result<usize> {
    let n = match value {
        Value::Matrix(a) if a.len() == 1 => a.data()[0],
        Value::Logical(a) if a.len() == 1 => f64::from(a.data()[0]),
        _ => return Err("FFT size/dimension must be a real or logical scalar".into()),
    };
    if !n.is_finite() || n < 0. || n.fract() != 0. || n > crate::matrix::MAX_ELEMENTS as f64 {
        return Err("FFT size/dimension must be a bounded nonnegative integer".into());
    }
    Ok(n as usize)
}

fn is_symmetric_flag(value: &Value) -> bool {
    match value {
        Value::Text(s) | Value::QuotedString(s) => s.eq_ignore_ascii_case("symmetric"),
        Value::Container(Array::Character(c)) if c.rows() == 1 && c.units().len() == 9 => c
            .units()
            .iter()
            .zip(b"symmetric")
            .all(|(&u, &b)| u <= 0x7f && (u as u8).eq_ignore_ascii_case(&b)),
        _ => false,
    }
}

impl Engine {
    pub(super) fn fourier_call(&mut self, name: &str, args: &[Value]) -> Result<Value> {
        self.check_cancel()?;
        if let Some(value) = self.fourier_nd(name, args)? {
            return Ok(value);
        }
        self.ext.get_or_default::<FourierPlan>().transform(
            name,
            args,
            self.evaluated_elements,
            &self.cancel,
        )
    }

    /// One dimension of an N-D array (or a dimension above 2 of a matrix):
    /// it moves to the front, the folded columns are transformed, and it
    /// moves back. None leaves a plain matrix call to the 2-D path.
    fn fourier_nd(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>> {
        // X, n, a dimension and a symmetry flag; the 2-D path refuses more.
        let Some(input) = args.first().filter(|_| args.len() <= 4) else {
            return Ok(None);
        };
        let dimension = match args.get(2) {
            Some(value) if !is_symmetric_flag(value) => Some(integer(value)?),
            _ => None,
        };
        if !input.is_nd() && dimension.is_none_or(|d| d <= 2) {
            return Ok(None);
        }
        let mut dims = input.dims().into_owned();
        let axis = match dimension {
            Some(d @ 1..=32) => d - 1,
            Some(_) => return Err("FFT dimension must be from 1 to 32".into()),
            None => dims.iter().position(|&d| d != 1).unwrap_or(0),
        };
        if dims.len() <= axis {
            dims.resize(axis + 1, 1);
        }
        let order: Vec<usize> = std::iter::once(axis)
            .chain((0..dims.len()).filter(|&d| d != axis))
            .collect();
        let order_value = Value::Matrix(Matrix::from_column_vec(
            1,
            order.len(),
            order.iter().map(|&d| (d + 1) as f64).collect(),
        )?);
        let front = nd::permute(self, "permute", &[input.clone(), order_value.clone()])?
            .ok_or("fft/ifft: the dimension could not be moved")?;
        let mut front_dims: Vec<usize> = order.iter().map(|&d| dims[d]).collect();
        let lanes = nd::shape_product(&front_dims[1..])?;
        let folded = match front {
            Value::Matrix(a) => Value::Matrix(a.reshape(dims[axis], lanes)?),
            Value::Logical(a) => Value::Logical(a.reshape(dims[axis], lanes)?),
            Value::Complex(a) => Value::Complex(
                a.reshape(dims[axis], lanes, &self.cancel)?
                    .with_single_class(a.is_single()),
            ),
            _ => return Err("fft/ifft require a real, logical or complex array".into()),
        };
        let mut call = args.to_vec();
        call[0] = folded;
        if call.len() == 1 || is_symmetric_flag(&call[1]) {
            call.insert(1, Value::Matrix(Matrix::filled(0, 0, 0.)?));
        }
        if dimension.is_some() {
            call[2] = Value::Matrix(Matrix::scalar(1.));
        } else {
            call.insert(2, Value::Matrix(Matrix::scalar(1.)));
        }
        let result = self.fourier_call(name, &call)?;
        front_dims[0] = result.dims()[0];
        let front_dims = crate::array::normalize_dims(&front_dims)?;
        let result = match result {
            Value::Matrix(a) => Value::Matrix(a.with_dims(&front_dims)?),
            Value::Complex(a) => {
                Value::Complex(a.with_dims(&front_dims)?.with_single_class(a.is_single()))
            }
            Value::Container(Array::Typed(a)) => {
                Value::Container(Array::Typed(a.with_dims(&front_dims)?))
            }
            _ => return Err("fft/ifft: unexpected result class".into()),
        };
        nd::permute(self, "ipermute", &[result, order_value])
    }

    /// Internal transforms also account for the caller's live temporary buffers.
    pub(super) fn fourier_with_retained(
        &self,
        name: &str,
        args: &[Value],
        retained_elements: usize,
    ) -> Result<Value> {
        self.check_cancel()?;
        FourierPlan::default().transform(
            name,
            args,
            self.evaluated_elements.saturating_add(retained_elements),
            &self.cancel,
        )
    }
}

impl FourierPlan {
    fn transform(
        &mut self,
        name: &str,
        args: &[Value],
        live_elements: usize,
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let symmetric = name == "ifft" && args.last().is_some_and(is_symmetric_flag);
        let args = if symmetric {
            &args[..args.len() - 1]
        } else {
            args
        };
        if !(1..=3).contains(&args.len()) {
            return Err("fft/ifft accept X, optional n (or []), and a dimension; symmetry flags are not implemented".into());
        }
        let input = match &args[0] {
            Value::Matrix(a) => Array::Numeric(a.clone()),
            Value::Logical(a) => Array::Logical(a.clone()),
            Value::Complex(a) => Array::Complex(a.clone()),
            _ => return Err("fft/ifft require a real, logical or complex array".into()),
        };
        let length = match args.get(1) {
            None => None,
            Some(Value::Matrix(a)) if a.is_empty() => None,
            Some(value) => Some(integer(value)?),
        };
        let dimension = args.get(2).map(integer).transpose()?;
        let remaining = (32usize * 1024 * 1024)
            .saturating_sub(live_elements)
            .checked_mul(8)
            .ok_or("FFT evaluation budget overflow")?;
        let direction = if name == "ifft" {
            TransformDirection::Inverse
        } else {
            TransformDirection::Forward
        };
        let single = matches!(&args[0], Value::Complex(z) if z.is_single());
        let options = FftOptions { length, dimension };
        let result = if symmetric {
            self.0 = None;
            dsp::fourier_symmetric(&input, options, remaining, cancel)?
        } else {
            options.fourier_with_plan(&input, direction, remaining, cancel, &mut self.0)?
        };
        match result {
            Array::Numeric(a) if single => Ok(Value::Container(Array::Typed(
                crate::TypedArray::from_matrix(crate::NumericClass::Single, &a)?,
            ))),
            Array::Numeric(a) => Ok(Value::Matrix(a)),
            Array::Complex(a) if single => Ok(Value::Complex(a.cast_single(cancel)?)),
            Array::Complex(a) => Ok(Value::Complex(a)),
            _ => unreachable!("Fourier results are double or complex double"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_fft_reuses_only_the_plan_and_rechecks_the_statement_budget() {
        let mut engine = Engine::default();
        let args = |x| {
            [
                Value::Matrix(crate::Matrix::scalar(x)),
                Value::Matrix(crate::Matrix::scalar(4096.)),
            ]
        };
        engine.fourier_call("fft", &args(1.)).unwrap();
        let first = engine.ext_ref::<FourierPlan>().0.clone().unwrap();
        engine.evaluated_elements = 32 * 1024 * 1024 - 4096 * 8;
        assert!(
            engine
                .fourier_call("fft", &args(2.))
                .unwrap_err()
                .contains("budget")
        );
        engine.evaluated_elements = 0;
        let Value::Complex(second) = engine.fourier_call("fft", &args(2.)).unwrap() else {
            panic!("expected the full complex spectrum")
        };
        assert!(Arc::ptr_eq(
            &first,
            engine.ext_ref::<FourierPlan>().0.as_ref().unwrap()
        ));
        assert_eq!((second.rows(), second.cols()), (1, 4096));
        assert!(second.data().iter().all(|z| z.re == 2. && z.im == 0.));
    }

    #[test]
    fn statement_budget_precedes_fft_planning_and_output_allocation() {
        let mut engine = Engine {
            evaluated_elements: 32 * 1024 * 1024,
            ..Engine::default()
        };
        let args = [Value::Matrix(crate::Matrix::scalar(1.))];
        assert!(
            engine
                .fourier_call("fft", &args)
                .unwrap_err()
                .contains("budget")
        );
        let sym_args = [
            Value::Matrix(crate::Matrix::scalar(1.)),
            Value::Text("symmetric".into()),
        ];
        assert!(
            engine
                .fourier_call("ifft", &sym_args)
                .unwrap_err()
                .contains("budget")
        );
    }
    #[test]
    fn fft_rejects_shared_character_arguments_before_generic_text_conversion() {
        let mut engine = Engine::default();
        let row = crate::CharacterRow::from_units(vec![0xd800; 65536], &engine.cancel).unwrap();
        let character = Value::Container(Array::Character(row.clone()));
        let mut out = super::super::Execution::default();
        let error = engine
            .call("fft", vec![character.clone(); 128], &mut out)
            .unwrap_err();
        assert!(error.contains("fft/ifft accept X"), "{error}");
        let error = engine.call("ifft", vec![character], &mut out).unwrap_err();
        assert!(
            error.contains("require a real, logical or complex"),
            "{error}"
        );
        assert_eq!(row.units()[0], 0xd800);
    }
}
