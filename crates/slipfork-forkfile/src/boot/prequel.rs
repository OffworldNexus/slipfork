//! The `@<tool>` prequel table: each tool's install command, workspace-root lockfile, and the
//! direct-bin grammar `specs/03` documents for it. [`direct_bin`] is the only tokenizer of that
//! grammar.

use super::UV_POD_ENV;

/// The direct-binary rewrite one tool documents in `specs/03`: the subcommand that precedes the
/// installed binary and the project-relative directory that holds its shims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolExec {
    /// The subcommand that precedes the binary (`run` for `uv`, `exec` for node managers).
    pub subcommand: &'static str,
    /// Project-relative directory holding the installed shims.
    pub bin_dir: &'static str,
}

/// One auto-prequel tool, its install command, its workspace-root lockfile, and the direct-bin
/// grammar it supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrequelTool {
    /// The `@` tool name (`uv`, `pnpm`, ...).
    pub name: &'static str,
    /// The deduplicated install command.
    pub install: &'static str,
    /// The lockfile that marks a workspace root.
    pub lockfile: &'static str,
    /// The direct-bin rewrite this tool supports, if `specs/03` documents one.
    pub exec: Option<ToolExec>,
    /// Pod environment the owner pins on every pod of a world that uses this tool. Owner-set, so
    /// a `Forkfile` `env` entry never overrides it.
    pub pod_env: &'static [(&'static str, &'static str)],
}

/// The complete `@<tool>` table, in diagnostic order.
pub const PREQUEL_TOOLS: &[PrequelTool] = &[
    PrequelTool {
        name: "uv",
        install: "uv sync",
        lockfile: "uv.lock",
        exec: Some(ToolExec {
            subcommand: "run",
            bin_dir: "/opt/slipfork/venv/bin",
        }),
        pod_env: UV_POD_ENV,
    },
    PrequelTool {
        name: "poetry",
        install: "poetry install",
        lockfile: "poetry.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "pnpm",
        install: "pnpm install",
        lockfile: "pnpm-lock.yaml",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "npm",
        install: "npm install",
        lockfile: "package-lock.json",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "yarn",
        install: "yarn install",
        lockfile: "yarn.lock",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "bun",
        install: "bun install",
        lockfile: "bun.lockb",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "composer",
        install: "composer install",
        lockfile: "composer.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "bundle",
        install: "bundle install",
        lockfile: "Gemfile.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "go",
        install: "go mod download",
        lockfile: "go.sum",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "cargo",
        install: "cargo fetch",
        lockfile: "Cargo.lock",
        exec: None,
        pod_env: &[],
    },
];

impl PrequelTool {
    /// Looks a tool up by its `@` name.
    #[must_use]
    pub fn lookup(name: &str) -> Option<&'static Self> {
        PREQUEL_TOOLS.iter().find(|tool| tool.name == name)
    }
}

/// One documented `@<tool> run|exec <bin> …` command split at its installed binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectBin<'a> {
    /// The owning tool row.
    pub tool: &'static PrequelTool,
    /// The direct-bin grammar `self.tool` documents.
    pub exec: ToolExec,
    /// The installed binary token, never starting with `-`.
    pub bin: &'a str,
    /// Verbatim remainder after the binary token, including its leading separator.
    pub rest: &'a str,
}

impl DirectBin<'_> {
    /// The container path of the installed binary under `workdir`.
    #[must_use]
    pub fn program(&self, workdir: &str) -> String {
        format!("{}/{}", self.bin_dir(workdir), self.bin)
    }

    /// The container directory that holds the installed shims. An absolute `bin_dir` (the
    /// world-owned `uv` venv) is container-fixed and never joins the workdir.
    #[must_use]
    pub fn bin_dir(&self, workdir: &str) -> String {
        if self.exec.bin_dir.starts_with('/') {
            self.exec.bin_dir.to_owned()
        } else {
            format!("{workdir}/{}", self.exec.bin_dir)
        }
    }
}

/// Splits a documented `@<tool> run|exec <bin> …` command into its installed binary plus the
/// verbatim remainder.
///
/// This is the **only** tokenizer of the direct-bin grammar: callers never re-scan argv for
/// `run`/`exec`, and tools without a documented `exec` row (`bun`, `poetry`, `cargo`, …) never
/// match.
#[must_use]
pub fn direct_bin(command: &str) -> Option<DirectBin<'_>> {
    let (name, rest) = crate::expr::tool_prefix(command)?;
    let tool = PrequelTool::lookup(name)?;
    let exec = tool.exec?;
    let (sub_start, sub_end) = nth_token(rest, 0)?;
    if &rest[sub_start..sub_end] != exec.subcommand {
        return None;
    }
    let (bin_start, bin_end) = nth_token(rest, 1)?;
    let bin = &rest[bin_start..bin_end];
    if bin.starts_with('-') {
        return None;
    }
    Some(DirectBin {
        tool,
        exec,
        bin,
        rest: &rest[bin_end..],
    })
}

/// Byte range of the `n`-th whitespace-separated token, used to splice a prefix without
/// rewriting the remainder.
fn nth_token(text: &str, n: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut count = 0;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if count == n {
            return Some((start, index));
        }
        count += 1;
    }
    None
}
