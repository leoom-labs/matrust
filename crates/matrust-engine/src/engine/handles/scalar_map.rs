//! Evaluate a pure arithmetic anonymous function in small column-major blocks.
//! Loads are bound once to parameters or captured scalar snapshots. Each
//! instruction operates on a block, with no scalar matrices or call frames.
use super::{Array, Engine, Expr, FunctionHandle, MAX_EVALUATION_DEPTH, Result};
use crate::syntax::Token;
use std::borrow::Cow;

const BLOCK: usize = 128;
const MAX_NODES: usize = 128;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy)]
enum Op {
    Load(usize),
    Fill(f64),
    Unary(bool),
    Binary(fn(&mut [f64], &[f64])),
    BinaryInput(usize, fn(&mut [f64], &[f64])),
}

// One instruction per evaluated node, in postorder. Return the maximum
// number of live blocks. Restrict operations to the infallible double subset
// of scalar_loops::binary, with the same operand order, including division.
fn compile(
    expr: &Expr,
    depth: usize,
    lookup: &impl Fn(&str) -> Option<Op>,
    code: &mut Vec<Op>,
) -> Option<usize> {
    if depth == 0 || code.len() >= MAX_NODES {
        return None;
    }
    let (op, slots) = match expr {
        Expr::Number(x) => (Op::Fill(*x), 1),
        Expr::Name(name) if name != "end" => (lookup(name)?, 1),
        Expr::Unary(negative, x) => (Op::Unary(*negative), compile(x, depth - 1, lookup, code)?),
        Expr::Binary(token, x, y) => {
            let op = match token {
                Token::Plus => Op::Binary(|a, b| zip(a, b, |x, y| x + y)),
                Token::Minus => Op::Binary(|a, b| zip(a, b, |x, y| x - y)),
                Token::Star | Token::DotStar => Op::Binary(|a, b| zip(a, b, |x, y| x * y)),
                Token::Slash | Token::DotSlash => Op::Binary(|a, b| zip(a, b, |x, y| x / y)),
                Token::Backslash | Token::DotBackslash => {
                    Op::Binary(|a, b| zip(a, b, |x, y| y / x))
                }
                _ => return None,
            };
            let left = compile(x, depth - 1, lookup, code)?;
            let right = compile(y, depth - 1, lookup, code)?;
            (op, left.max(1 + right))
        }
        _ => return None,
    };
    if code.len() >= MAX_NODES {
        return None;
    }
    code.push(op);
    Some(slots)
}

fn zip(a: &mut [f64], b: &[f64], op: impl Fn(f64, f64) -> f64) {
    for (x, &y) in a.iter_mut().zip(b) {
        *x = op(*x, y);
    }
}

pub(super) fn run(
    engine: &mut Engine,
    handle: &FunctionHandle,
    inputs: &[Array],
    count: usize,
    cellfun: bool,
) -> Result<Option<Vec<f64>>> {
    let Some((function, captured)) = handle.anonymous_parts() else {
        return Ok(None);
    };
    let params = &function.params;
    if engine.profiler.enabled
        || engine.debug.armed
        || engine.debug.event_naninf
        || engine.debug.frame_echoing
        || engine.probe_mode
        || engine.lg3_eval_active()
        || !engine.functions.lng.can_skip_anonymous_frame()
        || params.len() != inputs.len()
        || params.last().is_some_and(|p| p == "varargin")
        || !inputs.iter().all(|a| match a {
            Array::Numeric(m) => !cellfun && !m.is_nd() && !m.is_gpu() && m.len() == count,
            Array::Cell(c) => cellfun && c.len() == count,
            _ => false,
        })
        || !captured.iter().all(
            |(_, a)| matches!(a, Array::Numeric(m) if !m.is_nd() && !m.is_gpu() && m.len() == 1),
        )
    {
        return Ok(None);
    }
    #[cfg(test)]
    if super::super::scalar_loops::GENERAL_ONLY.get() {
        return Ok(None);
    }
    let lookup = |name: &str| {
        if let Some(i) = params.iter().rposition(|p| p == name && p != "~") {
            return Some(Op::Load(i));
        }
        let (_, Array::Numeric(m)) = captured.iter().rev().find(|(n, _)| n == name)? else {
            return None;
        };
        Some(Op::Fill(m.data()[0]))
    };
    // call_handle adds a level before entering the body. Each scalar result
    // charges one unit in the caller. Body temporaries are released on return,
    // so the final invocation has the largest evaluation and retained budgets.
    let depth = MAX_EVALUATION_DEPTH.saturating_sub(engine.evaluation_depth + 1);
    let mut code = Vec::new();
    let Some(slots) = compile(&function.body, depth.min(MAX_DEPTH), &lookup, &mut code) else {
        return Ok(None);
    };
    let last = engine.evaluated_elements.saturating_add(count - 1);
    let retained = engine
        .functions
        .retained_bytes
        .saturating_add(last.saturating_mul(8));
    let budget = super::super::limits::memory_bytes(&engine.limits);
    let packed = if cellfun {
        count.saturating_mul(inputs.len())
    } else {
        0
    };
    if retained > budget
        || engine.preflight_elements(count - 1 + code.len()).is_err()
        || count
            .saturating_add(slots * BLOCK)
            .saturating_add(packed)
            .saturating_mul(8)
            > budget
    {
        // Leave exact error location and step counts to the usual call path.
        return Ok(None);
    }
    // Pack scalar cell contents once, only after the callback has compiled.
    // A late non-double or nonscalar must fall back before any charges, so
    // the ordinary loop can still report the first error in callback order.
    let mut columns = Vec::with_capacity(inputs.len());
    for input in inputs {
        columns.push(match input {
            Array::Numeric(m) => Cow::Borrowed(m.data()),
            Array::Cell(c) => {
                let mut values = Vec::with_capacity(count);
                for i in 0..count {
                    if i % BLOCK == 0 {
                        engine.check_cancel()?;
                    }
                    let Array::Numeric(m) = c.get_linear(i)?.as_ref() else {
                        return Ok(None);
                    };
                    if m.len() != 1 || m.is_nd() || m.is_gpu() {
                        return Ok(None);
                    }
                    values.push(m.data()[0]);
                }
                Cow::Owned(values)
            }
            _ => unreachable!("checked map input"),
        });
    }
    // A parameter immediately consumed as the right operand can be read
    // directly from its column. Fold only after checking the original node
    // count and stack budget, so admission and fallback stay identical.
    let mut written = 0;
    for read in 0..code.len() {
        if let Op::Binary(apply) = code[read]
            && let Op::Load(i) = code[written - 1]
        {
            code[written - 1] = Op::BinaryInput(i, apply);
        } else {
            code[written] = code[read];
            written += 1;
        }
    }
    code.truncate(written);
    let mut stack = vec![[0.; BLOCK]; slots];
    let mut output = Vec::with_capacity(count);
    for start in (0..count).step_by(BLOCK) {
        engine.check_cancel()?;
        let n = BLOCK.min(count - start);
        let mut top = 0;
        for op in &code {
            match *op {
                Op::Load(i) => {
                    let data = &columns[i];
                    stack[top][..n].copy_from_slice(&data[start..start + n]);
                    top += 1;
                }
                Op::Fill(v) => {
                    stack[top][..n].fill(v);
                    top += 1;
                }
                Op::Unary(true) => {
                    for x in &mut stack[top - 1][..n] {
                        *x = -*x;
                    }
                }
                Op::Unary(false) => {}
                Op::BinaryInput(i, apply) => {
                    apply(&mut stack[top - 1][..n], &columns[i][start..start + n]);
                }
                Op::Binary(apply) => {
                    top -= 1;
                    let (a, b) = stack.split_at_mut(top);
                    apply(&mut a[top - 1][..n], &b[0][..n]);
                }
            }
        }
        debug_assert_eq!(top, 1);
        output.extend_from_slice(&stack[0][..n]);
        // map_call admitted all steps and outputs before entering this path.
        engine.control_steps = engine.control_steps.saturating_add(n);
        engine.charge(n)?;
    }
    Ok(Some(output))
}
