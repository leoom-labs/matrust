//! Which expressions and which user functions a threaded `parfor` body may use.
//!
//! A function runs on a worker when everything it does stays inside its own
//! workspace: named inputs and outputs, plain assignments, `if`, `switch`,
//! loops, pure builtins and other such functions. Its names are looked up as
//! its own file sees them, before the loop starts; nothing is called here.

use super::{
    Engine,
    parfor::{
        body_has_random, is_allowed_bare_builtin, is_allowed_builtin, is_allowed_side_effect_call,
        temps_first_use_is_whole_assign,
    },
    user_functions::{self, ResolvedFunction, nested},
};
use crate::syntax::{Evaluation, Expr, FunctionDefinition, PathStep, Statement, StatementKind};
use std::collections::{BTreeMap, BTreeSet};

/// Functions one loop may reach; a body that reaches more stays serial.
const MAX_FUNCTIONS: usize = 256;

/// What the names of a body mean.
pub(super) trait Names {
    /// `name` is a value there, not a function.
    fn value(&self, name: &str) -> bool;
    /// The call of the function `name` may run on a worker. `args` is None
    /// for the bare name.
    fn function(&mut self, name: &str, args: Option<&[Expr]>) -> bool;
}

/// Whether a worker may evaluate `expr`.
pub(super) fn expr_allowed(names: &mut impl Names, expr: &Expr) -> bool {
    match expr {
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All => true,
        Expr::Name(name) => name == "end" || names.value(name) || names.function(name, None),
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner) => expr_allowed(names, inner),
        Expr::Binary(_, lhs, rhs) => expr_allowed(names, lhs) && expr_allowed(names, rhs),
        Expr::Range(start, step, stop) => {
            expr_allowed(names, start)
                && step.as_deref().is_none_or(|s| expr_allowed(names, s))
                && expr_allowed(names, stop)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => {
            rows.iter().all(|row| all_allowed(names, row))
        }
        Expr::Call(name, args) => {
            (names.value(name) || names.function(name, Some(args))) && all_allowed(names, args)
        }
        Expr::CellContents(name, args) => names.value(name) && all_allowed(names, args),
        Expr::Field(base, _) => expr_allowed(names, base),
        Expr::DynamicField(base, field) => expr_allowed(names, base) && expr_allowed(names, field),
        Expr::Index(base, args) | Expr::Brace(base, args) => {
            expr_allowed(names, base) && all_allowed(names, args)
        }
        Expr::NameValue(_) | Expr::FunctionHandle(_) | Expr::Anonymous(_) | Expr::Apply(..) => {
            false
        }
    }
}

pub(super) fn all_allowed(names: &mut impl Names, items: &[Expr]) -> bool {
    items.iter().all(|e| expr_allowed(names, e))
}

pub(super) fn steps_allowed(names: &mut impl Names, steps: &[PathStep]) -> bool {
    steps.iter().all(|step| match step {
        PathStep::Paren(args) | PathStep::Brace(args) => all_allowed(names, args),
        PathStep::Field(_) => true,
        PathStep::Dynamic(field) => expr_allowed(names, field),
    })
}

/// The user functions a body calls, each checked once.
#[derive(Default)]
pub(super) struct Calls {
    checked: BTreeMap<(usize, usize), bool>,
}

impl Calls {
    /// The body calls a function of the user.
    pub(super) fn any(&self) -> bool {
        !self.checked.is_empty()
    }

    /// `name` is a user function that may run on a worker.
    pub(super) fn allowed(&mut self, engine: &mut Engine, name: &str) -> bool {
        matches!(engine.resolve_function(name), Ok(Some(function)) if self.function(engine, &function))
    }

    fn function(&mut self, engine: &mut Engine, function: &ResolvedFunction) -> bool {
        let key = function.identity();
        if let Some(&known) = self.checked.get(&key) {
            return known;
        }
        if self.checked.len() >= MAX_FUNCTIONS {
            return false;
        }
        // A function that calls itself is as good as the rest of its body.
        self.checked.insert(key, true);
        let allowed = function
            .plain_definition()
            .is_some_and(|definition| self.definition(engine, function, definition));
        self.checked.insert(key, allowed);
        allowed
    }

    fn definition(
        &mut self,
        engine: &mut Engine,
        function: &ResolvedFunction,
        definition: &FunctionDefinition,
    ) -> bool {
        let named = |last: Option<&str>, variadic: &str| last != Some(variadic);
        if !definition.arguments.is_empty()
            || !named(
                definition.inputs.last().and_then(|n| n.as_deref()),
                "varargin",
            )
            || !named(definition.outputs.last().map(String::as_str), "varargout")
        {
            return false;
        }
        let body = &definition.body;
        let locals = locals(definition);
        user_functions::in_function_scope(engine, function, |engine| {
            // A variable read before it has a value would be a function call.
            // That matters only for a name that is one.
            let shadowing = locals.iter().all(|name| {
                definition.inputs.iter().flatten().any(|n| n == name)
                    || !names_other_function(engine, name)
                    || temps_first_use_is_whole_assign(body, std::slice::from_ref(name))
            });
            shadowing
                && FunctionBody {
                    engine,
                    locals: &locals,
                    calls: self,
                }
                .statements(body)
        })
    }
}

/// `name` without a value would run something a worker must not.
pub(super) fn names_other_function(engine: &mut Engine, name: &str) -> bool {
    !matches!(engine.resolve_function(name), Ok(None))
        || (crate::help::FUNCTIONS.contains(&name) && !is_allowed_builtin(name))
}

/// Inputs, outputs and assigned names.
fn locals(definition: &FunctionDefinition) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = definition
        .inputs
        .iter()
        .flatten()
        .chain(&definition.outputs)
        .cloned()
        .collect();
    assigned(&definition.body, &mut names);
    names
}

fn assigned(body: &[Statement], names: &mut BTreeSet<String>) {
    for statement in body {
        match &statement.kind {
            StatementKind::Evaluate(e) => {
                names.extend(e.targets.iter().flatten().cloned());
                names.extend(e.indexed_target.iter().map(|(name, _)| name.clone()));
                names.extend(e.path_target.iter().map(|(name, _)| name.clone()));
            }
            StatementKind::For { name, body, .. } => {
                names.insert(name.clone());
                assigned(body, names);
            }
            StatementKind::While { body, .. } => assigned(body, names),
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for branch in branches {
                    assigned(&branch.body, names);
                }
                assigned(otherwise, names);
            }
            StatementKind::Switch {
                cases, otherwise, ..
            } => {
                for case in cases {
                    assigned(&case.body, names);
                }
                assigned(otherwise, names);
            }
            _ => (),
        }
    }
}

/// The check of one function body, in the scope of its file.
struct FunctionBody<'a> {
    engine: &'a mut Engine,
    locals: &'a BTreeSet<String>,
    calls: &'a mut Calls,
}

impl Names for FunctionBody<'_> {
    fn value(&self, name: &str) -> bool {
        self.locals.contains(name)
    }

    fn function(&mut self, name: &str, args: Option<&[Expr]>) -> bool {
        let builtin = match args {
            None => is_allowed_bare_builtin(name) || matches!(name, "nargin" | "nargout"),
            Some(args) => is_allowed_builtin(name) || is_allowed_side_effect_call(name, args),
        };
        (builtin && matches!(self.engine.resolve_function(name), Ok(None)))
            || self.calls.allowed(self.engine, name)
    }
}

impl FunctionBody<'_> {
    fn statements(&mut self, statements: &[Statement]) -> bool {
        statements.iter().all(|s| self.statement(s))
    }

    fn evaluation(&mut self, e: &Evaluation) -> bool {
        if e.list_target.is_some() || !expr_allowed(self, &e.expr) {
            return false;
        }
        if let Some((_, args)) = &e.indexed_target {
            return all_allowed(self, args);
        }
        if let Some((_, steps)) = &e.path_target {
            return steps_allowed(self, steps);
        }
        !e.targets.is_empty()
            || matches!(&e.expr, Expr::Call(name, args) if is_allowed_side_effect_call(name, args))
    }

    fn statement(&mut self, statement: &Statement) -> bool {
        match &statement.kind {
            StatementKind::Evaluate(e) => self.evaluation(e),
            StatementKind::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|b| expr_allowed(self, &b.condition) && self.statements(&b.body))
                    && self.statements(otherwise)
            }
            StatementKind::Switch {
                subject,
                cases,
                otherwise,
            } => {
                expr_allowed(self, subject)
                    && cases
                        .iter()
                        .all(|c| expr_allowed(self, &c.value) && self.statements(&c.body))
                    && self.statements(otherwise)
            }
            StatementKind::For { values, body, .. } => {
                expr_allowed(self, values) && self.statements(body)
            }
            StatementKind::While { condition, body } => {
                expr_allowed(self, condition) && self.statements(body)
            }
            StatementKind::Break | StatementKind::Continue | StatementKind::Return => true,
            _ => false,
        }
    }
}

/// Whether a function that `body` calls, directly or through others, draws
/// random numbers. `is_value` tells the names that are variables of the body.
pub(super) fn called_functions_draw(
    engine: &mut Engine,
    body: &[Statement],
    is_value: &dyn Fn(&Engine, &str) -> bool,
) -> bool {
    draws(engine, body, is_value, &mut BTreeSet::new())
}

fn draws(
    engine: &mut Engine,
    body: &[Statement],
    is_value: &dyn Fn(&Engine, &str) -> bool,
    seen: &mut BTreeSet<(usize, usize)>,
) -> bool {
    nested::referenced_names(body).iter().any(|name| {
        if is_value(engine, name) {
            return false;
        }
        let Ok(Some(function)) = engine.resolve_function(name) else {
            return false;
        };
        if seen.len() >= MAX_FUNCTIONS || !seen.insert(function.identity()) {
            return false;
        }
        let Some(definition) = function.plain_definition() else {
            return false;
        };
        let locals = locals(definition);
        body_has_random(&definition.body, &|name| locals.contains(name))
            || user_functions::in_function_scope(engine, &function, |engine| {
                draws(
                    engine,
                    &definition.body,
                    &|_, name| locals.contains(name),
                    seen,
                )
            })
    })
}
