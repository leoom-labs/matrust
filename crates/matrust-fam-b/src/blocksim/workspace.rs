//! Bounded model workspace values and their lossless .mrsim representation.
use crate::{
    Array, CharacterRow, ComplexMatrix, LogicalMatrix, Matrix, NumericClass, Result, StructArray,
    TypedArray,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};

pub const MAX_VARIABLES: usize = 10_000;
pub const MAX_BYTES: usize = 64 << 20;

pub fn validate(values: &BTreeMap<String, Array>, limit: usize) -> Result<()> {
    if values.len() > MAX_VARIABLES
        || values.iter().try_fold(0usize, |sum, (name, a)| {
            if !crate::files::valid_name(name) || crate::syntax::keyword(name) {
                return Err(format!(
                    "Invalid variable name '{name}' in model workspace."
                ));
            }
            validate_array(a, 0)?;
            sum.checked_add(name.len())
                .and_then(|n| n.checked_add(a.retained_bytes()))
                .ok_or_else(|| "Model workspace size overflow.".to_string())
        })? > limit.min(MAX_BYTES)
    {
        return Err("Model workspace exceeds its memory or variable count limit.".into());
    }
    Ok(())
}

fn validate_array(a: &Array, depth: usize) -> Result<()> {
    if depth > 16 {
        return Err("Model workspace struct nesting exceeds 16 levels.".into());
    }
    match a {
        Array::Numeric(_)
        | Array::Complex(_)
        | Array::Typed(_)
        | Array::Logical(_)
        | Array::Character(_) => Ok(()),
        Array::Struct(s) => {
            // Interpreter handle objects use reserved struct fields, not value structs.
            if s.field_names().iter().any(|n| n == "MatRustHandle") {
                return Err("Model workspace handle objects are not supported yet.".into());
            }
            for i in 0..s.slot_count() {
                validate_array(s.slot(i)?, depth + 1)?;
            }
            Ok(())
        }
        _ => Err(
            "Model workspace supports numeric, logical, character and struct arrays only.".into(),
        ),
    }
}

#[derive(Serialize, Deserialize)]
pub struct StoredArray {
    dims: Vec<usize>,
    data: StoredData,
}

/// Floating point bits preserve NaN, infinities and signed zero in JSON.
#[derive(Serialize, Deserialize)]
#[serde(tag = "class", content = "values")]
enum StoredData {
    Double(Vec<u64>),
    Complex(Vec<[u64; 2]>),
    Typed(NumericClass, Vec<u8>),
    Logical(Vec<u8>),
    Char(Vec<u16>),
    Struct(Vec<String>, Vec<StoredArray>),
    Unsupported,
}

pub fn encode(a: &Array) -> StoredArray {
    let data = match a {
        Array::Numeric(m) => StoredData::Double(m.data().iter().map(|x| x.to_bits()).collect()),
        Array::Complex(m) => StoredData::Complex(
            m.data()
                .iter()
                .map(|x| [x.re.to_bits(), x.im.to_bits()])
                .collect(),
        ),
        Array::Typed(m) => StoredData::Typed(m.class(), m.to_le_bytes()),
        Array::Logical(m) => StoredData::Logical(m.data().to_vec()),
        Array::Character(m) => StoredData::Char(m.units().to_vec()),
        Array::Struct(s) => StoredData::Struct(
            s.field_names().to_vec(),
            (0..s.slot_count())
                .map(|i| encode(s.slot(i).expect("existing struct slot")))
                .collect(),
        ),
        _ => StoredData::Unsupported,
    };
    StoredArray {
        dims: a.dims().to_vec(),
        data,
    }
}

pub fn decode(a: StoredArray, cancel: &AtomicBool) -> Result<Array> {
    decode_inner(a, cancel, 0)
}

fn decode_inner(a: StoredArray, cancel: &AtomicBool, depth: usize) -> Result<Array> {
    crate::dsp::check_cancel(cancel)?;
    if depth > 16 || a.dims.len() < 2 || a.dims.len() > 32 {
        return Err("Invalid model workspace dimensions or nesting.".into());
    }
    let n = crate::files::checked_dimension_product(&a.dims)?;
    if n > MAX_BYTES / 8 {
        return Err("Model workspace array exceeds its size limit.".into());
    }
    let r = a.dims[0];
    let c = a.dims[1..]
        .iter()
        .try_fold(1usize, |n, d| n.checked_mul(*d))
        .ok_or("Model workspace dimensions overflow.")?;
    let value = match a.data {
        StoredData::Double(v) => Array::Numeric(Matrix::from_column_vec(
            r,
            c,
            v.into_iter().map(f64::from_bits).collect(),
        )?),
        StoredData::Complex(v) => Array::Complex(ComplexMatrix::from_column_vec(
            r,
            c,
            v.into_iter()
                .map(|[re, im]| crate::Complex64::new(f64::from_bits(re), f64::from_bits(im)))
                .collect(),
            cancel,
        )?),
        StoredData::Typed(class, v) => Array::Typed(TypedArray::from_le_bytes(class, r, c, &v)?),
        StoredData::Logical(v) => Array::Logical(LogicalMatrix::from_column_vec(r, c, v, cancel)?),
        StoredData::Char(v) => Array::Character(CharacterRow::from_column_major(r, c, v, cancel)?),
        StoredData::Struct(fields, slots) => {
            if a.dims.len() != 2 {
                return Err("N-D struct arrays are not supported yet.".into());
            }
            let slots = slots
                .into_iter()
                .map(|s| decode_inner(s, cancel, depth + 1).map(Arc::new))
                .collect::<Result<_>>()?;
            return Ok(Array::Struct(StructArray::from_slots(
                r, c, fields, slots, cancel,
            )?));
        }
        StoredData::Unsupported => return Err("Unsupported model workspace value.".into()),
    };
    value.with_dims(&a.dims)
}
