//! Stored material properties; rendering currently ignores lighting.
use super::{Result, Value, text};
use crate::Matrix;

#[derive(Clone, Debug)]
pub(crate) struct Lighting {
    pub names: [&'static str; 3],
    pub strengths: [f64; 5],
}
impl Default for Lighting {
    fn default() -> Self {
        Self {
            names: ["flat", "none", "reverselit"],
            strengths: [0.3, 0.6, 0.9, 10., 1.],
        }
    }
}
fn index(name: &str) -> Option<usize> {
    Some(match name {
        "facelighting" => 0,
        "edgelighting" => 1,
        "backfacelighting" => 2,
        "ambientstrength" => 3,
        "diffusestrength" => 4,
        "specularstrength" => 5,
        "specularexponent" => 6,
        "specularcolorreflectance" => 7,
        _ => return None,
    })
}
pub(super) fn get(l: &Lighting, name: &str) -> Option<Value> {
    let i = index(name)?;
    Some(if i < 3 {
        Value::Text(l.names[i].into())
    } else {
        Value::Matrix(Matrix::scalar(l.strengths[i - 3]))
    })
}
pub(super) fn set(l: &mut Lighting, name: &str, value: &Value) -> Result<bool> {
    let Some(i) = index(name) else {
        return Ok(false);
    };
    if i < 3 {
        let s = text(value)?.to_ascii_lowercase();
        let choices: &[&str] = if i == 2 {
            &["reverselit", "unlit", "lit"]
        } else {
            &["none", "flat", "gouraud", "phong"]
        };
        l.names[i] = *choices
            .iter()
            .find(|v| **v == s)
            .ok_or_else(|| format!("{name} has an invalid lighting value"))?;
    } else {
        let Value::Matrix(m) = value else {
            return Err(format!("{name} must be a real scalar"));
        };
        let n = m.as_scalar()?;
        if !n.is_finite()
            || if i == 6 {
                n < 1.
            } else {
                !(0. ..=1.).contains(&n)
            }
        {
            return Err(format!("{name} is out of range"));
        }
        l.strengths[i - 3] = n;
    }
    Ok(true)
}
