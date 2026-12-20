//! Bind state membership tests to private interpreter scalars at compile time.
use super::runtime::CompiledState;
use crate::blocksim::block::R;
use crate::syntax::Expr;

fn state_path(expr: &Expr) -> R<String> {
    match expr {
        Expr::Name(name) => Ok(name.clone()),
        Expr::Field(parent, name) => Ok(format!("{}/{name}", state_path(parent)?)),
        _ => Err("in() requires a state path".into()),
    }
}

pub(super) fn bind_membership(
    expr: &mut Expr,
    states: &[CompiledState],
    slots: &mut [Option<String>],
) -> R<()> {
    match expr {
        Expr::Call(name, args) if name == "in" => {
            let [arg] = args.as_slice() else {
                return Err("in() requires one state path".into());
            };
            let path = state_path(arg)?;
            let mut matches = states
                .iter()
                .enumerate()
                .filter(|(_, s)| s.path == path || s.name == path);
            let (idx, state) = matches
                .next()
                .ok_or_else(|| format!("unknown state in({path})"))?;
            if matches.next().is_some() {
                return Err(format!("ambiguous state in({path})"));
            }
            let slot = slots[idx].get_or_insert_with(|| format!("mrSfActive{}", state.id));
            *expr = Expr::Name(slot.clone());
        }
        Expr::Binary(_, a, b) => {
            bind_membership(a, states, slots)?;
            bind_membership(b, states, slots)?;
        }
        Expr::Unary(_, x) | Expr::Not(x) => bind_membership(x, states, slots)?,
        Expr::Call(_, args) => {
            for arg in args {
                bind_membership(arg, states, slots)?;
            }
        }
        _ => {}
    }
    Ok(())
}
