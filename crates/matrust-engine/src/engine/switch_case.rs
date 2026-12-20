//! `switch` selection: scalar equality for numbers, exact text for character
//! rows, and any-element matching for cell cases. First match wins.
use super::{Engine, Execution};
use crate::{
    Array, Result, Scalar,
    syntax::{Expr, Statement, SwitchCase},
};

/// Numeric for `switch`: double, logical, complex, integer, single and sparse
/// all compare by value (MATLAB `switch` uses `==` for numbers).
fn is_number(a: &Array) -> bool {
    a.is_numeric_array() || matches!(a, Array::Typed(_) | Array::Sparse(_))
}

fn same_number(a: Scalar, b: Scalar) -> bool {
    if let (Scalar::Integer(a), Scalar::Integer(b)) = (a, b) {
        a == b
    } else if a.is_complex() || b.is_complex() {
        a.into_complex() == b.into_complex()
    } else {
        matches!((a.into_real(), b.into_real()), (Ok(a), Ok(b)) if a == b)
    }
}

fn same_value(subject: &Array, case: &Array) -> bool {
    match (subject, case) {
        (Array::Str(a), Array::Str(b)) => {
            a.len() == 1 && b.len() == 1 && a.data()[0].is_some() && a.data()[0] == b.data()[0]
        }
        (Array::Str(s), Array::Character(c)) | (Array::Character(c), Array::Str(s)) => {
            s.len() == 1
                && c.rows() <= 1
                && s.data()[0]
                    .as_ref()
                    .is_some_and(|s| s.encode_utf16().eq(c.units().iter().copied()))
        }
        (Array::Character(a), Array::Character(b)) => {
            a.rows() == b.rows() && a.cols() == b.cols() && a.units() == b.units()
        }
        // One character against a number compares by code: 'a' matches 97.
        (Array::Character(c), number) | (number, Array::Character(c)) => {
            let [code] = c.units() else { return false };
            is_number(number)
                && number.len() == 1
                && number
                    .scalar(0, 0)
                    .is_ok_and(|n| same_number(Scalar::Real(f64::from(*code)), n))
        }
        (a, b) if is_number(a) && is_number(b) && a.len() == 1 && b.len() == 1 => {
            matches!((a.scalar(0, 0), b.scalar(0, 0)), (Ok(a), Ok(b)) if same_number(a, b))
        }
        _ => false,
    }
}

impl Engine {
    /// Body of the first matching case, else the `otherwise` body. Case
    /// expressions after the match are never evaluated.
    pub(super) fn select_switch<'a>(
        &mut self,
        subject: &Expr,
        cases: &'a [SwitchCase],
        otherwise: &'a [Statement],
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<&'a [Statement]> {
        let subject = self.eval(subject, None, out)?.array(&self.cancel)?;
        let valid = match &subject {
            Array::Character(text) => text.rows() <= 1,
            Array::Str(s) => s.len() == 1,
            other => is_number(other) && other.len() == 1,
        };
        if !valid {
            return Err("SWITCH expression must be a scalar or string constant.".into());
        }
        for case in cases {
            self.control_step(case.byte, byte)
                .or_else(|error| super::debugger::debug_pause(self, error, out))?;
            let candidate = self.eval(&case.value, None, out)?.array(&self.cancel)?;
            let matched = if let Array::Cell(cells) = &candidate {
                let mut matched = false;
                for i in 0..cells.len() {
                    if i.is_multiple_of(1024) {
                        self.check_cancel()?;
                    }
                    if same_value(&subject, cells.get_linear(i)?) {
                        matched = true;
                        break;
                    }
                }
                matched
            } else {
                same_value(&subject, &candidate)
            };
            if matched {
                return Ok(&case.body);
            }
        }
        Ok(otherwise)
    }
}
