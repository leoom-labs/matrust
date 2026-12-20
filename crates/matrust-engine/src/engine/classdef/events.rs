//! Events, listeners, enumerations and class metadata of user classes:
//! `events`, `addlistener`, `notify`, `enumeration`, `metaclass`.
//!
//! Listeners live in the handle table entry of their source object (they go
//! with it). An enumeration member is a value object of its class built by
//! the constructor with the member's arguments, carrying its member name in a
//! hidden field; two members are equal when class and name match.
use super::handles::is_handle_object;
use super::{ClassInfo, is_object, logical, object_class, text};
use crate::broadcast2::Broadcast2;
use crate::engine::user_functions::Program;
use crate::engine::{Engine, Execution, Value};
use crate::typed_array::NumericClass;
use crate::{Array, CellArray, CharacterRow, LogicalMatrix, Result, StructArray, TypedArray};
use std::cmp::Ordering;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Hidden field holding the member name of an enumeration value.
pub(in crate::engine) const ENUM_FIELD: &str = "MatRustEnumMember";
/// Hidden field holding the underlying integer scalar of an integer-backed
/// enumeration member (`Simulink.IntEnumType` or `int8`..`uint32`).
pub(in crate::engine) const ENUM_VALUE_FIELD: &str = "MatRustEnumValue";

/// True when `a` is a non-empty scalar or array of enumeration objects.
pub fn is_enum_array(a: &Array) -> bool {
    let Array::Struct(s) = a else { return false };
    !s.is_empty() && is_object(a) && s.field_index(ENUM_FIELD).is_some()
}

/// True when `v` is a non-empty scalar or array of enumeration objects.
pub fn is_enum_value(v: &Value) -> bool {
    matches!(v, Value::Container(a) if is_enum_array(a))
}

/// Member name of a scalar enumeration value.
pub(in crate::engine) fn enum_name(a: &Array) -> Option<String> {
    let Array::Struct(s) = a else { return None };
    if s.len() != 1 {
        return None;
    }
    let Array::Character(c) = s.get(s.field_index(ENUM_FIELD)?, 0).ok()?.as_ref() else {
        return None;
    };
    Some(String::from_utf16_lossy(c.units()))
}

/// `(rows, cols, member_names)` for a non-empty enumeration array (including scalar).
pub(super) fn enum_array_names(a: &Array) -> Option<(usize, usize, Vec<String>)> {
    let Array::Struct(s) = a else { return None };
    if s.is_empty() || !is_object(a) {
        return None;
    }
    let field = s.field_index(ENUM_FIELD)?;
    let mut names = Vec::with_capacity(s.len());
    for k in 0..s.len() {
        let Array::Character(c) = s.get(field, k).ok()?.as_ref() else {
            return None;
        };
        names.push(String::from_utf16_lossy(c.units()));
    }
    Some((s.rows(), s.cols(), names))
}

/// `(rows, cols, underlying_class, values)` for an integer-backed enumeration
/// scalar or array.
pub(super) fn enum_int_values(a: &Array) -> Option<(usize, usize, NumericClass, Vec<i128>)> {
    let Array::Struct(s) = a else { return None };
    if s.is_empty() || !is_object(a) {
        return None;
    }
    s.field_index(ENUM_FIELD)?;
    let val_field = s.field_index(ENUM_VALUE_FIELD)?;
    let first = s.get(val_field, 0).ok()?;
    let Array::Typed(t0) = first.as_ref() else {
        return None;
    };
    let nc = t0.class();
    if !nc.is_integer() || t0.len() != 1 {
        return None;
    }
    let mut vals = Vec::with_capacity(s.len());
    for k in 0..s.len() {
        let Array::Typed(t) = s.get(val_field, k).ok()?.as_ref() else {
            return None;
        };
        if t.class() != nc || t.len() != 1 {
            return None;
        }
        vals.push(t.int(0));
    }
    Some((s.rows(), s.cols(), nc, vals))
}

/// Extracts `(class_name, rows, cols, underlying NumericClass, numeric values)`
/// from an integer-backed enumeration scalar or array (`Simulink.IntEnumType`
/// or `int8`..`uint32`). Returns `None` for non-integer enumerations and all
/// other values.
pub fn cls_enum_values(a: &Array) -> Option<(String, usize, usize, NumericClass, Vec<f64>)> {
    let class_name = object_class(a)?;
    let (rows, cols, nc, ints) = enum_int_values(a)?;
    let data = ints.into_iter().map(|v| v as f64).collect();
    Some((class_name, rows, cols, nc, data))
}

struct EnumElements {
    class: String,
    rows: usize,
    cols: usize,
    names: Vec<String>,
    ints: Option<Vec<i128>>,
}

fn enum_elements(a: &Array) -> Option<EnumElements> {
    let class = object_class(a)?;
    let (rows, cols, names) = enum_array_names(a)?;
    let ints = enum_int_values(a).map(|(_, _, _, v)| v);
    Some(EnumElements {
        class,
        rows,
        cols,
        names,
        ints,
    })
}

fn cmp_matches(op: &str, ord: Option<Ordering>) -> bool {
    match op {
        "eq" => ord == Some(Ordering::Equal),
        "ne" => ord != Some(Ordering::Equal),
        "lt" => ord == Some(Ordering::Less),
        "le" => matches!(ord, Some(Ordering::Less | Ordering::Equal)),
        "gt" => ord == Some(Ordering::Greater),
        "ge" => matches!(ord, Some(Ordering::Greater | Ordering::Equal)),
        _ => false,
    }
}

enum NumOperand<'a> {
    Double(usize, usize, &'a [f64]),
    Logical(usize, usize, &'a [u8]),
    Typed(usize, usize, &'a TypedArray),
}

impl<'a> NumOperand<'a> {
    fn from_value(v: &'a Value) -> Option<Self> {
        match v {
            Value::Matrix(m) if !m.is_nd() => Some(Self::Double(m.rows(), m.cols(), m.data())),
            Value::Logical(l) if !l.is_nd() => Some(Self::Logical(l.rows(), l.cols(), l.data())),
            Value::Container(Array::Typed(t)) if !t.is_nd() => {
                Some(Self::Typed(t.rows(), t.cols(), t))
            }
            _ => None,
        }
    }
    fn shape(&self) -> (usize, usize) {
        match *self {
            Self::Double(r, c, _) | Self::Logical(r, c, _) | Self::Typed(r, c, _) => (r, c),
        }
    }
    fn cmp_int(&self, int_val: i128, i: usize) -> Option<Ordering> {
        match *self {
            Self::Double(_, _, data) => super::super::typed_values::int_vs_real(int_val, data[i]),
            Self::Logical(_, _, data) => Some(int_val.cmp(&i128::from(data[i]))),
            Self::Typed(_, _, t) => {
                if t.is_integer() {
                    Some(int_val.cmp(&t.int(i)))
                } else {
                    super::super::typed_values::int_vs_real(int_val, t.real(i))
                }
            }
        }
    }
    fn int_at(&self, i: usize, nc: NumericClass) -> std::result::Result<i128, String> {
        match *self {
            Self::Double(_, _, data) => {
                let x = data[i];
                if !x.is_finite() || x.fract() != 0.0 || x < nc.min() as f64 || x > nc.max() as f64
                {
                    return Err(format!("{x}"));
                }
                Ok(x as i128)
            }
            Self::Logical(_, _, data) => Ok(i128::from(data[i])),
            Self::Typed(_, _, t) => {
                if t.is_integer() {
                    Ok(t.int(i))
                } else {
                    let x = t.real(i);
                    if !x.is_finite()
                        || x.fract() != 0.0
                        || x < nc.min() as f64
                        || x > nc.max() as f64
                    {
                        return Err(format!("{x}"));
                    }
                    Ok(x as i128)
                }
            }
        }
    }
}

enum TextOperand<'a> {
    Scalar(String),
    StrArray(&'a crate::StringArray),
}

impl<'a> TextOperand<'a> {
    fn from_value(v: &'a Value) -> Option<Self> {
        match v {
            Value::Container(Array::Str(s)) => Some(Self::StrArray(s)),
            Value::Container(Array::Character(_)) | Value::Text(_) | Value::QuotedString(_) => {
                text(v).map(Self::Scalar)
            }
            _ => None,
        }
    }
    fn compare(&self, e: &EnumElements, eq: bool, cancel: &AtomicBool) -> Result<Value> {
        match *self {
            Self::Scalar(ref t) => {
                let data: Vec<u8> = e.names.iter().map(|n| u8::from((n == t) == eq)).collect();
                Ok(Value::Logical(LogicalMatrix::from_canonical_vec(
                    e.rows, e.cols, data,
                )?))
            }
            Self::StrArray(s) => {
                let shape = Broadcast2::new((e.rows, e.cols), (s.rows(), s.cols()))?;
                let data = shape.map(cancel, |i, j| {
                    let matched = s.data()[j].as_deref() == Some(e.names[i].as_str());
                    u8::from(matched == eq)
                })?;
                Ok(Value::Logical(LogicalMatrix::from_canonical_vec(
                    shape.rows, shape.cols, data,
                )?))
            }
        }
    }
}

/// Elementwise comparison (`eq`, `ne`, `lt`, `le`, `gt`, `ge`) when at least
/// one operand is an enumeration scalar or array. Returns `Ok(None)` when
/// neither operand is an enumeration or when the comparison is not supported
/// for the operand pair (so the caller raises `Undefined function`).
pub(super) fn enum_compare(
    op: &str,
    left: &Value,
    right: &Value,
    cancel: &AtomicBool,
) -> Result<Option<Value>> {
    let as_enum = |v: &Value| match v {
        Value::Container(a) => enum_elements(a),
        _ => None,
    };
    match (as_enum(left), as_enum(right)) {
        (Some(a), Some(b)) => {
            let shape = Broadcast2::new((a.rows, a.cols), (b.rows, b.cols))?;
            if a.class != b.class {
                return match op {
                    "eq" => Ok(Some(Value::Logical(LogicalMatrix::filled(
                        shape.rows, shape.cols, false, cancel,
                    )?))),
                    "ne" => Ok(Some(Value::Logical(LogicalMatrix::filled(
                        shape.rows, shape.cols, true, cancel,
                    )?))),
                    _ => Ok(None),
                };
            }
            if let (Some(ai), Some(bi)) = (&a.ints, &b.ints) {
                let data = shape.map(cancel, |i, j| {
                    u8::from(cmp_matches(op, Some(ai[i].cmp(&bi[j]))))
                })?;
                return Ok(Some(Value::Logical(LogicalMatrix::from_canonical_vec(
                    shape.rows, shape.cols, data,
                )?)));
            }
            if matches!(op, "eq" | "ne") {
                let eq = op == "eq";
                let data = shape.map(cancel, |i, j| u8::from((a.names[i] == b.names[j]) == eq))?;
                return Ok(Some(Value::Logical(LogicalMatrix::from_canonical_vec(
                    shape.rows, shape.cols, data,
                )?)));
            }
            Ok(None)
        }
        (Some(e), None) => {
            if matches!(op, "eq" | "ne")
                && let Some(t) = TextOperand::from_value(right)
            {
                return t.compare(&e, op == "eq", cancel).map(Some);
            }
            if let (Some(ints), Some(num)) = (&e.ints, NumOperand::from_value(right)) {
                let shape = Broadcast2::new((e.rows, e.cols), num.shape())?;
                let data = shape.map(cancel, |i, j| {
                    u8::from(cmp_matches(op, num.cmp_int(ints[i], j)))
                })?;
                return Ok(Some(Value::Logical(LogicalMatrix::from_canonical_vec(
                    shape.rows, shape.cols, data,
                )?)));
            }
            Ok(None)
        }
        (None, Some(e)) => {
            if matches!(op, "eq" | "ne")
                && let Some(t) = TextOperand::from_value(left)
            {
                return t.compare(&e, op == "eq", cancel).map(Some);
            }
            if let (Some(ints), Some(num)) = (&e.ints, NumOperand::from_value(left)) {
                let shape = Broadcast2::new(num.shape(), (e.rows, e.cols))?;
                let data = shape.map(cancel, |i, j| {
                    let ord = num.cmp_int(ints[j], i).map(Ordering::reverse);
                    u8::from(cmp_matches(op, ord))
                })?;
                return Ok(Some(Value::Logical(LogicalMatrix::from_canonical_vec(
                    shape.rows, shape.cols, data,
                )?)));
            }
            Ok(None)
        }
        (None, None) => Ok(None),
    }
}

/// Validates and extracts the single scalar integer argument of an
/// integer-backed enumeration member.
fn validate_enum_int(
    class_name: &str,
    member: &str,
    nc: NumericClass,
    values: &[Value],
) -> Result<i128> {
    if values.len() != 1 {
        return Err(format!(
            "Enumeration member '{class_name}.{member}' must specify a single {} scalar value.",
            nc.name()
        ));
    }
    let bad = || {
        format!(
            "Enumeration member '{class_name}.{member}' value must be a scalar integer in {} range [{}..={}].",
            nc.name(),
            nc.min(),
            nc.max()
        )
    };
    match &values[0] {
        Value::Matrix(m) if m.len() == 1 => {
            let x = m.data()[0];
            if !x.is_finite() || x.fract() != 0.0 || x < nc.min() as f64 || x > nc.max() as f64 {
                return Err(bad());
            }
            Ok(x as i128)
        }
        Value::Logical(l) if l.len() == 1 => Ok(i128::from(l.data()[0])),
        Value::Container(Array::Typed(t)) if t.len() == 1 => {
            if t.is_integer() {
                let v = t.int(0);
                if v < nc.min() || v > nc.max() {
                    return Err(bad());
                }
                Ok(v)
            } else {
                let x = t.real(0);
                if !x.is_finite() || x.fract() != 0.0 || x < nc.min() as f64 || x > nc.max() as f64
                {
                    return Err(bad());
                }
                Ok(x as i128)
            }
        }
        _ => Err(bad()),
    }
}

/// isequal of an enumeration value/array with another enumeration, with text
/// (for scalar members), or with a numeric array of matching shape and values
/// (for integer-backed enumerations). None when neither side is an enumeration.
pub fn enum_equal(a: &Array, b: &Array) -> Option<bool> {
    let text_of = |x: &Array| match x {
        Array::Character(c) if c.rows() <= 1 => Some(String::from_utf16_lossy(c.units())),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_deref().map(str::to_string),
        _ => None,
    };
    let num_eq = |e: &EnumElements, other: &Array| -> bool {
        let Some(ints) = &e.ints else {
            return false;
        };
        if (e.rows, e.cols) != (other.rows(), other.cols()) || other.is_nd() {
            return false;
        }
        match other {
            Array::Numeric(m) => ints.iter().zip(m.data()).all(|(&i, &x)| {
                super::super::typed_values::int_vs_real(i, x) == Some(Ordering::Equal)
            }),
            Array::Logical(l) => ints.iter().zip(l.data()).all(|(&i, &b)| i == i128::from(b)),
            Array::Typed(t) if t.is_integer() => {
                ints.iter().enumerate().all(|(k, &i)| i == t.int(k))
            }
            Array::Typed(t) => ints.iter().enumerate().all(|(k, &i)| {
                super::super::typed_values::int_vs_real(i, t.real(k)) == Some(Ordering::Equal)
            }),
            _ => false,
        }
    };
    match (enum_elements(a), enum_elements(b)) {
        (Some(x), Some(y)) => {
            if x.class != y.class || (x.rows, x.cols) != (y.rows, y.cols) {
                return Some(false);
            }
            if let (Some(xi), Some(yi)) = (&x.ints, &y.ints) {
                Some(xi == yi)
            } else {
                Some(x.names == y.names)
            }
        }
        (Some(x), None) => {
            if x.names.len() == 1 && text_of(b).is_some_and(|t| t == x.names[0]) {
                return Some(true);
            }
            Some(num_eq(&x, b))
        }
        (None, Some(y)) => {
            if y.names.len() == 1 && text_of(a).is_some_and(|t| t == y.names[0]) {
                return Some(true);
            }
            Some(num_eq(&y, a))
        }
        (None, None) => None,
    }
}

fn char_array(text: &str, engine: &Engine) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(
        text,
        &engine.cancel,
    )?))
}

impl Engine {
    /// `Class.Member` for an enumeration member: None when `member` is not one.
    pub(super) fn cls_enum_member(
        &mut self,
        program: &Arc<Program>,
        member: &str,
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        let class = program.class.clone().expect("class program");
        let Some((name, args)) = class.enumeration.iter().find(|(n, _)| n == member).cloned()
        else {
            return Ok(None);
        };
        if class.is_handle {
            return Err("handle enumeration classes are not supported yet".into());
        }
        let values = self.function_arguments(&args, None, out)?;
        if let Some(nc) = class.underlying_int {
            let int_val = validate_enum_int(&class.name, &name, nc, &values)?;
            let ctor_takes_args = program
                .function(class.constructor)
                .is_some_and(|f| !f.inputs.is_empty());
            let ctor_args = if ctor_takes_args { values } else { Vec::new() };
            let prev_building =
                std::mem::replace(&mut self.functions.classes.building_enum_member, true);
            let invoked = self.cls_invoke(program, class.constructor, ctor_args, 1, None, out);
            self.functions.classes.building_enum_member = prev_building;
            let object = invoked?.remove(0).array(&self.cancel)?;
            let Array::Struct(s) = object else {
                return Err(format!(
                    "The constructor of {} must return the object.",
                    class.name
                ));
            };
            let tagged = s
                .with_field(ENUM_FIELD, char_array(&name, self)?, &self.cancel)?
                .with_field(
                    ENUM_VALUE_FIELD,
                    Array::Typed(TypedArray::scalar_int(nc, int_val)),
                    &self.cancel,
                )?;
            return Ok(Some(Value::Container(Array::Struct(tagged))));
        }
        let object = self
            .cls_invoke(program, class.constructor, values, 1, None, out)?
            .remove(0)
            .array(&self.cancel)?;
        let Array::Struct(s) = object else {
            return Err(format!(
                "The constructor of {} must return the object.",
                class.name
            ));
        };
        let tagged = s.with_field(ENUM_FIELD, char_array(&name, self)?, &self.cancel)?;
        Ok(Some(Value::Container(Array::Struct(tagged))))
    }

    /// `EnumClass(value)` conversion for an integer-backed enumeration class
    /// (`Simulink.IntEnumType` or `int8`..`uint32`): maps an underlying integer
    /// scalar or 2-D array (or member name / existing member) to the matching
    /// enumeration member(s), returning an error naming the class for unknown
    /// or non-integer values.
    pub(in crate::engine) fn cls_enum_from_value(
        &mut self,
        program: &Arc<Program>,
        args: &[Value],
        out: &mut Execution,
    ) -> Result<Value> {
        let class = program.class.clone().expect("class program");
        let nc = class.underlying_int.expect("integer-backed enumeration");
        if class.is_handle {
            return Err("handle enumeration classes are not supported yet".into());
        }
        if args.is_empty() {
            if class
                .methods
                .get("getDefaultValue")
                .is_some_and(|m| m.is_static)
                && let Some(method) = self.cls_method(&class, "getDefaultValue")?
            {
                let (target, index) = self.cls_target(program, method)?;
                return Ok(self
                    .cls_invoke(&target, index, Vec::new(), 1, None, out)?
                    .remove(0));
            }
            let Some((first, _)) = class.enumeration.first() else {
                return Err(format!(
                    "Enumeration class '{}' has no members.",
                    class.name
                ));
            };
            return Ok(self
                .cls_enum_member(program, first, out)?
                .expect("first enumeration member"));
        }
        if args.len() > 1 {
            return Err(format!("{}: too many input arguments.", class.name));
        }
        let arg = &args[0];
        if let Value::Container(a) = arg
            && is_enum_array(a)
            && object_class(a).as_deref() == Some(class.name.as_str())
        {
            return Ok(arg.clone());
        }
        if let Some(member_name) = match arg {
            Value::Container(Array::Str(s)) if s.len() == 1 => {
                s.data()[0].as_deref().map(str::to_string)
            }
            Value::Container(Array::Character(_)) | Value::Text(_) | Value::QuotedString(_) => {
                text(arg)
            }
            _ => None,
        } {
            if let Some(val) = self.cls_enum_member(program, &member_name, out)? {
                return Ok(val);
            }
            return Err(format!(
                "Cannot convert '{member_name}' to enumeration class '{}': no matching enumeration member.",
                class.name
            ));
        }
        let Some(num) = NumOperand::from_value(arg) else {
            return Err(format!(
                "Cannot convert input to enumeration class '{}'.",
                class.name
            ));
        };
        let (rows, cols) = num.shape();
        let total = rows
            .checked_mul(cols)
            .ok_or_else(|| "Struct shape overflow".to_string())?;
        if total == 0 {
            return Err(format!(
                "Cannot convert empty array to enumeration class '{}'.",
                class.name
            ));
        }
        let max_slots = crate::script_containers::MAX_CELL_SLOTS;
        if total > 1 {
            // Every integer-backed enum StructArray has at least 3 internal
            // fields (CLASS_FIELD, ENUM_FIELD, ENUM_VALUE_FIELD).
            const MIN_ENUM_FIELDS: usize = 3;
            if rows > max_slots
                || cols > max_slots
                || total > max_slots
                || total
                    .checked_mul(MIN_ENUM_FIELDS)
                    .is_none_or(|n| n > max_slots)
            {
                return Err(format!(
                    "Cannot convert {rows}x{cols} array to enumeration class '{}': object array exceeds the {max_slots}-slot limit.",
                    class.name
                ));
            }
        }
        let mut table: Vec<(i128, String)> = Vec::with_capacity(class.enumeration.len());
        for (member, member_args) in &class.enumeration {
            let vals = self.function_arguments(member_args, None, out)?;
            let int_val = validate_enum_int(&class.name, member, nc, &vals)?;
            table.push((int_val, member.clone()));
        }
        let mut matched_indices: Vec<usize> = Vec::new();
        matched_indices.try_reserve_exact(total).map_err(|_| {
            format!(
                "Cannot convert {rows}x{cols} array to enumeration class '{}': out of memory.",
                class.name
            )
        })?;
        for k in 0..total {
            self.check_cancel()?;
            let elem_int = num.int_at(k, nc).map_err(|raw| {
                format!(
                    "Cannot convert value {raw} to enumeration class '{}': no matching enumeration member.",
                    class.name
                )
            })?;
            let Some(pos) = table.iter().position(|(v, _)| *v == elem_int) else {
                return Err(format!(
                    "Cannot convert value {elem_int} to enumeration class '{}': no matching enumeration member.",
                    class.name
                ));
            };
            matched_indices.push(pos);
        }
        if total == 1 {
            let member = &table[matched_indices[0]].1;
            return Ok(self
                .cls_enum_member(program, member, out)?
                .expect("matched enumeration member"));
        }
        let mut cached: Vec<Option<StructArray>> = vec![None; table.len()];
        let mut field_names: Option<Vec<String>> = None;
        let mut slots: Vec<Arc<Array>> = Vec::new();
        for pos in matched_indices {
            self.check_cancel()?;
            if cached[pos].is_none() {
                let val = self
                    .cls_enum_member(program, &table[pos].1, out)?
                    .expect("matched enumeration member")
                    .array(&self.cancel)?;
                let Array::Struct(s) = val else {
                    return Err(format!(
                        "The constructor of {} must return the object.",
                        class.name
                    ));
                };
                cached[pos] = Some(s);
            }
            let s = cached[pos].as_ref().expect("cached member");
            if field_names.is_none() {
                let names = s.field_names().to_vec();
                let slot_count = total.checked_mul(names.len()).ok_or_else(|| {
                    format!(
                        "Cannot convert {rows}x{cols} array to enumeration class '{}': object array exceeds the {max_slots}-slot limit.",
                        class.name
                    )
                })?;
                if slot_count > max_slots {
                    return Err(format!(
                        "Cannot convert {rows}x{cols} array to enumeration class '{}': object array ({slot_count} slots) exceeds the {max_slots}-slot limit.",
                        class.name
                    ));
                }
                slots.try_reserve_exact(slot_count).map_err(|_| {
                    format!(
                        "Cannot convert {rows}x{cols} array to enumeration class '{}': out of memory.",
                        class.name
                    )
                })?;
                field_names = Some(names);
            }
            for f in 0..s.field_count() {
                slots.push(s.get(f, 0)?.clone());
            }
        }
        Ok(Value::Container(Array::Struct(StructArray::from_slots(
            rows,
            cols,
            field_names.unwrap_or_default(),
            slots,
            &self.cancel,
        )?)))
    }

    /// Concatenates enumeration members/arrays of the same enumeration class
    /// into an enumeration `StructArray`, preserving every member's name and
    /// underlying numeric value. Returns `Ok(None)` when no element is an
    /// enumeration value; errors if an enumeration is mixed with a different
    /// class or a non-enumeration value.
    pub(in crate::engine) fn cls_concat_enums(&self, rows: &[Vec<Value>]) -> Result<Option<Value>> {
        let mut enum_class: Option<String> = None;
        for row in rows {
            for v in row {
                if let Value::Container(a) = v
                    && is_enum_array(a)
                {
                    let c = object_class(a).expect("enum class");
                    if let Some(ref expected) = enum_class {
                        if *expected != c {
                            return Err(format!(
                                "Cannot concatenate enumeration values of class '{expected}' and '{c}'."
                            ));
                        }
                    } else {
                        enum_class = Some(c);
                    }
                }
            }
        }
        let Some(expected) = enum_class else {
            return Ok(None);
        };
        for row in rows {
            for v in row {
                match v {
                    Value::Matrix(m) if m.is_empty() => continue,
                    Value::Container(a) if is_enum_array(a) => continue,
                    other => {
                        let actual = match other {
                            Value::Container(a) => object_class(a).unwrap_or_else(|| {
                                super::super::lang_more::lng_class(a).into_owned()
                            }),
                            Value::Matrix(_) => "double".into(),
                            Value::Logical(_) => "logical".into(),
                            Value::Complex(_) => "double".into(),
                            Value::Text(_) => "char".into(),
                            Value::QuotedString(_) => "string".into(),
                            Value::Void => "void".into(),
                        };
                        return Err(format!(
                            "Cannot concatenate enumeration values of class '{expected}' with '{actual}'."
                        ));
                    }
                }
            }
        }
        self.cel_concatenate(rows.to_vec()).map(Some)
    }

    /// Calls answered for classes with events or enumerations, and
    /// `metaclass`: the object forms (`first` is the object's class) and the
    /// class-name forms. None leaves the call unchanged.
    pub(super) fn cls_event_call(
        &mut self,
        name: &str,
        args: &[Value],
        requested: usize,
        out: &mut Execution,
    ) -> Result<Option<Vec<Value>>> {
        if !matches!(
            name,
            "addlistener" | "notify" | "events" | "enumeration" | "metaclass"
        ) {
            return Ok(None);
        }
        let Some(first) = args.first() else {
            return Err("Not enough input arguments.".into());
        };
        let object = match first {
            Value::Container(a) if object_class(a).is_some() => Some(a.clone()),
            _ => None,
        };
        let class_name = match &object {
            Some(a) => object_class(a).expect("object"),
            None if matches!(name, "events" | "enumeration") => match text(first) {
                Some(n) => n,
                None => return Ok(None),
            },
            None => return Ok(None),
        };
        let Some(program) = self.cls_lookup_in(&class_name, object.is_none(), out)? else {
            return Err(format!(
                "{name}: '{class_name}' is not a class file in the function folder."
            ));
        };
        let class = program.class.clone().expect("class program");
        let value = match name {
            "events" => {
                if args.len() > 1 {
                    return Err("Too many input arguments.".into());
                }
                if requested == 0 {
                    let mut text = format!("Events for class {class_name}:\n\n");
                    for e in &class.events {
                        text.push_str(&format!("    {e}\n"));
                    }
                    self.emit(out, text)?;
                    Value::Void
                } else {
                    self.cls_names_cell(class.events.clone())?
                }
            }
            "enumeration" => {
                if args.len() > 1 {
                    return Err("Too many input arguments.".into());
                }
                let names: Vec<String> = class.enumeration.iter().map(|(n, _)| n.clone()).collect();
                if requested == 0 {
                    let text = if names.is_empty() {
                        format!("No enumeration members for class {class_name}.\n")
                    } else {
                        let mut text = format!("Enumeration members for class '{class_name}':\n\n");
                        for n in &names {
                            text.push_str(&format!("    {n}\n"));
                        }
                        text
                    };
                    self.emit(out, text)?;
                    return Ok(Some(vec![Value::Void]));
                }
                // Object arrays are not supported yet: the members come as a
                // column cell array.
                let mut members = Vec::new();
                for n in &names {
                    let v = self.cls_enum_member(&program, n, out)?.expect("member");
                    members.push(Arc::new(v.array(&self.cancel)?));
                }
                let rows = members.len();
                let cell = Value::Container(Array::Cell(CellArray::from_shared(
                    rows,
                    1,
                    members,
                    &self.cancel,
                )?));
                let mut outs = vec![cell];
                if requested > 1 {
                    outs.push(self.cls_names_cell(names)?);
                }
                return Ok(Some(outs));
            }
            "metaclass" => {
                if args.len() > 1 {
                    return Err("Too many input arguments.".into());
                }
                self.cls_metaclass(&class)?
            }
            "addlistener" => {
                let object = object.expect("object");
                if args.len() != 3 {
                    return Err(if args.len() < 3 {
                        "Not enough input arguments."
                    } else {
                        "addlistener supports addlistener(obj, EventName, callback) only."
                    }
                    .into());
                }
                if !is_handle_object(&object) {
                    return Err(format!(
                        "addlistener: class '{class_name}' is not a handle class; listeners need classdef {class_name} < handle."
                    ));
                }
                let event = text(&args[1]).ok_or("addlistener: the event name must be text.")?;
                if !class.events.contains(&event) {
                    return Err(format!(
                        "Class '{class_name}' has no event named '{event}'."
                    ));
                }
                let Value::Container(Array::Handle(callback)) = &args[2] else {
                    return Err("addlistener: the callback must be a function handle.".into());
                };
                self.cls_add_listener(&object, &event, callback.clone())?;
                // A plain struct stands for the event.listener object.
                let names = vec![
                    "Source".to_owned(),
                    "EventName".to_owned(),
                    "Callback".to_owned(),
                    "Enabled".to_owned(),
                ];
                let slots = vec![
                    Arc::new(object.clone()),
                    Arc::new(char_array(&event, self)?),
                    Arc::new(Array::Handle(callback.clone())),
                    Arc::new(logical(true).array(&self.cancel)?),
                ];
                Value::Container(Array::Struct(StructArray::from_slots(
                    1,
                    1,
                    names,
                    slots,
                    &self.cancel,
                )?))
            }
            "notify" => {
                let object = object.expect("object");
                if !(2..=3).contains(&args.len()) {
                    return Err(if args.len() < 2 {
                        "Not enough input arguments."
                    } else {
                        "Too many input arguments."
                    }
                    .into());
                }
                if !is_handle_object(&object) {
                    return Err(format!(
                        "notify: class '{class_name}' is not a handle class."
                    ));
                }
                let event = text(&args[1]).ok_or("notify: the event name must be text.")?;
                if !class.events.contains(&event) {
                    return Err(format!(
                        "Class '{class_name}' has no event named '{event}'."
                    ));
                }
                let data = self.cls_event_data(&object, &event, args.get(2))?;
                for callback in self.cls_listeners(&object, &event)? {
                    let result = self.call_handle(
                        &callback,
                        vec![Value::Container(object.clone()), data.clone()],
                        0,
                        None,
                        out,
                    );
                    // As documented: an error in a listener callback becomes a
                    // warning, and the other listeners and the caller go on.
                    if let Err(message) = result {
                        self.check_cancel()?;
                        self.emit(
                            out,
                            format!(
                                "Warning: Error occurred while executing the listener callback for event {event} defined for class {class_name}:\n{message}"
                            ),
                        )?;
                    }
                }
                Value::Void
            }
            _ => unreachable!(),
        };
        Ok(Some(vec![value]))
    }

    /// The event data a listener receives: Source and EventName, plus the
    /// fields of a struct passed to notify.
    fn cls_event_data(&self, source: &Array, event: &str, extra: Option<&Value>) -> Result<Value> {
        let mut s = StructArray::from_slots(
            1,
            1,
            vec!["Source".into(), "EventName".into()],
            vec![Arc::new(source.clone()), Arc::new(char_array(event, self)?)],
            &self.cancel,
        )?;
        match extra {
            None => {}
            Some(Value::Container(Array::Struct(d)))
                if d.len() == 1 && object_class(&Array::Struct(d.clone())).is_none() =>
            {
                for name in d.field_names() {
                    if name == "Source" || name == "EventName" {
                        continue;
                    }
                    let v = d
                        .get(d.field_index(name).expect("field"), 0)?
                        .as_ref()
                        .clone();
                    s = s.with_field(name, v, &self.cancel)?;
                }
            }
            Some(_) => {
                return Err("notify: the event data must be a scalar struct.".into());
            }
        }
        Ok(Value::Container(Array::Struct(s)))
    }

    /// `metaclass(obj)`: a struct standing for the meta.class object.
    fn cls_metaclass(&self, class: &ClassInfo) -> Result<Value> {
        let named = |names: Vec<String>| -> Result<Arc<Array>> {
            let slots = names
                .iter()
                .map(|n| Ok(Arc::new(char_array(n, self)?)))
                .collect::<Result<Vec<_>>>()?;
            let rows = slots.len();
            Ok(Arc::new(Array::Struct(StructArray::from_slots(
                rows,
                1,
                vec!["Name".into()],
                slots,
                &self.cancel,
            )?)))
        };
        let properties = class.properties.iter().map(|p| p.name.clone()).collect();
        let methods = class.methods.keys().cloned().collect();
        let names = vec![
            "Name".to_owned(),
            "Sealed".to_owned(),
            "HandleCompatible".to_owned(),
            "Enumeration".to_owned(),
            "PropertyList".to_owned(),
            "MethodList".to_owned(),
            "EventList".to_owned(),
            "EnumerationMemberList".to_owned(),
            "SuperclassList".to_owned(),
        ];
        let flag =
            |b: bool| -> Result<Arc<Array>> { Ok(Arc::new(logical(b).array(&self.cancel)?)) };
        let slots = vec![
            Arc::new(char_array(&class.name, self)?),
            flag(class.sealed)?,
            flag(class.is_handle)?,
            flag(!class.enumeration.is_empty())?,
            named(properties)?,
            named(methods)?,
            named(class.events.clone())?,
            named(class.enumeration.iter().map(|(n, _)| n.clone()).collect())?,
            named(class.supers.clone())?,
        ];
        Ok(Value::Container(Array::Struct(StructArray::from_slots(
            1,
            1,
            names,
            slots,
            &self.cancel,
        )?)))
    }
}
