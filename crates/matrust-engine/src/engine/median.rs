use super::{Engine, Value};
use crate::{
    Result,
    matrix::{MAX_ELEMENTS, MedianAxis},
};

impl Engine {
    pub(super) fn median_call(&self, args: &[Value]) -> Result<Value> {
        self.check_cancel()?;
        let mut weights = None;
        let mut kept = Vec::new();
        let args = match super::nd_reduce::weights_at(args) {
            Some(at) if at + 1 < args.len() => {
                weights = Some(self.real_arg("median", &args[at + 1])?);
                kept.extend(args[..at].iter().chain(&args[at + 2..]).cloned());
                kept.as_slice()
            }
            _ => args,
        };
        let mut count = args.len();
        let mut omit_nan = false;
        if let Some(Value::Text(flag)) = args.last() {
            match flag.to_ascii_lowercase().as_str() {
                "omitnan" | "omitmissing" => {
                    omit_nan = true;
                    count -= 1;
                }
                "includenan" | "includemissing" => {
                    count -= 1;
                }
                _ => {}
            }
        }
        if !(1..=2).contains(&count) {
            return Err(
                "Use median(A[, dim|'all'][, 'omitnan'|'includenan'][, 'Weights', W])".into(),
            );
        }
        let input = match &args[0] {
            Value::Matrix(matrix) => matrix,
            Value::Logical(_) => return Err("median logical input is pending verification of MATLAB output-class and empty semantics".into()),
            _ => return Err("median requires a real numeric array".into()),
        };
        let axis = if count == 1 {
            MedianAxis::Default
        } else {
            match &args[1] {
                Value::Text(flag) if flag.eq_ignore_ascii_case("all") => MedianAxis::All,
                Value::Matrix(dim) if dim.len() == 1 => {
                    let value = dim.as_scalar()?;
                    if !value.is_finite()
                        || value < 1.
                        || value.fract() != 0.
                        || value > MAX_ELEMENTS as f64
                    {
                        return Err(format!(
                            "median dimension must be a positive integer <= {MAX_ELEMENTS}"
                        ));
                    }
                    MedianAxis::Dimension(value as usize)
                }
                _ => return Err("Invalid median dimension or option".into()),
            }
        };
        self.preflight_elements(input.median_output_len(axis)?)?;
        if let Some(weights) = weights {
            let dim = match axis {
                MedianAxis::Default => None,
                MedianAxis::Dimension(dim) => Some(dim),
                MedianAxis::All => {
                    return Err("median: 'Weights' needs a dimension, not 'all'".into());
                }
            };
            return self
                .weighted_median(input, &weights, dim, omit_nan)
                .map(Value::Matrix);
        }
        Ok(Value::Matrix(input.median(axis, omit_nan, &self.cancel)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn median_preflights_result_budget_and_does_not_charge_or_mutate_input() {
        let engine = Engine {
            evaluated_elements: 32 * 1024 * 1024 - 1,
            ..Default::default()
        };
        let input = crate::Matrix::from_column_slice(2, 2, &[1., 2., 3., 4.]).unwrap();
        let pointer = input.data().as_ptr();
        let args = [Value::Matrix(input.clone())];
        assert!(
            engine
                .median_call(&args)
                .unwrap_err()
                .contains("evaluation budget")
        );
        assert_eq!(input.data().as_ptr(), pointer);
        assert_eq!(engine.evaluated_elements, 32 * 1024 * 1024 - 1);
        assert!(
            engine
                .median_call(&[args[0].clone(), Value::Text("all".into())])
                .is_ok()
        );
    }
}
