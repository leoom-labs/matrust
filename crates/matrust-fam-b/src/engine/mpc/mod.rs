//! MPC numerical support, independent of the optional desktop front end.
//! QPs follow the public mpcActiveSetSolver contract: A*x <= b.
mod display;
pub mod estimator;
mod r#move;
pub(super) mod object;
pub mod prediction;
pub(crate) mod qp;
mod review;
mod sim;
pub(in crate::engine) mod state;

use super::{Engine, Execution, Value};
use crate::typed_array::{NumericClass, TypedArray};
use crate::{Array, CharacterRow, LogicalMatrix, Matrix, Result, StructArray};
pub(super) use display::body;
pub(super) use object::{
    MpcObject, assign, equal, get_method, property, property_names, set_method,
};
use qp::{QpOptions, solve, workspace_bytes};
use std::sync::Arc;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "mpcActiveSetSolver"
            | "mpcActiveSetOptions"
            | "mpc"
            | "getEstimator"
            | "setEstimator"
            | "getindist"
            | "setindist"
            | "getoutdist"
            | "setoutdist"
            | "review"
            | "mpcmove"
            | "mpcmoveopt"
            | "mpcsimopt"
            | "mpcstate"
            | "setmpcsignals"
    )
}
fn text(e: &Engine, v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) => c.to_utf8(&e.cancel).ok(),
        _ => None,
    }
}
fn numeric(v: &Value, single: bool, name: &str) -> Result<Matrix> {
    match v {
        Value::Matrix(m) if !single && !m.is_nd() => Ok(m.clone()),
        Value::Container(Array::Typed(t))
            if single && t.class() == NumericClass::Single && t.ndims() <= 2 =>
        {
            if t.len() > qp::MAX_M * qp::MAX_N {
                return Err("mpcActiveSetSolver: input exceeds dimension limits".into());
            }
            t.to_matrix()
        }
        _ => Err(format!(
            "mpcActiveSetSolver: {name} must be a real {} matrix",
            if single { "single" } else { "double" }
        )),
    }
}
fn real_scalar(v: &Value) -> Option<f64> {
    match v {
        Value::Matrix(m) if m.len() == 1 => Some(m.data()[0]),
        Value::Container(Array::Typed(t)) if t.len() == 1 && t.class() == NumericClass::Single => {
            Some(t.real(0))
        }
        _ => None,
    }
}
fn logical(v: &Value, name: &str) -> Result<bool> {
    match v {
        Value::Logical(m) if m.len() == 1 => Ok(m.data()[0] != 0),
        _ => Err(format!(
            "mpcActiveSetSolver: {name} must be a logical scalar"
        )),
    }
}
fn array(m: Matrix, single: bool) -> Result<Array> {
    if single {
        Ok(Array::Typed(TypedArray::from_matrix(
            NumericClass::Single,
            &m,
        )?))
    } else {
        Ok(Array::Numeric(m))
    }
}
fn structure(e: &Engine, fields: Vec<(&str, Array)>) -> Result<Value> {
    let (names, slots) = fields
        .into_iter()
        .map(|(k, v)| (k.to_string(), Arc::new(v)))
        .unzip();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}
fn options_value(e: &Engine, single: bool) -> Result<Value> {
    structure(
        e,
        vec![
            (
                "DataType",
                Array::Character(CharacterRow::from_units(
                    if single { "single" } else { "double" }
                        .encode_utf16()
                        .collect(),
                    &e.cancel,
                )?),
            ),
            ("MaxIterations", array(Matrix::scalar(200.), single)?),
            ("ConstraintTolerance", array(Matrix::scalar(1e-6), single)?),
            (
                "UseHessianAsInput",
                Array::Logical(LogicalMatrix::scalar(true)),
            ),
            (
                "IntegrityChecks",
                Array::Logical(LogicalMatrix::scalar(true)),
            ),
        ],
    )
}
fn options<'a>(e: &'a Engine, v: &Value) -> Result<(QpOptions<'a>, bool)> {
    let Value::Container(Array::Struct(s)) = v else {
        return Err(
            "mpcActiveSetSolver: options must be a scalar structure from mpcActiveSetOptions"
                .into(),
        );
    };
    if s.len() != 1 {
        return Err("mpcActiveSetSolver: options must be a scalar structure".into());
    }
    let mut opts = QpOptions {
        cancel: Some(&e.cancel),
        ..QpOptions::default()
    };
    let mut single = false;
    for (i, name) in s.field_names().iter().enumerate() {
        let v = Value::from(s.get(i, 0)?.as_ref().clone());
        match name.as_str() {
            "DataType" => {
                single = match text(e, &v).as_deref() {
                    Some("single") => true,
                    Some("double") => false,
                    _ => {
                        return Err(
                            "mpcActiveSetSolver: DataType must be 'double' or 'single'".into()
                        );
                    }
                }
            }
            "MaxIterations" => {
                let x = real_scalar(&v)
                    .filter(|x| x.is_finite() && *x >= 1. && *x <= 1_000_000. && x.fract() == 0.)
                    .ok_or(
                        "mpcActiveSetSolver: MaxIterations must be an integer from 1 to 1000000",
                    )?;
                opts.max_iterations = x as usize;
            }
            "ConstraintTolerance" => {
                opts.constraint_tolerance = real_scalar(&v)
                    .filter(|x| x.is_finite() && *x > 0.)
                    .ok_or("mpcActiveSetSolver: ConstraintTolerance must be finite and positive")?
            }
            "UseHessianAsInput" => opts.use_hessian_as_input = logical(&v, name)?,
            "IntegrityChecks" => opts.integrity_checks = logical(&v, name)?,
            _ => return Err(format!("mpcActiveSetSolver: unsupported option '{name}'")),
        }
    }
    Ok((opts, single))
}
fn constraint_matrix(m: &Matrix, n: usize, name: &str) -> Result<Matrix> {
    if m.is_empty() && (m.rows(), m.cols()) == (0, 0) {
        return Matrix::filled(0, n, 0.);
    }
    if m.cols() != n {
        return Err(format!("mpcActiveSetSolver: {name} must have n columns"));
    }
    Ok(m.clone())
}
fn column(m: &Matrix, n: usize, name: &str) -> Result<()> {
    if m.len() != n || (m.cols() != 1 && !(n == 0 && (m.rows(), m.cols()) == (0, 0))) {
        return Err(format!(
            "mpcActiveSetSolver: {name} must be a column vector of length {n}"
        ));
    }
    Ok(())
}
pub fn is_mpc(e: &Engine, v: &Value) -> bool {
    mpc_value(e, v).is_some()
}
pub fn outputs(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if name == "review" {
        return review::outputs(e, args, count, out);
    }
    if name == "mpcsimopt" {
        return sim::options(e, args, count);
    }
    if name == "sim" {
        return sim::outputs(e, args, count, out);
    }
    if name == "mpcmove" {
        return r#move::outputs(e, args, count, out);
    }
    if name == "mpcmoveopt" {
        return r#move::options(e, args, count);
    }
    if name == "setmpcsignals" {
        return object::set_signals(e, args, count, out);
    }
    if name == "mpc" {
        return object::construct(e, args, count, out);
    }
    if !matches!(name, "mpcActiveSetOptions" | "mpcActiveSetSolver") {
        return estimator::outputs(e, name, args, count, out);
    }
    if name == "mpcActiveSetOptions" {
        if args.len() > 1 || count > 1 {
            return Err("mpcActiveSetOptions expects zero or one input and one output".into());
        }
        let single = match args.first().map(|v| text(e, v)) {
            None => false,
            Some(Some(t)) if t == "double" => false,
            Some(Some(t)) if t == "single" => true,
            _ => return Err("mpcActiveSetOptions: type must be 'double' or 'single'".into()),
        };
        return Ok(vec![options_value(e, single)?]);
    }
    if args.len() != 8 || count > 4 {
        return Err("mpcActiveSetSolver expects eight inputs and at most four outputs".into());
    }
    let (opts, single) = options(e, &args[7])?;
    let h = numeric(&args[0], single, "H/Linv")?;
    let f = numeric(&args[1], single, "f")?;
    let a = constraint_matrix(&numeric(&args[2], single, "A")?, f.len(), "A")?;
    let b = numeric(&args[3], single, "b")?;
    let eq = constraint_matrix(&numeric(&args[4], single, "Aeq")?, f.len(), "Aeq")?;
    let beq = numeric(&args[5], single, "beq")?;
    column(&f, f.len(), "f")?;
    column(&b, a.rows(), "b")?;
    column(&beq, eq.rows(), "beq")?;
    let Value::Logical(warm) = &args[6] else {
        return Err("mpcActiveSetSolver: iA0 must be a logical vector".into());
    };
    if warm.ndims() > 2
        || warm.len() != a.rows()
        || (warm.rows() != 1 && warm.cols() != 1 && !warm.is_empty())
    {
        return Err("mpcActiveSetSolver: iA0 must be a logical vector of length m".into());
    }
    let bytes = workspace_bytes(f.len(), a.rows(), eq.rows())?;
    if bytes > e.limits.memory_bytes {
        return Err("mpcActiveSetSolver: workspace exceeds memory limit".into());
    }
    let warm: Vec<bool> = warm.data().iter().map(|&b| b != 0).collect();
    let result = solve(&h, f.data(), &a, b.data(), &eq, beq.data(), &warm, &opts)?;
    let flag = result.exitflag();
    let mut values = vec![Value::from(array(
        Matrix::from_column_vec(result.x.len(), 1, result.x)?,
        single,
    )?)];
    if count > 1 {
        values.push(Value::Matrix(Matrix::scalar(flag)));
    }
    if count > 2 {
        values.push(Value::Logical(LogicalMatrix::from_column_vec(
            result.active.len(),
            1,
            result.active.into_iter().map(u8::from).collect(),
            &e.cancel,
        )?));
    }
    if count > 3 {
        values.push(structure(
            e,
            vec![
                (
                    "ineqlin",
                    array(
                        Matrix::from_column_vec(
                            result.lambda.ineqlin.len(),
                            1,
                            result.lambda.ineqlin,
                        )?,
                        single,
                    )?,
                ),
                (
                    "eqlin",
                    array(
                        Matrix::from_column_vec(result.lambda.eqlin.len(), 1, result.lambda.eqlin)?,
                        single,
                    )?,
                ),
            ],
        )?);
    }
    Ok(values)
}

/// Object state (`ObjState::Ext`): the mpc controller on the object table.
impl crate::engine::objects::SharedObjectState for MpcObject {
    fn class_name(&self) -> &'static str {
        "mpc"
    }
    fn bytes(&self) -> usize {
        MpcObject::bytes(self)
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        pending.push(&self.plant_array);
        pending.push(&self.disturbance);
        pending.push(&self.noise);
        pending.push(&self.output_disturbance);
        pending.push(&self.notes);
        pending.push(&self.user_data);
    }
    fn property(&self, e: &Engine, name: &str) -> Result<Value> {
        property(e, self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
    fn method(&self) -> Option<super::objects::ObjExtMethod> {
        Some(mpc_method)
    }
    fn equal_before_identity(&self) -> bool {
        true
    }
    fn equal_engine(&self) -> Option<super::objects::ObjExtEqual> {
        Some(mpc_equal)
    }
    fn value_assign(&self) -> Option<super::objects::ObjExtValueAssign> {
        Some(mpc_value_assign)
    }
    fn has_value_set(&self) -> bool {
        true
    }
    fn body(&self, _e: &Engine) -> String {
        body(self)
    }
}

pub(in crate::engine) fn mpc_new(e: &mut Engine, m: MpcObject) -> Result<Value> {
    super::objects::obj_new_ext(e, Box::new(Arc::new(m)))
}
pub(in crate::engine) fn mpc_value(e: &Engine, v: &Value) -> Option<Arc<MpcObject>> {
    super::objects::obj_ext_live::<Arc<MpcObject>>(e, v).cloned()
}
pub fn stmt_estimator_setter(
    e: &mut Engine,
    name: &str,
    values: &[Value],
    out: &mut Execution,
) -> Result<Option<Array>> {
    let Some(m) = values.first().and_then(|v| mpc_value(e, v)) else {
        return Ok(None);
    };
    let updated = estimator::setter(e, &m, name, &values[1..], out)?.array(&e.cancel)?;
    Ok(Some(updated))
}
/// Build the augmented controller model for host-side inspection.
pub fn mpc_prediction_model(e: &mut Engine, var: &str) -> Result<prediction::MpcPredictionModel> {
    let (id, deleted) = super::objects::obj_ext_var::<Arc<MpcObject>>(e, var)
        .ok_or("mpc: variable is not a controller")?;
    if deleted {
        return Err("mpc: variable is not a controller".into());
    }
    let m = super::objects::obj_ext_any::<Arc<MpcObject>>(e, id)
        .cloned()
        .ok_or("mpc: variable is not a controller")?;
    prediction::build(e, &m, &mut Execution::default())
}
pub fn mpc_prediction_ss(e: &Engine, var: &str) -> Option<(Matrix, Matrix, Matrix, Matrix, f64)> {
    let (id, _) = super::objects::obj_ext_var::<Arc<MpcObject>>(e, var)?;
    let m = super::objects::obj_ext_any::<Arc<MpcObject>>(e, id)?;
    Some((m.ad.clone(), m.bd.clone(), m.cd.clone(), m.dd.clone(), m.ts))
}
pub(in crate::engine) use state::{mpc_state_new, mpc_state_update, mpc_state_value};

fn mpc_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(m) = super::objects::obj_ext_any::<Arc<MpcObject>>(e, id).cloned() else {
        return Ok(None);
    };
    match name {
        "isa" => {
            let [kind] = rest else {
                return Err(if rest.is_empty() {
                    super::objects::FEW
                } else {
                    super::objects::MANY
                }
                .into());
            };
            let kind = kind.clone().array(&e.cancel)?;
            let kind = super::objects::obj_text(&kind).unwrap_or_default();
            Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(
                kind == "mpc",
            )))))
        }
        "get" => get_method(e, &m, rest).map(|v| Some(Some(v))),
        "set" => set_method(e, &m, rest, out).map(|v| Some(Some(v))),
        "properties" | "fieldnames" => {
            let names = property_names();
            Ok(Some(Some(e.obj_names(&names)?.into())))
        }
        _ => Ok(None),
    }
}

fn mpc_equal(e: &mut Engine, id: u64, other: u64) -> Result<Option<bool>> {
    let (Some(a), Some(b)) = (
        super::objects::obj_ext_any::<Arc<MpcObject>>(e, id).cloned(),
        super::objects::obj_ext_any::<Arc<MpcObject>>(e, other).cloned(),
    ) else {
        return Ok(None);
    };
    equal(&a, &b, |a, b| e.equal_arrays(a, b)).map(Some)
}

fn mpc_value_assign(
    e: &mut Engine,
    id: u64,
    steps: &[crate::syntax::PathStep],
    rhs: super::objects::ObjRhs<'_>,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(m) = super::objects::obj_ext_any::<Arc<MpcObject>>(e, id).cloned() else {
        return Ok(None);
    };
    let value = match rhs {
        super::objects::ObjRhs::Expr(expr) => {
            let value = e.eval(expr, None, out)?;
            if matches!(value, Value::Void) {
                return Err("This command does not return a value".into());
            }
            value.array(&e.cancel)?
        }
        super::objects::ObjRhs::Array(value) => value.clone(),
    };
    let changed = assign(e, &m, steps, value, out)?;
    mpc_new(e, changed).map(Some)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `mpc` of
/// `family_registry::OUTPUTS_RUN_13`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{mpc, profiler, string_class};
    let count = targets.len();
    let super::Expr::Call(name, args) = expression else {
        return Ok(None);
    };
    if mpc::handles(name) {
        let values = string_class::arguments(engine, name, args, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            mpc::outputs(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        engine.check_cancel()?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
