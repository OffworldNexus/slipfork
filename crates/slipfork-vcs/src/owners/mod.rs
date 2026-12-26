//! The one `CODEOWNERS` parser and matcher (`specs/03` §7.7).
//!
//! It reads plain text and answers which owners a path has, the way GitHub does: the last matching
//! line wins, and a line with no owner frees its path. Nothing here reads the environment or the
//! ledger. The caller chooses the root to read from.

mod pattern;
#[cfg(test)]
mod tests;

use std::fs;
use std::io;
use std::path::Path;

pub use pattern::OwnerPattern;

/// Where GitHub looks for `CODEOWNERS`, in the order it takes the first file it finds.
const LOCATIONS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// One valid line: the pattern it names and its owners, where none frees the path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    pattern: OwnerPattern,
    owners: Vec<String>,
}

/// A parsed `CODEOWNERS` file, kept with its path and text so a fork can freeze both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeOwners {
    path: String,
    text: String,
    rules: Vec<Rule>,
    skipped: Vec<usize>,
}

impl CodeOwners {
    /// Reads the file GitHub would use under `root`, or `None` when the project has none.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the chosen file exists but cannot be read as UTF-8 text.
    pub fn read(root: &Path) -> io::Result<Option<Self>> {
        for location in LOCATIONS {
            let file = root.join(location);
            if file.is_file() {
                let text = fs::read_to_string(&file)?;
                return Ok(Some(Self::parse(location, &text)));
            }
        }
        Ok(None)
    }

    /// Parses `text`, the contents of the root-relative file `path`.
    #[must_use]
    pub fn parse(path: &str, text: &str) -> Self {
        let mut rules = Vec::new();
        let mut skipped = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            // `#` starts a comment anywhere on a line, so an escaped `\#` is left as an invalid pattern.
            let code = raw.split('#').next().unwrap_or_default().trim();
            let mut fields = code.split_whitespace();
            let Some(pattern) = fields.next() else {
                continue;
            };
            let owners: Vec<String> = fields.map(str::to_owned).collect();
            match OwnerPattern::parse(pattern) {
                Some(pattern) if owners.iter().all(|owner| is_identity(owner)) => {
                    rules.push(Rule { pattern, owners });
                }
                _ => skipped.push(index + 1),
            }
        }
        Self {
            path: path.to_owned(),
            text: text.to_owned(),
            rules,
            skipped,
        }
    }

    /// The root-relative path of the file, such as `.github/CODEOWNERS`.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The file's text as it was read.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The 1-based numbers of the lines GitHub would skip as invalid.
    #[must_use]
    pub fn skipped(&self) -> &[usize] {
        &self.skipped
    }

    /// The owners of `file`, a `/`-separated path relative to the root; empty when none holds it.
    #[must_use]
    pub fn owners_of(&self, file: &str) -> &[String] {
        match self
            .rules
            .iter()
            .rev()
            .find(|rule| rule.pattern.matches(file))
        {
            Some(rule) => rule.owners.as_slice(),
            None => &[],
        }
    }

    /// Whether `identity` is named on any valid line, so `--as` gives this file's owners something.
    #[must_use]
    pub fn names(&self, identity: &str) -> bool {
        self.rules
            .iter()
            .flat_map(|rule| rule.owners.iter())
            .any(|owner| owner.eq_ignore_ascii_case(identity))
    }
}

/// Whether `raw` is written the way `CODEOWNERS` writes an owner: `@user`, `@org/team` or an email.
#[must_use]
pub fn is_identity(raw: &str) -> bool {
    normalize_identity(raw).is_some()
}

/// The identity as slipfork stores and compares it: lower-cased, since owners are case-insensitive.
#[must_use]
pub fn normalize_identity(raw: &str) -> Option<String> {
    let valid = match raw.strip_prefix('@') {
        Some(name) => name.split('/').count() <= 2 && name.split('/').all(is_word),
        None => raw
            .split_once('@')
            .is_some_and(|(local, domain)| is_word(local) && is_word(domain)),
    };
    valid.then(|| raw.to_ascii_lowercase())
}

fn is_word(part: &str) -> bool {
    !part.is_empty()
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}
