//! Fuse a comparison used only for indexing its source. Restrict the leaves
//! to real workspace reads and literals so there are no callbacks to skip.
use super::Engine;
use crate::{
    Matrix, Result,
    logical::{Comparison, select_scalar},
    syntax::{Expr, Token},
};

pub(super) fn try_select(
    engine: &mut Engine,
    name: &str,
    source: &Matrix,
    args: &[Expr],
) -> Result<Option<Matrix>> {
    let [Expr::Binary(op, a, b)] = args else {
        return Ok(None);
    };
    if source.len() < 8192
        || source.is_gpu()
        || engine.debug.event_naninf
        || engine.evaluation_depth >= 127
        || name == "end"
    {
        return Ok(None);
    }
    let (operand, reverse) = match (a.as_ref(), b.as_ref()) {
        (Expr::Name(n), rhs) if n == name => (rhs, false),
        (lhs, Expr::Name(n)) if n == name => (lhs, true),
        _ => return Ok(None),
    };
    let comparison = match (op, reverse) {
        (Token::Equal, _) => Comparison::Equal,
        (Token::NotEqual, _) => Comparison::NotEqual,
        (Token::Greater, false) | (Token::Less, true) => Comparison::Greater,
        (Token::GreaterEqual, false) | (Token::LessEqual, true) => Comparison::GreaterEqual,
        (Token::Less, false) | (Token::Greater, true) => Comparison::Less,
        (Token::LessEqual, false) | (Token::GreaterEqual, true) => Comparison::LessEqual,
        _ => return Ok(None),
    };
    let value = match operand {
        Expr::Number(v) => *v,
        Expr::Name(n)
            if n != "end"
                && !engine.container_variables.contains_key(n)
                && !engine.complex_variables.contains_key(n)
                && !engine.logical_variables.contains_key(n)
                && let Some(m) = engine.variables.get(n)
                && m.len() == 1
                && !m.is_nd()
                && !m.is_gpu() =>
        {
            m.data()[0]
        }
        _ => return Ok(None),
    };
    // Match eval: the shared matrix read is free, the scalar costs one,
    // and the comparison retains its full logical charge.
    engine.check_cancel()?;
    engine.charge(1)?;
    engine.preflight_elements(source.len())?;
    engine.charge(source.len())?;
    select_scalar(source, comparison, value, &engine.cancel, |count| {
        engine.preflight_elements(count)
    })
    .map(Some)
}
