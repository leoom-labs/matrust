//! Straight-line range loops that update existing plain scalar fields.
//! Every operand is bound before entry. No callbacks, type changes or
//! allocations in the body can invalidate those bindings.
use super::*;
use crate::syntax::PathStep;

#[derive(Default)]
struct Bindings {
    names: BTreeMap<String, usize>,
    fields: BTreeMap<(String, usize), usize>,
    written: BTreeSet<usize>,
    values: Vec<f64>,
}

impl Bindings {
    fn bind(&mut self, engine: &Engine, root: &str, member: Option<&str>) -> Option<usize> {
        if super::super::lang_more::slot_bound(engine, root)
            || matches!(root, "end" | "images" | "Tiff")
            || Engine::validate_workspace_name(root).is_err()
            || engine.logical_variables.contains_key(root)
            || engine.complex_variables.contains_key(root)
        {
            return None;
        }
        let next = self.values.len();
        let (slot, value) = if let Some(member) = member {
            let (index, v) = scalar_loops::plain_scalar_field(engine, root, member)?;
            (*self.fields.entry((root.into(), index)).or_insert(next), v)
        } else {
            if engine.container_variables.contains_key(root) {
                return None;
            }
            let v = match engine.variables.get(root) {
                Some(m)
                    if m.len() == 1 && !m.is_nd() && !m.is_gpu() && !m.has_coordinate_proof() =>
                {
                    m.data()[0]
                }
                None if next == 0 || self.names.get(root) == Some(&0) => 0., // range variable
                _ => return None,
            };
            (*self.names.entry(root.into()).or_insert(next), v)
        };
        if slot == next {
            self.values.push(value);
        }
        Some(slot)
    }

    fn expr(&mut self, engine: &Engine, e: &Expr, remaining: usize) -> Option<E> {
        let depth = remaining.checked_sub(1)?;
        Some(match e {
            Expr::Number(v) => E::Literal(Scalar::Double(*v)),
            Expr::Name(n) => E::Slot(self.bind(engine, n, None)?),
            Expr::Field(base, member) if depth > 0 => {
                let Expr::Name(root) = base.as_ref() else {
                    return None;
                };
                E::Slot(self.bind(engine, root, Some(member))?)
            }
            Expr::Unary(neg, x) => E::Unary(*neg, Box::new(self.expr(engine, x, depth)?)),
            Expr::Binary(
                op @ (Token::Plus
                | Token::Minus
                | Token::Star
                | Token::DotStar
                | Token::Slash
                | Token::DotSlash),
                x,
                y,
            ) => E::Binary(
                op.clone(),
                Box::new(self.expr(engine, x, depth)?),
                Box::new(self.expr(engine, y, depth)?),
            ),
            _ => return None,
        })
    }
}

pub(super) fn run(
    engine: &mut Engine,
    name: &str,
    values: &IterationValues,
    body: &[Statement],
    byte: &mut usize,
) -> Option<usize> {
    let &IterationValues::Range {
        start,
        step,
        count,
        character: false,
    } = values
    else {
        return None;
    };
    if count < 32
        || body.len() > 32
        || engine.statement_depth >= 128
        || trace_enabled()
        || !body
            .iter()
            .any(|s| matches!(&s.kind, StatementKind::Evaluate(e) if e.path_target.is_some()))
    {
        return None;
    }
    let steps = body.len() + 1;
    engine.admit_steps(count.checked_mul(steps)?).ok()?;
    let depth = 32.min(128usize.checked_sub(engine.evaluation_depth)?);
    let mut bindings = Bindings::default();
    let var = bindings.bind(engine, name, None)?;
    bindings.written.insert(var);
    let mut statements = Vec::with_capacity(body.len());
    for s in body {
        let StatementKind::Evaluate(e) = &s.kind else {
            return None;
        };
        if !e.quiet
            || e.indexed_target.is_some()
            || e.cell_content_target
            || e.list_target.is_some()
            || !matches!(e.expr, Expr::Binary(..) | Expr::Unary(..))
        {
            return None;
        }
        let target = if let Some((root, path)) = &e.path_target {
            let [PathStep::Field(member)] = path.as_slice() else {
                return None;
            };
            bindings.bind(engine, root, Some(member))?
        } else {
            let [Some(n)] = e.targets.as_slice() else {
                return None;
            };
            bindings.bind(engine, n, None)?
        };
        bindings.written.insert(target);
        statements.push((target, bindings.expr(engine, &e.expr, depth)?));
    }
    reserve_check(engine, bindings.names.keys(), 8).ok()?;
    for ((root, index), slot) in &bindings.fields {
        if bindings.written.contains(slot) {
            let Array::Struct(s) = engine.container_variables.get_mut(root)? else {
                return None;
            };
            if !s.owns_scalar_storage(*index) {
                return None;
            }
        }
    }
    let mut pool = Pool {
        slots: bindings.values.len(),
        consts: vec![],
        index: BTreeMap::new(),
    };
    let mut ops = vec![];
    let mut last_nodes = 0;
    for (target, expr) in statements {
        let p = Flat::value(&mut pool, &expr)?;
        if engine
            .limits
            .evaluation_units
            .is_some_and(|limit| p.nodes > limit)
        {
            return None;
        }
        last_nodes = p.nodes;
        Body::append(&mut ops, &p, Flat::slot(target)?, &[0; BODY_VIEWS])?;
    }
    let mut regs = vec![0.; TEMPS];
    regs.extend(bindings.values);
    regs.extend(pool.consts);
    // Only unconditional double arithmetic was admitted. The two flags can
    // interrupt this body only at an iteration boundary.
    let (done, failed) = run_body(
        &ops,
        &mut regs,
        &[],
        (TEMPS + var, start, step),
        (0, count),
        [&engine.cancel, &engine.debug.bp_ops_pending],
    );
    debug_assert!(failed.is_none());
    if done == 0 {
        return None;
    }
    for ((root, index), slot) in bindings.fields {
        if bindings.written.contains(&slot) {
            let Some(Array::Struct(s)) = engine.container_variables.get_mut(&root) else {
                unreachable!()
            };
            assert!(s.write_unique_scalar(index, regs[TEMPS + slot]));
        }
    }
    for (n, slot) in bindings.names {
        if bindings.written.contains(&slot) {
            engine
                .variables
                .insert(n, Matrix::scalar(regs[TEMPS + slot]));
        }
    }
    #[cfg(test)]
    BODY_ITERATIONS.set(BODY_ITERATIONS.get() + done);
    engine.control_steps = engine.control_steps.saturating_add(done * steps);
    *byte = body.last().unwrap().span.start;
    engine.lg3_step(*byte);
    engine.lng_statement_start();
    engine.evaluated_elements = last_nodes;
    engine.slot_loop_runs = engine.slot_loop_runs.saturating_add(1);
    engine.slot_loop_last_reject = None;
    Some(done)
}
