//! Single-output assignments borrow their parsed name and avoid temporary maps.
use super::{Engine, Execution};
use crate::{Array, Result, syntax};

impl Engine {
    pub fn validate_workspace_name(name: &str) -> Result<()> {
        if !crate::files::valid_name(name) || syntax::keyword(name) {
            return Err(format!(
                "Invalid workspace name '{name}': use an ASCII letter followed by letters, digits or underscores, at most 63 characters, and no reserved keyword"
            ));
        }
        Ok(())
    }

    pub fn assign_workspace_array(
        &mut self,
        name: &str,
        array: Array,
        quiet: bool,
        execution: &mut Execution,
    ) -> Result<()> {
        Self::validate_workspace_name(name)?;
        let numeric = self.variables.get(name);
        let logical = self.logical_variables.get(name);
        let complex = self.complex_variables.get(name);
        let container = self.container_variables.get(name);
        let added = usize::from(
            numeric.is_none() && logical.is_none() && complex.is_none() && container.is_none(),
        );
        if self.workspace_count() + added > 10000 {
            return Err("Workspace exceeds 10000 variables; use clear".into());
        }
        let new_bytes = array.retained_bytes();
        // A user object shows through its class (its disp method may run); the
        // tag of the displayed value decides, so the first construction of a
        // class in a session displays like any later one.
        let object = (!quiet && super::classdef::is_object(&array)).then(|| array.clone());
        let fits = if self.workspace_bytes_upper(new_bytes).is_some() {
            true
        } else {
            // Public workspace maps can change between calls. Recount payloads rather
            // than trusting a cached total; only references and lengths are read.
            let replaced = numeric.map_or(0, |m| m.retained_bytes())
                + logical.map_or(0, |m| m.len())
                + complex.map_or(0, |m| m.bytes())
                + container.map_or(0, Array::retained_bytes);
            let used = self.workspace_bytes_exact() - replaced + new_bytes;
            used <= super::limits::memory_bytes(&self.limits)
        };
        if !fits {
            // An echo that is too large fails after the assignment, as an oversized emit does.
            let output = (!quiet && object.is_none()).then(|| self.display_text(name, &array));
            self.merge_workspace([(name.to_owned(), array)].into())?;
            if let Some(object) = object {
                self.cls_echo(name, &object, execution)?;
            } else if let Some(text) = output {
                self.emit(execution, text?)?;
            }
            return Ok(());
        }
        self.check_cancel()?;
        let output = (!quiet && object.is_none()).then(|| self.display_text(name, &array));
        self.container_variables.remove(name);
        match array {
            a @ (Array::Str(_)
            | Array::Character(_)
            | Array::Cell(_)
            | Array::Graphics(_)
            | Array::Struct(_)
            | Array::Handle(_)
            | Array::Typed(_)
            | Array::Categorical(_)
            | Array::Datetime(_)
            | Array::Duration(_)
            | Array::Sym(_)
            | Array::Table(_)
            | Array::Sparse(_)) => {
                if matches!(a, Array::Sparse(_)) {
                    self.sparse.seen = true;
                }
                self.variables.remove(name);
                self.logical_variables.remove(name);
                self.complex_variables.remove(name);
                self.container_variables.insert(name.into(), a);
            }
            Array::Numeric(m) => {
                self.logical_variables.remove(name);
                self.complex_variables.remove(name);
                if let Some(existing) = self.variables.get_mut(name) {
                    *existing = m;
                } else {
                    self.variables.insert(name.into(), m);
                }
            }
            Array::Logical(m) => {
                self.variables.remove(name);
                self.complex_variables.remove(name);
                if let Some(existing) = self.logical_variables.get_mut(name) {
                    *existing = m;
                } else {
                    self.logical_variables.insert(name.into(), m);
                }
            }
            Array::Complex(m) => {
                self.variables.remove(name);
                self.logical_variables.remove(name);
                if let Some(existing) = self.complex_variables.get_mut(name) {
                    *existing = m;
                } else {
                    self.complex_variables.insert(name.into(), m);
                }
            }
        }
        self.workspace_bytes_note_growth(new_bytes);
        if let Some(object) = object {
            self.cls_echo(name, &object, execution)?;
        } else if let Some(text) = output {
            self.emit(execution, text?)?;
        }
        Ok(())
    }
}
