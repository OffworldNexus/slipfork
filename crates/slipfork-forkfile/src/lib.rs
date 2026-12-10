//! The `Forkfile` language front end: lexer, parser, AST, caret diagnostics,
//! comment-preserving canonical formatting, whole-file static semantics, and
//! deterministic legacy `snow.yml` migration.

/// Implements span-insensitive structural equality for an AST struct.
///
/// Spans are source metadata; two nodes are equal when their syntax matches.
macro_rules! ast_eq {
    ($type:ident { $($field:ident),+ $(,)? }) => {
        impl PartialEq for $type {
            fn eq(&self, other: &Self) -> bool {
                true $(&& self.$field == other.$field)+
            }
        }
    };
}

pub mod ast;
pub mod boot;
pub mod check;
mod decls;
pub mod diag;
mod diff;
pub mod dns;
mod eval;
mod expr;
mod expr_parse;
pub mod facts;
pub mod fmt;
mod gate;
mod image;
mod lexer;
pub mod migrate;
mod parser;
mod resources;
mod secret;
mod service;
mod shell_quote;
mod shell_wrappers;
mod span;
mod token;
mod visit;

pub use ast::*;
pub use boot::{
    BootPlan, DirectBin, NODE_CACHE_DIR, NODE_POD_ENV, NODE_TOOLS, NodeTool, NodeWorkspace,
    PrequelTool, SetupNode, ToolExec, UV_POD_ENV, UV_PROJECT_VENV, boot_plan, boot_plan_with,
    direct_bin, node_env_name, node_mount_target, node_tool, node_tool_for_command,
    uv_interpreter_mismatch,
};
pub use check::{CheckedForkfile, Symbol, SymbolKind, SymbolTable, check};
pub use diag::{Diagnostic, Diagnostics};
pub use dns::{DnsError, DnsLabel};
pub use eval::{FeatureEdit, FeatureSet, POSTGRES_PORT, Resolvers, VALKEY_PORT};
pub use expr::*;
pub use facts::{keywords, self_properties};
pub use fmt::FormatCheck;
pub use gate::{GatedItem, each_enabled};
pub use migrate::migrate;
pub use secret::SecretValue;
pub use span::{Position, Span};
pub use visit::{EnvBinding, ResourceDecl, ResourceDeclKind, ServiceDecl};

/// Parses a `Forkfile`, returning every diagnostic when it is invalid.
pub fn parse(source: &str) -> Result<Forkfile, Diagnostics> {
    parser::parse(source)
}

/// Buffer-only check; never reads the disk; must not be used on a boot path; boot paths use
/// [`compile_in`].
///
/// Parses `source` and runs whole-file static semantics. Only buffer checks call this: `fmt`,
/// `migrate`, and this crate's own tests.
pub fn compile_unrooted(source: &str) -> Result<CheckedForkfile, Diagnostics> {
    let document = parse(source)?;
    check(&document).map_err(|(_, diagnostics)| diagnostics)
}

/// The load every boot path uses: [`compile_unrooted`] plus the folder and lockfile tests. Every
/// implicit `image <id>` needs `./<id>` to be a folder under `project`, so a missing folder refuses on
/// its id token before any pod starts. An `@bun` command needs `bun.lock` or `bun.lockb` in its image
/// folder or above it, so a project without one refuses on the command's span. `up`, the daemon, the
/// supervisor, `ps`, `open`, and `features` all call this with their project root.
pub fn compile_in(source: &str, project: &std::path::Path) -> Result<CheckedForkfile, Diagnostics> {
    let checked = compile_unrooted(source)?;
    image::refuse_missing_folders(&checked.document, project)?;
    image::refuse_missing_lockfiles(&checked.document, project)?;
    Ok(checked)
}

/// Renders a parsed document canonically.
#[must_use]
pub fn format(doc: &Forkfile) -> String {
    fmt::format(doc)
}

/// Parses and renders a source document, returning the canonical text plus a
/// line diff (empty when the source is already canonical).
pub fn format_check(source: &str) -> Result<FormatCheck, Diagnostics> {
    let document = parse(source)?;
    let formatted = fmt::format(&document);
    let diff = diff::line_diff(source, &formatted, "Forkfile");
    Ok(FormatCheck { formatted, diff })
}

/// The disk-backed base for a unit test's scratch tree. `/var/tmp` on unix keeps heavy state off the
/// RAM-backed `/tmp`; elsewhere (Windows has no `/var/tmp`) it is the platform temp directory.
#[cfg(test)]
pub(crate) fn scratch_base() -> std::path::PathBuf {
    #[cfg(unix)]
    {
        std::path::PathBuf::from("/var/tmp")
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir()
    }
}

#[cfg(test)]
mod tests;
