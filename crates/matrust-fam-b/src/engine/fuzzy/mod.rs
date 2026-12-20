//! Type-1 fuzzy core built from public MathWorks documentation and published
//! membership/spline and polygon integration formulae. No MATLAB sources.
//! Reference generator: tool/refs/fuzzy/core.py (NumPy/scikit-fuzzy).
//! All objects have value semantics. Records and numeric payloads are shared;
//! edits allocate a new record along the affected property path only.
pub(super) mod defuzz;
mod display;
mod eval;
mod eval_options;
mod file;
pub(super) mod fis;
pub mod mf;
mod plots;
pub(super) mod properties;
pub(super) mod rules;
use super::{Engine, Execution, Value};
use crate::{Array, CharacterRow, Matrix, Result};
use std::{collections::BTreeMap, sync::Arc};

pub(super) const NAMES: &[&str] = &[
    "trimf",
    "trapmf",
    "gaussmf",
    "gauss2mf",
    "gbellmf",
    "sigmf",
    "dsigmf",
    "psigmf",
    "zmf",
    "smf",
    "pimf",
    "linsmf",
    "linzmf",
    "evalmf",
    "defuzz",
    "mamfis",
    "sugfis",
    "fisvar",
    "fismf",
    "fisrule",
    "addInput",
    "addOutput",
    "addMF",
    "removeInput",
    "removeOutput",
    "removeMF",
    "addRule",
    "showrule",
    "evalfis",
    "evalfisOptions",
    "readfis",
    "writefis",
    "gensurf",
    "gensurfOptions",
    "plotmf",
    "plotfis",
];
pub fn handles(n: &str) -> bool {
    NAMES.contains(&n)
}
pub fn bare(n: &str) -> bool {
    matches!(
        n,
        "mamfis" | "sugfis" | "fisvar" | "fismf" | "fisrule" | "evalfisOptions" | "gensurfOptions"
    )
}
pub(super) const MAX_ITEMS: usize = 65536;
pub(super) const MAX_VARS: usize = 64;
pub(super) const MAX_MFS: usize = 256;
pub(crate) type Record = BTreeMap<String, Array>;
#[derive(Clone)]
pub struct Object {
    pub class: &'static str,
    pub rows: usize,
    pub cols: usize,
    pub items: Arc<Vec<Arc<Record>>>,
}
impl Object {
    pub fn scalar(class: &'static str, props: Record) -> Self {
        Self {
            class,
            rows: 1,
            cols: 1,
            items: Arc::new(vec![Arc::new(props)]),
        }
    }
    pub fn vector(class: &'static str, items: Vec<Arc<Record>>) -> Self {
        let n = items.len();
        Self {
            class,
            rows: usize::from(n > 0),
            cols: n,
            items: Arc::new(items),
        }
    }
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn record(&self) -> Result<&Record> {
        if self.len() != 1 {
            return Err(format!(
                "{}: property access requires a scalar object",
                self.class
            ));
        }
        Ok(&self.items[0])
    }
    pub fn bytes(&self) -> usize {
        128 + self
            .items
            .iter()
            .map(|p| 64 + p.iter().map(|(k, v)| k.len() + v.bytes()).sum::<usize>())
            .sum::<usize>()
    }
    pub fn children(&self) -> impl Iterator<Item = &Array> {
        self.items.iter().flat_map(|p| p.values())
    }
    pub fn body(&self, e: &Engine) -> String {
        display::body(e, self)
    }
}
pub(super) fn object(e: &Engine, v: &Value) -> Result<Arc<Object>> {
    fis_value(e, v).ok_or_else(|| "Expected a fuzzy object".into())
}
pub(super) fn array_object(e: &Engine, a: &Array, class: &str) -> Result<Arc<Object>> {
    let o = object(e, &Value::from(a.clone()))?;
    if o.class != class {
        return Err(format!("Expected {class} objects"));
    }
    Ok(o)
}
pub(super) fn new(e: &mut Engine, o: Object) -> Result<Value> {
    if o.len() > MAX_ITEMS || o.bytes() > e.limits.memory_bytes {
        return Err("fuzzy: object size limit exceeded".into());
    }
    e.charge(o.len().max(1))?;
    fis_new(e, o)
}
pub(super) fn new_array(e: &mut Engine, o: Object) -> Result<Array> {
    new(e, o)?.array(&e.cancel)
}
pub(super) fn num(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}
pub(super) fn numbers(x: Vec<f64>) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(1, x.len(), x)?))
}
pub(super) fn text(s: &str, e: &Engine) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(s, &e.cancel)?))
}
pub(super) fn string(a: &Array) -> Result<String> {
    super::table_fns::text_scalar(&Value::from(a.clone()))
        .ok_or_else(|| "Expected scalar text".into())
}
pub(super) fn vtext(e: &Engine, v: &Value) -> Result<String> {
    string(&v.clone().array(&e.cancel)?)
}
pub(super) fn matrix(e: &Engine, v: &Value) -> Result<Matrix> {
    match v.clone().array(&e.cancel)? {
        Array::Numeric(m) => Ok(m),
        _ => Err("fuzzy: expected a real numeric array".into()),
    }
}
pub(super) fn vecnum(a: &Array) -> Result<Vec<f64>> {
    match a {
        Array::Numeric(m) if m.rows() <= 1 || m.cols() <= 1 => Ok(m.data().to_vec()),
        _ => Err("Expected a real numeric vector".into()),
    }
}
pub(super) fn scalar(a: &Array) -> Result<f64> {
    match a {
        Array::Numeric(m) => m.as_scalar(),
        Array::Logical(m) if m.len() == 1 => Ok(m.data()[0] as f64),
        _ => Err("Expected a real scalar".into()),
    }
}
pub(super) fn count(a: &Array, max: usize, positive: bool) -> Result<usize> {
    let n = scalar(a)?;
    if !n.is_finite() || n.fract() != 0. || n < if positive { 1. } else { 0. } || n > max as f64 {
        return Err(format!(
            "fuzzy: expected integer in {}..{max}",
            usize::from(positive)
        ));
    }
    Ok(n as usize)
}
pub(super) fn options(e: &Engine, args: &[Value], allowed: &[&str]) -> Result<Record> {
    if !args.len().is_multiple_of(2) {
        return Err("Expected Name,Value pairs".into());
    }
    let mut p = Record::new();
    for pair in args.as_chunks::<2>().0 {
        let key = vtext(e, &pair[0])?;
        let canonical = allowed
            .iter()
            .find(|k| k.eq_ignore_ascii_case(&key))
            .ok_or_else(|| format!("Unrecognized parameter name '{key}'"))?;
        if p.insert((*canonical).into(), pair[1].clone().array(&e.cancel)?)
            .is_some()
        {
            return Err(format!("Duplicate parameter '{key}'"));
        }
    }
    Ok(p)
}
pub fn call(
    e: &mut Engine,
    n: &str,
    a: &[Value],
    nout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let multi = match n {
        "evalfis" => Some(eval::call(e, a, nout, out)?),
        "plotmf" => Some(plots::plotmf(e, a, nout, out)?),
        "gensurf" => Some(plots::gensurf(e, a, nout, out)?),
        "plotfis" => Some(plots::plotfis(e, a, nout, out)?),
        _ => None,
    };
    if let Some(v) = multi {
        e.charge_function_outputs(&v)?;
        return Ok(v);
    }
    if nout > 1 {
        return Err(format!("{n}: too many output arguments"));
    }
    let v = if mf::NAMES.contains(&n) {
        if a.len() != 2 {
            return Err(format!("{n}: expected x and parameters"));
        }
        mf::evaluate(e, n, &a[0], &a[1].clone().array(&e.cancel)?)?
    } else {
        match n {
            "evalfisOptions" => eval_options::constructor(e, "evalfisOptions", a)?,
            "gensurfOptions" => eval_options::constructor(e, "gensurfOptions", a)?,
            "readfis" => file::read(e, a)?,
            "writefis" => file::write(e, a)?,
            "defuzz" => defuzz::call(e, a, out)?,
            "evalmf" => mf::evalmf(e, a, out)?,
            "mamfis" | "sugfis" => fis::constructor(e, n, a)?,
            "fismf" => mf::constructor(e, a)?,
            "fisvar" => fis::variable_constructor(e, a)?,
            "fisrule" => rules::constructor(e, a)?,
            "addInput" | "addOutput" | "addMF" | "removeInput" | "removeOutput" | "removeMF" => {
                fis::edit(e, n, a)?
            }
            "addRule" => rules::add(e, a)?,
            "showrule" => rules::show(e, a)?,
            _ => return Err(format!("{n}: not supported yet")),
        }
    };
    e.charge_function_outputs(std::slice::from_ref(&v))?;
    Ok(vec![v])
}
/// Compare records directly through the engine's ordinary recursive value
/// comparator. No temporary container scales with the rule count: ordinary
/// structs/cells have a 65536-total-slot limit even when nested.
pub fn equal(
    a: &Object,
    b: &Object,
    mut compare: impl FnMut(&Array, &Array) -> Result<bool>,
) -> Result<bool> {
    if a.class != b.class || a.rows != b.rows || a.cols != b.cols || a.len() != b.len() {
        return Ok(false);
    }
    for (a, b) in a.items.iter().zip(b.items.iter()) {
        if a.len() != b.len() {
            return Ok(false);
        }
        for ((ka, va), (kb, vb)) in a.iter().zip(b.iter()) {
            if ka != kb {
                return Ok(false);
            }
            // FIS text properties represent names, regardless of whether the
            // caller supplied a character vector or a scalar string.
            if let (Ok(a), Ok(b)) = (string(va), string(vb)) {
                if a != b {
                    return Ok(false);
                }
            } else if !compare(va, vb)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Object state (`ObjState::Ext`): this family's handle on the object table.
impl crate::engine::objects::SharedObjectState for Object {
    fn class_name(&self) -> &'static str {
        self.class
    }
    fn bytes(&self) -> usize {
        Object::bytes(self)
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        pending.extend(Object::children(self))
    }
    fn numel(&self) -> f64 {
        Object::len(self) as f64
    }
    fn dims(&self) -> Option<(usize, usize)> {
        Some((self.rows, self.cols))
    }
    fn equal_before_identity(&self) -> bool {
        true
    }
    fn equal_engine(&self) -> Option<crate::engine::objects::ObjExtEqual> {
        Some(fis_equal)
    }
    fn property(
        &self,
        _e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        properties::property(self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(fis_method)
    }
    fn subsref(&self) -> Option<crate::engine::objects::ObjExtSubsref> {
        Some(fis_subsref)
    }
    fn allows_concat(&self) -> bool {
        true
    }
    fn value_assign(&self) -> Option<crate::engine::objects::ObjExtValueAssign> {
        Some(fis_value_assign)
    }
    fn value_assign_indexed(&self) -> bool {
        true
    }
    fn body(&self, e: &crate::engine::Engine) -> String {
        Object::body(self, e)
    }
}

fn fis_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(o) = crate::engine::objects::obj_ext_any::<Arc<Object>>(e, id).cloned() else {
        return Ok(None);
    };
    properties::method(e, &o, name, rest, out).map(|v| v.map(Some))
}

fn fis_equal(e: &mut Engine, id: u64, other: u64) -> Result<Option<bool>> {
    let (Some(a), Some(b)) = (
        crate::engine::objects::obj_ext_any::<Arc<Object>>(e, id).cloned(),
        crate::engine::objects::obj_ext_any::<Arc<Object>>(e, other).cloned(),
    ) else {
        return Ok(None);
    };
    equal(&a, &b, |a, b| e.equal_arrays(a, b)).map(Some)
}

fn fis_subsref(
    e: &mut Engine,
    id: u64,
    args: &[crate::syntax::Expr],
    out: &mut Execution,
) -> Result<Value> {
    let o = crate::engine::objects::obj_ext_any::<Arc<Object>>(e, id)
        .cloned()
        .ok_or(crate::engine::objects::PARSER_DELETED)?;
    properties::index(e, &o, args, out)
}

fn fis_value_assign(
    e: &mut Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: crate::engine::objects::ObjRhs<'_>,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(o) = crate::engine::objects::obj_ext_any::<Arc<Object>>(e, id).cloned() else {
        return Ok(None);
    };
    let value = match rhs {
        crate::engine::objects::ObjRhs::Expr(expr) => e.eval(expr, None, out)?.array(&e.cancel)?,
        crate::engine::objects::ObjRhs::Array(value) => value.clone(),
    };
    let changed = properties::assign(e, &o, steps, value, out)?;
    Ok(Some(Value::from(new_array(e, changed)?)))
}

pub(super) fn fis_value(e: &Engine, v: &Value) -> Option<Arc<Object>> {
    crate::engine::objects::obj_ext::<Arc<Object>>(e, v).cloned()
}
pub fn fis_comparison(e: &Engine, a: &Array, b: &Array) -> Option<(Arc<Object>, Arc<Object>)> {
    Some((
        fis_value(e, &Value::from(a.clone()))?,
        fis_value(e, &Value::from(b.clone()))?,
    ))
}
pub(super) fn fis_new(e: &mut Engine, o: Object) -> Result<Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(Arc::new(o)))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `fuzzy` of
/// `family_registry::OUTPUTS_RUN_4`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, fuzzy, profiler, string_class};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && fuzzy::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = string_class::arguments(engine, name, args, out)?;
        return profiler::dispatch(engine, name, |engine| {
            fuzzy::call(engine, name, &values, count, out)
        })
        .map(Some);
    }
    Ok(None)
}

/// `finish_matrix_literal` predicate for FIS objects.
pub fn concat_matches(engine: &Engine, values: &[Vec<Value>]) -> bool {
    values
        .iter()
        .flatten()
        .any(|v| fis_value(engine, v).is_some())
}

/// `finish_matrix_literal` concatenation hook for FIS objects.
pub fn concat_call(
    engine: &mut Engine,
    values: Vec<Vec<Value>>,
    _out: &mut Execution,
) -> Result<Value> {
    properties::concatenate(engine, values)
}

/// `graphics_call_with_line_defaults` object query pre-hook for FIS objects.
pub fn object_call_hook(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if name == "isprop"
        && let Some(o) = args.first().and_then(|v| fis_value(engine, v))
        && engine.resolve_function(name)?.is_none()
    {
        return properties::method(engine, &o, name, &args[1..], out)?
            .ok_or_else(|| "fuzzy: unsupported property query".into())
            .map(Some);
    }
    Ok(None)
}
