//! One `CODEOWNERS` pattern and how it matches (`specs/03` §7.7).
//!
//! A pattern with no slash before its end matches at any depth. A pattern with a slash is anchored
//! at the root. A trailing slash names folders only, and a final name with no wildcard covers every
//! path under the folder it matches. `**` spans any number of folders; `*` and `?` never cross a
//! slash. Matching is case-sensitive.

/// A parsed pattern, as the path components it must match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerPattern {
    /// The components to match, with `**` for any number of them. An unanchored pattern starts with `**`.
    segments: Vec<String>,
    /// A trailing slash: the pattern names a folder, never a file of that name.
    folder_only: bool,
    /// The final component has no wildcard, so a folder it matches covers everything under it.
    literal_last: bool,
    /// The pattern is written with a wildcard (`*`, `?` or `**`), so it names no single path.
    wildcard: bool,
}

impl OwnerPattern {
    /// Parses one pattern token, or `None` for the forms GitHub skips: `!` negation, `[ ]` ranges,
    /// and an escaped `\#`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if text.contains(['!', '[', ']', '\\']) {
            return None;
        }
        let folder_only = text.ends_with('/');
        let trimmed = text.trim_end_matches('/');
        let wildcard = trimmed.contains(['*', '?']);
        let anchored = trimmed.contains('/');
        let mut segments: Vec<String> = trimmed
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        if segments.is_empty() {
            return None;
        }
        if !anchored {
            segments.insert(0, "**".to_owned());
        }
        let literal_last = segments
            .last()
            .is_some_and(|last| last != "**" && !last.contains(['*', '?']));
        Some(Self {
            segments,
            folder_only,
            literal_last,
            wildcard,
        })
    }

    /// Whether this pattern covers `file`, a `/`-separated path relative to the root.
    #[must_use]
    pub fn matches(&self, file: &str) -> bool {
        let parts: Vec<&str> = file.split('/').filter(|part| !part.is_empty()).collect();
        if !self.folder_only && segments_match(&self.segments, &parts) {
            return true;
        }
        (self.folder_only || self.literal_last)
            && (1..parts.len()).any(|depth| segments_match(&self.segments, &parts[..depth]))
    }

    /// The one path a wildcard-free pattern names, and whether it is anchored at the root. `None`
    /// for a pattern with a wildcard, which names no single path.
    #[must_use]
    pub fn literal(&self) -> Option<(String, bool)> {
        if self.wildcard {
            return None;
        }
        let anchored = self
            .segments
            .first()
            .is_some_and(|first| first.as_str() != "**");
        let path = self
            .segments
            .iter()
            .filter(|part| part.as_str() != "**")
            .cloned()
            .collect::<Vec<String>>()
            .join("/");
        Some((path, anchored))
    }

    /// Whether the pattern was written with a trailing slash, so it names a folder.
    #[must_use]
    pub const fn names_folder(&self) -> bool {
        self.folder_only
    }
}

/// Matches whole path components, where `**` absorbs zero or more of them.
fn segments_match(pattern: &[String], parts: &[&str]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((head, rest)) if head == "**" => {
            (0..=parts.len()).any(|skip| segments_match(rest, &parts[skip..]))
        }
        Some((head, rest)) => parts.split_first().is_some_and(|(first, tail)| {
            let head: Vec<char> = head.chars().collect();
            let first: Vec<char> = first.chars().collect();
            wildcard(&head, &first) && segments_match(rest, tail)
        }),
    }
}

/// Matches one component: `*` is any run of characters, `?` is one character.
fn wildcard(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((&'*', rest)) => (0..=text.len()).any(|skip| wildcard(rest, &text[skip..])),
        Some((&'?', rest)) => text
            .split_first()
            .is_some_and(|(_, tail)| wildcard(rest, tail)),
        Some((literal, rest)) => text
            .split_first()
            .is_some_and(|(first, tail)| first == literal && wildcard(rest, tail)),
    }
}
