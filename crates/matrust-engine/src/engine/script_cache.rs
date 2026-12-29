//! Keep one short, parsed script per engine. Values and function resolution
//! are deliberately left to the evaluator on every run.
use super::{Engine, Execution, Result, syntax};
use std::{cell::Cell, sync::Arc};

// Bound the size of the retained syntax tree by source length. Selections
// use a document and a separately parsed fragment. Function definitions need
// an owned tree for scope construction. Neither is retained here.
const MAX_SOURCE_BYTES: usize = 4096;

pub(super) struct Script {
    source: Arc<str>,
    document: bool,
    statements: Vec<syntax::Statement>,
}

pub(super) enum Parsed {
    Script(Arc<Script>),
    Owned(Vec<syntax::Statement>),
}

impl Script {
    pub(super) fn execute(
        &self,
        engine: &mut Engine,
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<()> {
        let result = engine.lg3_document_script(self.source.clone(), |engine| {
            engine.execute_statements(&self.statements, byte, out)
        });
        // Address-keyed loop plans are valid only during this execution.
        engine.slot_plans.clear_sourceless();
        result.map(|_| ())
    }
}

pub(super) fn parse(
    engine: &mut Engine,
    source: &str,
    document: bool,
) -> std::result::Result<Parsed, syntax::Diagnostic> {
    if let Some(script) = &engine.last_script
        && script.document == document
        && script.source.as_ref() == source
    {
        return Ok(Parsed::Script(script.clone()));
    }
    engine.last_script = None;
    let consulted_workspace = Cell::new(false);
    let statements = if document {
        syntax::parse_detailed(source)?
    } else {
        // "x -1" can be a command or a subtraction. Even a negative
        // workspace lookup makes the parse dependent on the current run.
        syntax::parse_in_workspace(source, &|name| {
            consulted_workspace.set(true);
            engine.contains_array(name)
        })?
    };
    if statements
        .iter()
        .any(|s| matches!(s.kind, syntax::StatementKind::Function(_)))
    {
        return Ok(Parsed::Owned(statements));
    }
    let script = Arc::new(Script {
        source: Arc::from(source),
        document,
        statements,
    });
    if source.len() <= MAX_SOURCE_BYTES && !consulted_workspace.get() {
        engine.last_script = Some(script.clone());
    }
    Ok(Parsed::Script(script))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_requires_the_same_source_and_parse_mode() {
        let mut engine = Engine::default();
        let text = "y = conv(x,h);";
        let Parsed::Script(first) = parse(&mut engine, text, false).unwrap() else {
            panic!("expected a script");
        };
        let Parsed::Script(second) = parse(&mut engine, text, false).unwrap() else {
            panic!("expected a script");
        };
        assert!(Arc::ptr_eq(&first, &second));
        parse(&mut engine, text, true).unwrap();
        assert!(!Arc::ptr_eq(&first, engine.last_script.as_ref().unwrap()));
        parse(&mut engine, "y = conv(h,x);", true).unwrap();
        assert_eq!(
            &*engine.last_script.as_ref().unwrap().source,
            "y = conv(h,x);"
        );
        for source in [
            "x -1",
            "function y=f(x)\ny=x;\nend",
            &" ".repeat(MAX_SOURCE_BYTES + 1),
        ] {
            parse(&mut engine, source, false).unwrap();
            assert!(engine.last_script.is_none());
        }
    }
}
