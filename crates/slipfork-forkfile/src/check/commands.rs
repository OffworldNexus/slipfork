//! Command checks: the `@<tool>` prequel, and `$<id>.<prop>` reads that the shell would expand to
//! empty because `<id>` is a declared symbol.

use super::{Checker, SymbolTable};
use crate::boot::{PREQUEL_TOOLS, PrequelTool};
use crate::diag::Diagnostic;
use crate::expr::{Command, CommandPart};

impl Checker {
    /// Checks one command in every `on` branch that reaches it.
    pub(super) fn check_command(&mut self, command: &Command, symbols: &SymbolTable) {
        for refused in crate::shell_quote::lower(&command.parts).refused {
            self.diags.push(Diagnostic::new(
                refused.span,
                format!(
                    "`$env.{}` inside `env -S` is split again by `env`",
                    refused.key
                ),
                "pass the value as a separate argument or an env entry instead of inside the -S string",
            ));
        }
        if let Some(tool) = &command.tool
            && PrequelTool::lookup(&tool.name).is_none()
        {
            let names = PREQUEL_TOOLS
                .iter()
                .map(|tool| format!("@{}", tool.name))
                .collect::<Vec<_>>()
                .join("`, `");
            self.diags.push(Diagnostic::new(
                command.span,
                format!("unknown `@{}` auto-prequel", tool.name),
                format!("use one of `{names}`"),
            ));
        }
        for part in &command.parts {
            if let CommandPart::Prop { id, prop, span } = part
                && symbols.contains(id)
            {
                // A retired spelling is remedied with its new name, so the hint never names a removed property.
                let written: &str = match symbols
                    .get(id)
                    .and_then(|symbol| symbol.kind.renamed_property(prop))
                {
                    Some(renamed) => renamed,
                    None => prop,
                };
                let next = if symbols
                    .get(id)
                    .is_some_and(|symbol| symbol.kind.properties().is_some())
                {
                    let key = format!(
                        "{}_{}",
                        id.to_ascii_uppercase(),
                        written.to_ascii_uppercase()
                    );
                    format!(
                        "put the value in an `env` entry, `env {{ {key} = {id}.{written} }}`, then write `${key}`"
                    )
                } else {
                    format!("`{id}` has no properties; drop `.{prop}` or write the value yourself")
                };
                self.diags.push(Diagnostic::new(
                    *span,
                    format!(
                        "`${id}.{prop}` is shell text in a command: the shell expands `${id}` to empty"
                    ),
                    next,
                ));
            }
        }
    }
}
