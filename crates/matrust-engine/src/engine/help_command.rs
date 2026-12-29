//! `help`/`doc` commands: the overview alone, otherwise one function's help.
use super::{Engine, Execution, HELP, Value};
use crate::{Result, syntax::Expr};

impl Engine {
    pub(super) fn help_command(
        &mut self,
        command: &str,
        args: &[Expr],
        out: &mut Execution,
    ) -> Result<()> {
        let text = match args {
            [] => HELP.to_string(),
            [arg] => {
                let value = self.eval(arg, None, out)?;
                let Some(Value::Text(name)) = self.text_arguments(vec![value])?.pop() else {
                    return Err(format!("{command}: the function name must be text"));
                };
                // `doc` stays on the function/package topic. Method-file forms
                // (`Cls.method`, `Cls/method`) are help only.
                if command == "doc" {
                    crate::help::doc(&name, &self.help_path())?
                } else {
                    crate::help::help(&name, &self.help_path())?
                }
            }
            _ => {
                return Err(format!(
                    "{command}: more than one name is not supported yet"
                ));
            }
        };
        let text = if self.display.wrap_help {
            crate::help::wrap_prose(&text, self.display.width)
        } else {
            text
        };
        self.emit(out, text)
    }
}
