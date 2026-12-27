//! A fork's `core.hooksPath` (`specs/03` §7.7): pointed at the fork's own `.git/hooks`, which the
//! world cannot write, so a hook the checkout names never runs from inside the world.

use std::fs;
use std::path::Path;

use crate::error::{Error, Result};

/// Points the fork checkout's own `.git/config` at its `.git/hooks`, creating that folder when it is
/// missing, and returns the `core.hooksPath` value it replaced, when that value differed.
///
/// A checkout with no `.git` directory of its own has no config to point, so it is left as it is.
/// Call this once the checkout has its own git directory (after `privatize_git`), never on a `.git`
/// file: that file names the parent's git directory, and the write would land there.
///
/// # Errors
///
/// Returns the I/O error when the hooks folder or the config cannot be written.
pub fn point_hooks(checkout: &Path) -> Result<Option<String>> {
    let git = checkout.join(".git");
    let config = git.join("config");
    if !git.is_dir() || !config.is_file() {
        return Ok(None);
    }
    let hooks = git.join("hooks");
    fs::create_dir_all(&hooks).map_err(|source| Error::io("create", &hooks, source))?;
    let text = fs::read_to_string(&config).map_err(|source| Error::io("read", &config, source))?;
    let (updated, previous) = repoint(&text, &hooks.to_string_lossy());
    if updated != text {
        fs::write(&config, updated).map_err(|source| Error::io("write", &config, source))?;
    }
    Ok(previous)
}

/// Sets `core.hooksPath` to `target` in the text of a git config, and returns the new text with the
/// value it replaced. Only the `[core]` section counts; every other key is kept as written.
#[must_use]
pub fn repoint(config: &str, target: &str) -> (String, Option<String>) {
    let mut out: Vec<String> = Vec::new();
    let mut previous: Option<String> = None;
    let mut in_core = false;
    let mut set = false;
    for line in config.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_core && !set {
                out.push(hooks_line(target));
                set = true;
            }
            in_core = trimmed.eq_ignore_ascii_case("[core]");
            out.push(line.to_owned());
            continue;
        }
        if in_core && let Some(value) = key_value(trimmed, "hooksPath") {
            previous = Some(unquote(value));
            out.push(hooks_line(target));
            set = true;
            continue;
        }
        out.push(line.to_owned());
    }
    if !set {
        if !in_core {
            out.push("[core]".to_owned());
        }
        out.push(hooks_line(target));
    }
    let mut text = out.join("\n");
    text.push('\n');
    (text, previous.filter(|value| value != target))
}

/// The value of `key` when `line` is `key = value`, the key compared case-insensitively.
fn key_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once('=')?;
    name.trim()
        .eq_ignore_ascii_case(key)
        .then_some(value.trim())
}

/// A config value without its quotes, with `\"` and `\\` unescaped.
fn unquote(value: &str) -> String {
    match value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => value.to_owned(),
    }
}

/// The `hooksPath` line for `target`, quoted and escaped so any path survives the config format.
fn hooks_line(target: &str) -> String {
    let escaped = target.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\thooksPath = \"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::repoint;

    #[test]
    fn an_empty_config_gets_a_core_section_and_no_previous_value() {
        let (text, previous) = repoint("", "/srv/fork/.git/hooks");
        assert_eq!(text, "[core]\n\thooksPath = \"/srv/fork/.git/hooks\"\n");
        assert_eq!(previous, None);
    }

    #[test]
    fn an_existing_hooks_path_is_replaced_and_reported() {
        let config =
            "[core]\n\tbare = false\n\thooksPath = .husky/_\n[remote \"origin\"]\n\turl = x\n";
        let (text, previous) = repoint(config, "/srv/fork/.git/hooks");
        assert_eq!(previous.as_deref(), Some(".husky/_"));
        assert!(
            text.contains("\thooksPath = \"/srv/fork/.git/hooks\"\n"),
            "{text}"
        );
        assert!(text.contains("\tbare = false\n"), "{text}");
        assert!(text.contains("[remote \"origin\"]\n\turl = x"), "{text}");
        assert_eq!(text.matches("hooksPath").count(), 1, "{text}");
    }

    #[test]
    fn a_core_section_without_the_key_gets_it_before_the_next_section() {
        let config = "[core]\n\tfilemode = true\n[user]\n\tname = x\n";
        let (text, previous) = repoint(config, "/hooks");
        assert_eq!(previous, None);
        assert_eq!(
            text,
            "[core]\n\tfilemode = true\n\thooksPath = \"/hooks\"\n[user]\n\tname = x\n"
        );
    }

    #[test]
    fn a_quoted_previous_value_is_unquoted_and_the_target_is_escaped() {
        let config = "[core]\n\thooksPath = \"my hooks \\\"dir\\\"\"\n";
        let (text, previous) = repoint(config, "/a \"b\"\\c");
        assert_eq!(previous.as_deref(), Some("my hooks \"dir\""));
        assert!(text.contains("hooksPath = \"/a \\\"b\\\"\\\\c\""), "{text}");
    }

    #[test]
    fn a_hooks_path_in_another_section_is_left_alone() {
        let config = "[remote \"origin\"]\n\thooksPath = elsewhere\n";
        let (text, previous) = repoint(config, "/hooks");
        assert_eq!(previous, None);
        assert!(text.contains("hooksPath = elsewhere"), "{text}");
        assert!(
            text.ends_with("[core]\n\thooksPath = \"/hooks\"\n"),
            "{text}"
        );
    }

    #[test]
    fn a_value_already_pointing_at_the_target_reports_nothing() {
        let config = "[core]\n\thooksPath = \"/hooks\"\n";
        let (text, previous) = repoint(config, "/hooks");
        assert_eq!(previous, None);
        assert_eq!(text, config);
    }
}
