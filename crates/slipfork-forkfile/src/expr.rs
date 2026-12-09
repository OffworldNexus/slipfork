//! `Forkfile` expressions, secret generators, and shell interpolation parts.

use crate::diag::Diagnostic;
use crate::shell_quote::ShellScan;
use crate::span::{Position, Span};

/// A `Forkfile` expression annotated with its source span.
#[derive(Debug, Clone)]
pub struct Expr {
    /// The expression shape.
    pub kind: ExprKind,
    /// Where the expression starts and ends.
    pub span: Span,
}

ast_eq!(Expr { kind });

/// The shape of an expression.
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// `true` / `false`
    Bool(bool),
    /// An integer literal.
    Int(u64),
    /// A string literal with no interpolation.
    String(String),
    /// A double-quoted string carrying `${<expr>}` interpolation sites.
    Interpolated(Vec<InterpPart>),
    /// A bare feature name.
    Feature(String),
    /// `!<expr>`
    Not(Box<Expr>),
    /// `<expr> & <expr>`
    And(Box<Expr>, Box<Expr>),
    /// `<expr> | <expr>`
    Or(Box<Expr>, Box<Expr>),
    /// `<left> + <right>` string concatenation.
    Concat(Box<Expr>, Box<Expr>),
    /// `<expr> ?? <expr>`
    Fallback(Box<Expr>, Box<Expr>),
    /// `var(KEY)`
    Var(String),
    /// `var(KEY, <generator>)`
    GeneratedVar {
        /// The referenced variable key.
        key: String,
        /// The generator used the first time the key is unset.
        generator: GeneratorSpec,
    },
    /// `secret(KEY)`
    Secret(String),
    /// `secret(KEY, <generator>)`
    GeneratedSecret {
        /// The referenced secret key.
        key: String,
        /// The generator used the first time the key is unset.
        generator: GeneratorSpec,
    },
    /// A standalone `random_*()` call: always a static error, kept for a sharp diagnostic.
    Random(GeneratorSpec),
    /// `<base>.<prop>` typed resource property.
    Property {
        /// Resource symbol.
        base: String,
        /// Typed property.
        prop: String,
    },
    /// `$port`
    Port,
    /// `$env.KEY`
    EnvVar(String),
}

/// One segment of a `"..."` string carrying `${<expr>}` interpolation.
#[derive(Debug, Clone, PartialEq)]
pub enum InterpPart {
    /// Verbatim text between interpolation sites (already unescaped).
    Text(String),
    /// The expression inside one `${...}` site.
    Expr(Box<Expr>),
}

/// The secret generator families accepted as `secret(KEY, <generator>)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RandomKind {
    /// `random_string(n)` over `[A-Za-z0-9]`.
    String,
    /// `random_hex(n)`.
    Hex,
    /// `random_base64(n)` URL-safe unpadded.
    Base64,
    /// `random_uuid()` v4.
    Uuid,
}

impl RandomKind {
    /// The canonical function spelling used in `fmt` and diagnostics.
    #[must_use]
    pub const fn call_name(self) -> &'static str {
        match self {
            Self::String => "random_string",
            Self::Hex => "random_hex",
            Self::Base64 => "random_base64",
            Self::Uuid => "random_uuid",
        }
    }
}

/// A generator request: family plus the optional requested character length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeneratorSpec {
    /// Generator family.
    pub kind: RandomKind,
    /// Requested length (`None` only for `random_uuid()`).
    pub n: Option<u64>,
}

impl GeneratorSpec {
    /// The largest accepted length.
    pub const MAX_LENGTH: u64 = 256;

    /// Builds a length-bounded  generator, rejecting out-of-range lengths with a sharp remedy.
    pub fn sized(kind: RandomKind, n: Option<u64>, span: Span) -> Result<Self, Diagnostic> {
        if kind == RandomKind::Uuid {
            return Ok(Self { kind, n: None });
        }
        let Some(n) = n else {
            return Err(Diagnostic::new(
                span,
                format!("`{}` needs a length", kind.call_name()),
                format!("write `{}(50)` with a length in 1..=256", kind.call_name()),
            ));
        };
        if !(1..=Self::MAX_LENGTH).contains(&n) {
            return Err(Diagnostic::new(
                span,
                format!("`{}` length {n} is out of range", kind.call_name()),
                "use a length between 1 and 256",
            ));
        }
        Ok(Self { kind, n: Some(n) })
    }

    /// The canonical call spelling, e.g. `random_string(50)`.
    #[must_use]
    pub fn call(&self) -> String {
        match self.n {
            Some(n) => format!("{}({n})", self.kind.call_name()),
            None => format!("{}()", self.kind.call_name()),
        }
    }
}

/// One segment of an interpolated shell command.
#[derive(Debug, Clone)]
pub enum CommandPart {
    Text(String),
    Port,
    Env {
        /// The referenced key.
        key: String,
        /// The exact `$env.KEY` span.
        span: Span,
    },
    /// A `$<id>.<prop>` read. Shell text when `id` declares no symbol; refused at check time when
    /// it does, because the shell would expand `$<id>` to empty.
    Prop {
        /// The identifier before the `.`.
        id: String,
        /// The property after the `.`.
        prop: String,
        /// The exact `$<id>.<prop>` span.
        span: Span,
    },
}

impl PartialEq for CommandPart {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(left), Self::Text(right)) => left == right,
            (Self::Port, Self::Port) => true,
            (Self::Env { key: left, .. }, Self::Env { key: right, .. }) => left == right,
            (
                Self::Prop {
                    id: left_id,
                    prop: left_prop,
                    ..
                },
                Self::Prop {
                    id: right_id,
                    prop: right_prop,
                    ..
                },
            ) => left_id == right_id && left_prop == right_prop,
            _ => false,
        }
    }
}

impl Eq for CommandPart {}

impl CommandPart {
    /// Appends this part's shell text, the single owner of every part's spelling. `$port` becomes
    /// the port number when `port` is given.
    pub fn write_text(&self, out: &mut String, port: Option<u16>) {
        match self {
            Self::Text(text) => out.push_str(text),
            Self::Port => match port {
                Some(port) => out.push_str(&port.to_string()),
                None => out.push_str("$port"),
            },
            Self::Env { key, .. } => {
                out.push_str("$env.");
                out.push_str(key);
            }
            Self::Prop { id, prop, .. } => {
                out.push('$');
                out.push_str(id);
                out.push('.');
                out.push_str(prop);
            }
        }
    }
}

/// An `@<tool>` prequel with its exact source span.
#[derive(Debug, Clone)]
pub struct Tool {
    /// The tool name without `@`.
    pub name: String,
    /// The exact `@tool` span.
    pub span: Span,
}

impl PartialEq for Tool {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Tool {}

/// Shell variable prefix that carries one `$env.KEY` value into a service or hook pod.
pub const ENV_REF_PREFIX: &str = "SLIPFORK_ENV_";

/// A rendered command whose `$env.KEY` sites became shell references to pod environment entries.
///
/// The value never appears in argv: the caller binds each key as a pod env entry named
/// [`EnvRefs::pod_name`], and the shell expands each reference as exactly one word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvRefs {
    /// The command with every `$env.KEY` site replaced by its reference, quoted for the shell that
    /// expands it (the inner shell of a nested `sh -c "…"` script included).
    pub text: String,
    /// Each referenced key once, in first-use order.
    pub keys: Vec<String>,
}

impl EnvRefs {
    /// Lowers the `$env.KEY` sites of a rendered command; text without sites is returned as is.
    #[must_use]
    pub fn lower(text: &str) -> Self {
        let mut out = String::new();
        let mut keys: Vec<String> = Vec::new();
        let mut scan = ShellScan::default();
        for part in crate::lexer::command_parts(text, Position::new(1, 1, 0)) {
            match part {
                CommandPart::Text(verbatim) => {
                    for ch in verbatim.chars() {
                        scan.feed(ch);
                        out.push(ch);
                    }
                }
                CommandPart::Port => out.push_str("$port"),
                CommandPart::Prop { id, prop, .. } => {
                    for ch in format!("${id}.{prop}").chars() {
                        scan.feed(ch);
                        out.push(ch);
                    }
                }
                CommandPart::Env { key, .. } => {
                    out.push_str(&scan.reference(&key));
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
        }
        Self { text: out, keys }
    }

    /// The pod environment name that carries `key`'s host value into the command.
    #[must_use]
    pub fn pod_name(key: &str) -> String {
        format!("{ENV_REF_PREFIX}{key}")
    }
}

/// A shell command with `$port` / `$env.KEY` interpolation already parsed.
#[derive(Debug, Clone)]
pub struct Command {
    /// The `@tool` prequel, when declared.
    pub tool: Option<Tool>,
    /// Verbatim text interleaved with interpolation sites.
    pub parts: Vec<CommandPart>,
    /// The command source span.
    pub span: Span,
}

ast_eq!(Command { tool, parts });

impl Command {
    /// Renders the command back to `Forkfile` source text.
    #[must_use]
    pub fn text(&self) -> String {
        self.render(None)
    }

    /// Renders the command's shell text, with `$port` as the number when `port` is given and as the
    /// `$port` source text when it is `None`.
    #[must_use]
    pub fn render(&self, port: Option<u16>) -> String {
        let mut out = String::new();
        if let Some(tool) = &self.tool {
            out.push('@');
            out.push_str(&tool.name);
            if !self.parts.is_empty() {
                out.push(' ');
            }
        }
        for part in &self.parts {
            part.write_text(&mut out, port);
        }
        out
    }

    /// Parses a raw command line, splitting the `@tool` prequel and interpolations.
    pub fn parse(raw: &str, span: Span) -> Result<Self, Diagnostic> {
        let text = raw.trim();
        if text.is_empty() {
            return Err(Diagnostic::new(
                span,
                "expected a command",
                "add a shell command after `:`",
            ));
        }
        let leading_bytes = raw.len() - raw.trim_start().len();
        let leading = &raw[..leading_bytes];
        let (tool, body, body_start) = match text.strip_prefix('@') {
            Some(rest) => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let name = &rest[..end];
                if name.is_empty() {
                    return Err(Diagnostic::new(
                        span,
                        "expected a tool name after `@`",
                        "write `@uv run ...`",
                    ));
                }
                if rest[end..].trim().is_empty() {
                    return Err(Diagnostic::new(
                        span,
                        format!("expected a command after `@{name}`"),
                        format!("write `@{name} <command>`"),
                    ));
                }
                let tool_start = advance(span.start, &format!("{leading}@"));
                let skipped = rest[end..].len() - rest[end..].trim_start().len();
                let body_offset = leading_bytes + 1 + end + skipped;
                (
                    Some(Tool {
                        name: name.to_string(),
                        span: Span::new(tool_start, advance(tool_start, name)),
                    }),
                    &raw[body_offset..],
                    advance(span.start, &raw[..body_offset]),
                )
            }
            None => (None, text, advance(span.start, leading)),
        };
        Ok(Self {
            tool,
            parts: crate::lexer::command_parts(body, body_start),
            span,
        })
    }
}

/// Splits an `@<tool>` prequel off a raw command, returning the tool name and the **verbatim**
/// remainder: only the `@tool` prefix and the whitespace run after it are removed.
///
/// This is the single owner of `@<tool>` recognition; callers never re-scan argv for `@`.
#[must_use]
pub fn tool_prefix(command: &str) -> Option<(&str, &str)> {
    let text = command.trim_start();
    let rest = text.strip_prefix('@')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    if name.is_empty() {
        return None;
    }
    Some((name, rest[end..].trim_start()))
}

fn advance(start: Position, prefix: &str) -> Position {
    Position::new(
        start.line,
        start
            .col
            .saturating_add(u32::try_from(prefix.chars().count()).unwrap_or(u32::MAX)),
        start.offset + prefix.len(),
    )
}

#[cfg(test)]
mod tests {
    use super::tool_prefix;

    #[test]
    fn tool_prefix_returns_the_tool_and_verbatim_remainder() {
        assert_eq!(tool_prefix("@uv run app"), Some(("uv", "run app")));
        assert_eq!(tool_prefix("  @uv\trun  app"), Some(("uv", "run  app")));
        assert_eq!(tool_prefix("@node app.js"), Some(("node", "app.js")));
        assert_eq!(tool_prefix("uv run app"), None);
        assert_eq!(tool_prefix("@"), None);
    }
}
