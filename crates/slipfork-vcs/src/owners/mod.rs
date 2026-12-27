//! The one `CODEOWNERS` parser and matcher (`specs/03` §7.7).
//!
//! It reads plain text and answers which owners a path has, the way GitHub does: the last matching
//! line wins, and a line with no owner frees its path. Nothing here reads the environment or the
//! ledger. The caller chooses the root to read from. The checkout's file list lives in [`listing`].

mod fork;
mod listing;
mod lock;
mod named;
mod pattern;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

pub use fork::{Baseline, OwnedFork, Verdict, phrase, refusal};
pub use listing::CheckoutListing;
pub use lock::{LockCheck, mentions_lock};
pub use pattern::OwnerPattern;

/// Where GitHub looks for `CODEOWNERS`, in the order it takes the first file it finds.
const LOCATIONS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// One valid line: its 1-based number, the pattern as written, and its owners (none frees the path).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    pattern: OwnerPattern,
    owners: Vec<String>,
    line: usize,
    text: String,
}

/// The rule that decides one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Governing {
    /// The 1-based line of the rule.
    pub line: usize,
    /// The pattern as written on that line.
    pub pattern: String,
    /// The line's owners; empty when the line frees the path.
    pub owners: Vec<String>,
}

/// A pattern with no wildcard, and the one root-relative path it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiteralPath {
    /// The path with `/` separators and no trailing slash.
    pub path: String,
    /// Whether the pattern is anchored at the root; an unanchored name matches at any depth.
    pub anchored: bool,
    /// Whether the pattern was written as a folder, with a trailing slash.
    pub folder: bool,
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
            let Some(pattern_text) = fields.next() else {
                continue;
            };
            let owners: Vec<String> = fields.map(str::to_owned).collect();
            match OwnerPattern::parse(pattern_text) {
                Some(pattern) if owners.iter().all(|owner| is_identity(owner)) => {
                    rules.push(Rule {
                        pattern,
                        owners,
                        line: index + 1,
                        text: pattern_text.to_owned(),
                    });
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

    /// The rule that decides `file`: the last valid line matching it, whose owners may be none.
    #[must_use]
    pub fn governing(&self, file: &str) -> Option<Governing> {
        self.rules
            .iter()
            .rev()
            .find(|rule| rule.pattern.matches(file))
            .map(|rule| Governing {
                line: rule.line,
                pattern: rule.text.clone(),
                owners: rule.owners.clone(),
            })
    }

    /// Whether the valid line numbered `line` matches `file`, even when a later line overrides it.
    #[must_use]
    pub fn line_matches(&self, line: usize, file: &str) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.line == line && rule.pattern.matches(file))
    }

    /// The pattern as written on the valid line numbered `line`.
    #[must_use]
    pub fn pattern_at(&self, line: usize) -> Option<&str> {
        self.rules
            .iter()
            .find(|rule| rule.line == line)
            .map(|rule| rule.text.as_str())
    }

    /// Whether a fork that holds `identities` may change `file`: no line gives it an owner, or one
    /// of its owners is held.
    #[must_use]
    pub fn may_change(&self, file: &str, identities: &[String]) -> bool {
        match self.governing(file) {
            Some(governing) if !governing.owners.is_empty() => holds(&governing.owners, identities),
            _ => true,
        }
    }

    /// Every wildcard-free pattern as the path it names, each listed once.
    #[must_use]
    pub fn literal_paths(&self) -> Vec<LiteralPath> {
        let mut seen = BTreeSet::new();
        self.rules
            .iter()
            .filter_map(|rule| {
                let (path, anchored) = rule.pattern.literal()?;
                (!path.is_empty()).then_some(LiteralPath {
                    path,
                    anchored,
                    folder: rule.pattern.names_folder(),
                })
            })
            .filter(|literal| seen.insert((literal.path.clone(), literal.anchored, literal.folder)))
            .collect()
    }

    /// The `CODEOWNERS` places GitHub reads before the one in use, in its order.
    #[must_use]
    pub fn earlier_locations(&self) -> Vec<&'static str> {
        LOCATIONS
            .iter()
            .position(|location| *location == self.path)
            .map_or_else(Vec::new, |index| LOCATIONS[..index].to_vec())
    }

    /// The root-relative paths a plan checks for presence: the anchored literal paths, the
    /// `CODEOWNERS` places before the one in use, and that file itself.
    #[must_use]
    pub fn probe_paths(&self) -> Vec<String> {
        let mut paths: BTreeSet<String> = self
            .literal_paths()
            .into_iter()
            .filter(|literal| literal.anchored)
            .map(|literal| literal.path)
            .collect();
        paths.extend(self.earlier_locations().into_iter().map(str::to_owned));
        paths.insert(self.path.clone());
        paths.into_iter().collect()
    }
}

/// Whether one of `owners` is one of `identities`, compared case-insensitively.
fn holds(owners: &[String], identities: &[String]) -> bool {
    owners.iter().any(|owner| {
        identities
            .iter()
            .any(|identity| identity.eq_ignore_ascii_case(owner))
    })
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
