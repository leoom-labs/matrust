//! Evaluate pure, same-shape real arithmetic a cache-sized piece at a time.
//! A subtree writes directly to its parent's destination. Only a right-hand
//! array operand needs another chunk, reused by subsequent siblings.
use super::{Engine, Expr, Matrix, Result, Token, core_fast_enabled, dispatch_trace};
use crate::matrix::kernel;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 1024; // multiple of four, preserving SIMD groups
const MIN_ELEMENTS: usize = 64 * 1024;
const MAX_DEPTH: usize = 12;
const MAX_NODES: usize = 32;

#[derive(Clone, Copy)]
enum Op {
    Add,
    Sub,
    Mul,
}

enum Node {
    Input(Matrix),
    Unary(fn(&mut [f64]), Box<Node>),
    Scalar(Op, f64, bool, Box<Node>),
    Pair(Op, Box<(Node, Node)>),
}

#[derive(Default)]
struct Plan<'a> {
    shape: Option<(usize, usize)>,
    calls: Vec<&'a str>,
    nodes: usize,
    arrays: usize,
    literals: usize,
    scratch: usize,
}

impl<'a> Plan<'a> {
    fn build(
        &mut self,
        engine: &Engine,
        expr: &'a Expr,
        depth: usize,
        slot: usize,
    ) -> Option<Node> {
        self.nodes += 1;
        if depth >= MAX_DEPTH || self.nodes > MAX_NODES || engine.evaluation_depth + depth > 128 {
            return None;
        }
        self.scratch = self.scratch.max(slot);
        let node = match expr {
            Expr::Name(name) if name != "end" => {
                let input = engine.variables.get(name)?;
                if input.len() < MIN_ELEMENTS
                    || input.is_nd()
                    || input.is_gpu()
                    || input.rows().checked_mul(input.cols()) != Some(input.len())
                    || engine.logical_variables.contains_key(name)
                    || engine.complex_variables.contains_key(name)
                    || engine.container_variables.contains_key(name)
                {
                    return None;
                }
                let shape = (input.rows(), input.cols());
                if *self.shape.get_or_insert(shape) != shape {
                    return None;
                }
                return Some(Node::Input(input.clone()));
            }
            Expr::Unary(true, arg) => Node::Unary(
                |data| data.iter_mut().for_each(|x| *x = -*x),
                Box::new(self.build(engine, arg, depth + 1, slot)?),
            ),
            Expr::Call(name, args) => {
                let [arg] = args.as_slice() else { return None };
                let apply: fn(&mut [f64]) = match name.as_str() {
                    "sin" => kernel::sin_chunk,
                    "cos" => kernel::cos_chunk,
                    "exp" => kernel::exp_chunk,
                    "abs" => |data| data.iter_mut().for_each(|x| *x = x.abs()),
                    "sqrt" => |data| data.iter_mut().for_each(|x| *x = x.sqrt()),
                    _ => return None,
                };
                let input = self.build(engine, arg, depth + 1, slot)?;
                self.calls.push(name);
                Node::Unary(apply, Box::new(input))
            }
            Expr::Binary(token, a, b) => {
                let op = match token {
                    Token::Plus => Op::Add,
                    Token::Minus => Op::Sub,
                    Token::DotStar | Token::Star => Op::Mul,
                    _ => return None,
                };
                match (&**a, &**b) {
                    (Expr::Number(x), arg) | (arg, Expr::Number(x)) if depth != 0 => {
                        self.nodes += 1;
                        self.literals += 1;
                        let left = matches!(&**a, Expr::Number(_));
                        Node::Scalar(
                            op,
                            *x,
                            left,
                            Box::new(self.build(engine, arg, depth + 1, slot)?),
                        )
                    }
                    _ if *token != Token::Star => {
                        let a = self.build(engine, a, depth + 1, slot)?;
                        let b = self.build(engine, b, depth + 1, slot + 1)?;
                        Node::Pair(op, Box::new((a, b)))
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        self.arrays += 1;
        Some(node)
    }
}

impl Node {
    fn write(&self, offset: usize, output: &mut [f64], scratch: &mut [f64]) {
        match self {
            Self::Input(input) => {
                output.copy_from_slice(&input.data()[offset..offset + output.len()])
            }
            Self::Unary(apply, arg) => {
                arg.write(offset, output, scratch);
                apply(output);
            }
            Self::Scalar(op, x, left, arg) => {
                arg.write(offset, output, scratch);
                match op {
                    Op::Add => output.iter_mut().for_each(|v| *v += x),
                    Op::Sub if *left => output.iter_mut().for_each(|v| *v = x - *v),
                    Op::Sub => output.iter_mut().for_each(|v| *v -= x),
                    Op::Mul => output.iter_mut().for_each(|v| *v *= x),
                }
            }
            Self::Pair(op, pair) => {
                pair.0.write(offset, output, scratch);
                let (rhs, rest) = scratch.split_at_mut(output.len());
                pair.1.write(offset, rhs, rest);
                let pairs = output.iter_mut().zip(rhs.iter());
                match op {
                    Op::Add => pairs.for_each(|(a, b)| *a += b),
                    Op::Sub => pairs.for_each(|(a, b)| *a -= b),
                    Op::Mul => pairs.for_each(|(a, b)| *a *= b),
                }
            }
        }
    }

    fn run(&self, output: &mut [f64], slots: usize, cancel: &AtomicBool) -> bool {
        let init = || vec![0.; slots * CHUNK];
        let chunk = |scratch: &mut Vec<f64>, (index, data): (usize, &mut [f64])| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            self.write(index * CHUNK, data, scratch);
            // All supported operations propagate NaN. Retry on the ordinary
            // path for sqrt of negative inputs (whole-array complex promotion)
            // or any NaN payload that could depend on operand order.
            !data.iter().fold(false, |found, v| found | v.is_nan())
        };
        if rayon::current_num_threads() > 1 {
            output
                .par_chunks_mut(CHUNK)
                .with_min_len(8)
                .enumerate()
                .map_init(init, chunk)
                .all(|ok| ok)
        } else {
            let mut scratch = init();
            output
                .chunks_mut(CHUNK)
                .enumerate()
                .all(|item| chunk(&mut scratch, item))
        }
    }
}

#[inline(never)]
pub(super) fn evaluate(engine: &mut Engine, expr: &Expr) -> Result<Option<Matrix>> {
    let Expr::Binary(_, lhs, rhs) = expr else {
        return Ok(None);
    };
    // A single zip has no intermediate to eliminate. Scalar arithmetic at
    // the root can propagate coordinate proofs, so keep that path as well.
    if matches!(
        (&**lhs, &**rhs),
        (Expr::Name(_), Expr::Name(_)) | (Expr::Number(_), _) | (_, Expr::Number(_))
    ) {
        return Ok(None);
    }
    if engine.profiler.enabled
        || engine.debug.armed
        || engine.debug.event_naninf
        || engine.debug.paused
        || engine.probe_mode
        || dispatch_trace::enabled()
        || !core_fast_enabled()
    {
        return Ok(None);
    }
    let mut plan = Plan::default();
    let Some(root @ Node::Pair(..)) = plan.build(engine, expr, 0, 0) else {
        return Ok(None);
    };
    let (rows, cols) = plan.shape.unwrap();
    let len = rows * cols;
    // Shared array reads cost nothing. Leave budget failures to the evaluator
    // so the first failing node and the counter on error stay unchanged.
    let units = plan
        .arrays
        .saturating_mul(len)
        .saturating_add(plan.literals);
    if engine
        .limits
        .evaluation_units
        .is_some_and(|limit| engine.evaluated_elements.saturating_add(units) > limit)
    {
        return Ok(None);
    }
    for &name in &plan.calls {
        if engine.contains_array(name)
            || engine.lg3_builtin_only(name)
            || !matches!(engine.resolve_function(name), Ok(None))
        {
            return Ok(None);
        }
    }
    engine.check_cancel()?;
    let mut output = vec![0.; len];
    if !root.run(&mut output, plan.scratch, &engine.cancel) {
        engine.check_cancel()?;
        return Ok(None);
    }
    engine.charge(units - len)?; // Engine::eval charges the root.
    Matrix::from_column_vec(rows, cols, output).map(Some)
}
