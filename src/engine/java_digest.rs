//! `java.security.MessageDigest` only (corpus round 3 decision; no Java
//! bridge): `md = java.security.MessageDigest.getInstance('SHA-512')` (or
//! 'SHA-256'), `md.update(bytes)` with an int8/uint8 vector, `h = md.digest`
//! (int8 column, Java bytes are signed; resets the digest as Java does) and
//! `md.reset()`. The object is a handle (objects.rs `ObjState::Digest`).
use super::Value;
use crate::syntax::Expr;
use crate::{Array, NumericClass, Result, TypedArray, typed_array::TypedData};
use sha2::{Digest, Sha256, Sha512};

pub(super) const CLASS: &str = "java.security.MessageDigest";
pub(super) const METHODS: &[&str] = &["update", "digest", "reset", "getAlgorithm"];

#[derive(Clone)]
pub(super) enum Hasher {
    Sha256(Sha256),
    Sha512(Sha512),
}

/// `java.security.MessageDigest.getInstance` (the receiver chain of a call).
pub(super) fn is_get_instance(e: &Expr) -> bool {
    let Expr::Field(class, method) = e else {
        return false;
    };
    let Expr::Field(package, name) = class.as_ref() else {
        return false;
    };
    let Expr::Field(root, security) = package.as_ref() else {
        return false;
    };
    method == "getInstance"
        && name == "MessageDigest"
        && security == "security"
        && matches!(root.as_ref(), Expr::Name(n) if n == "java")
}

pub(super) fn new(algorithm: &str) -> Result<Hasher> {
    match algorithm.to_ascii_uppercase().as_str() {
        "SHA-512" => Ok(Hasher::Sha512(Sha512::new())),
        "SHA-256" => Ok(Hasher::Sha256(Sha256::new())),
        _ => Err(format!(
            "MessageDigest: algorithm '{algorithm}' is not available"
        )),
    }
}

impl Hasher {
    pub(super) fn algorithm(&self) -> &'static str {
        match self {
            Hasher::Sha256(_) => "SHA-256",
            Hasher::Sha512(_) => "SHA-512",
        }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
    pub(super) fn reset(&mut self) {
        match self {
            Hasher::Sha256(h) => Digest::reset(h),
            Hasher::Sha512(h) => Digest::reset(h),
        }
    }
    /// update(bytes): an int8 or uint8 vector (uint8 bits are Java bytes).
    pub(super) fn update(&mut self, value: &Value) -> Result<()> {
        const BAD: &str = "MessageDigest.update: input must be an int8 or uint8 vector";
        let data: Vec<u8> = match value {
            Value::Container(Array::Typed(t)) if !t.is_nd() && (t.rows() <= 1 || t.cols() <= 1) => {
                match t.data() {
                    TypedData::Uint8(v) => v.to_vec(),
                    TypedData::Int8(v) => v.iter().map(|&b| b as u8).collect(),
                    _ => return Err(BAD.into()),
                }
            }
            _ => return Err(BAD.into()),
        };
        match self {
            Hasher::Sha256(h) => h.update(&data),
            Hasher::Sha512(h) => h.update(&data),
        }
        Ok(())
    }
    /// digest(): the hash as an int8 column; the digest starts over.
    pub(super) fn digest(&mut self) -> Result<Value> {
        let bytes: Vec<u8> = match self {
            Hasher::Sha256(h) => h.finalize_reset().to_vec(),
            Hasher::Sha512(h) => h.finalize_reset().to_vec(),
        };
        let n = bytes.len();
        let column = TypedArray::from_ints(
            NumericClass::Int8,
            n,
            1,
            bytes.into_iter().map(|b| i128::from(b as i8)),
        )?;
        Ok(Value::Container(Array::Typed(column)))
    }
}
