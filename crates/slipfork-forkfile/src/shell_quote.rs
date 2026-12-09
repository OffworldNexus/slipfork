//! The shell quoting context of each `$env.KEY` site, and how each site is lowered.
//!
//! A live site lowers to a reference that the shell expands as exactly one word. The scanner follows
//! the command as written. Inside the quoted script of `sh -c "…"` (or `'…'`, `bash -lc "…"`, …) it
//! also follows that script, so the reference is quoted for the shell that finally expands it: the
//! outer shell only unescapes the script text, and the inner shell expands the reference inside its
//! quotes.
//!
//! Two kinds of site are not lowered. A backslash right before the `$` (outside single quotes) makes
//! the site plain shell text: it stays as written and binds no pod entry. An argument of `env -S` is
//! split again by `env`, so a site there cannot be one word: the checker refuses it.

use crate::expr::{CommandPart, EnvRefs, LiveEnvRef};
use crate::shell_wrappers::walk;
use crate::span::Span;

/// The quote a shell scanner is inside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Quote {
    /// Outside quotes.
    #[default]
    Bare,
    /// Inside `'…'`, where no character is special.
    Single,
    /// Inside `"…"`, where `\` escapes `$`, `` ` ``, `"`, `\` and newline.
    Double,
}

/// One shell's quoting state: the open quote and whether a backslash escape is pending.
#[derive(Debug, Clone, Copy, Default)]
struct Scanner {
    quote: Quote,
    escaped: bool,
}

impl Scanner {
    /// Advances past one verbatim character.
    fn feed(&mut self, ch: char) {
        match (self.quote, self.escaped) {
            (Quote::Single, _) => {
                if ch == '\'' {
                    self.quote = Quote::Bare;
                }
            }
            (_, true) => self.escaped = false,
            (_, false) if ch == '\\' => self.escaped = true,
            (Quote::Bare, false) => match ch {
                '\'' => self.quote = Quote::Single,
                '"' => self.quote = Quote::Double,
                _ => {}
            },
            (Quote::Double, false) => {
                if ch == '"' {
                    self.quote = Quote::Bare;
                }
            }
        }
    }
}

/// The bare words of one shell level: the completed words since the last separator, and the word
/// being built.
#[derive(Debug, Default)]
struct Words {
    done: Vec<String>,
    current: String,
}

impl Words {
    /// Advances over one bare character: whitespace ends the word, and a command separator also
    /// starts a new command.
    fn bare(&mut self, ch: char) {
        match ch {
            '\n' | ';' | '&' | '|' | '(' | ')' => {
                self.end();
                self.done.clear();
            }
            _ if ch.is_whitespace() => self.end(),
            _ => self.current.push(ch),
        }
    }

    fn end(&mut self) {
        if !self.current.is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
    }

    /// The words so far with the word being built last, even when it is empty: the word a site
    /// at this position belongs to.
    fn pending(&self) -> Vec<String> {
        let mut words = self.done.clone();
        words.push(self.current.clone());
        words
    }
}

/// The script inside an open `sh -c "…"` argument, with its own quoting and words.
#[derive(Debug, Default)]
struct Nested {
    scanner: Scanner,
    words: Words,
}

/// The quoting state of one command as written, plus the nested script while the command is inside
/// the quoted argument of a `sh -c`-style call.
#[derive(Debug, Default)]
pub(crate) struct ShellScan {
    /// The command as written.
    outer: Scanner,
    /// The command's bare words.
    words: Words,
    /// The script inside the open `sh -c "…"` / `'…'` argument, when there is one.
    nested: Option<Nested>,
}

/// How one `$env.KEY` site is lowered.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Site {
    /// A reference the shell expands as exactly one word.
    Live(String),
    /// Escaped: the shell reads the site as plain text, so it stays as written.
    Literal,
    /// An argument of `env -S`, which `env` splits again: refused at check time.
    EnvSplit,
}

/// A site that cannot be lowered, with the key it names.
#[derive(Debug)]
pub(crate) struct Refused {
    pub(crate) key: String,
    pub(crate) span: Span,
}

/// A command lowered for the shell: its text, the keys its live sites bind once in first-use order,
/// every live site with its span in source order, and the sites the checker refuses.
#[derive(Debug, Default)]
pub(crate) struct Lowered {
    pub(crate) text: String,
    pub(crate) keys: Vec<String>,
    pub(crate) live: Vec<LiveEnvRef>,
    pub(crate) refused: Vec<Refused>,
}

/// Lowers the parts of one command: the single owner of `$env.KEY` site lowering.
pub(crate) fn lower(parts: &[CommandPart]) -> Lowered {
    let mut lowered = Lowered::default();
    let mut scan = ShellScan::default();
    for part in parts {
        match part {
            CommandPart::Text(verbatim) => push_verbatim(&mut scan, &mut lowered.text, verbatim),
            CommandPart::Port => push_verbatim(&mut scan, &mut lowered.text, "$port"),
            CommandPart::Prop { id, prop, .. } => {
                push_verbatim(&mut scan, &mut lowered.text, &format!("${id}.{prop}"));
            }
            CommandPart::Env { key, span } => match scan.site(key) {
                Site::Live(reference) => {
                    lowered.text.push_str(&reference);
                    lowered.live.push(LiveEnvRef {
                        key: key.clone(),
                        span: *span,
                    });
                    if !lowered.keys.contains(key) {
                        lowered.keys.push(key.clone());
                    }
                }
                Site::Literal => {
                    push_verbatim(&mut scan, &mut lowered.text, &format!("$env.{key}"));
                }
                Site::EnvSplit => {
                    lowered.refused.push(Refused {
                        key: key.clone(),
                        span: *span,
                    });
                    push_verbatim(&mut scan, &mut lowered.text, &format!("$env.{key}"));
                }
            },
        }
    }
    lowered
}

/// Appends verbatim text, advancing the scanner over each character.
fn push_verbatim(scan: &mut ShellScan, out: &mut String, text: &str) {
    for ch in text.chars() {
        scan.feed(ch);
        out.push(ch);
    }
}

impl ShellScan {
    /// Advances past one verbatim character of the command.
    pub(crate) fn feed(&mut self, ch: char) {
        if self.nested.is_some() {
            self.feed_nested(ch);
        } else {
            self.feed_command(ch);
        }
    }

    /// Classifies the `$env.KEY` site at the current position. A live site renders its reference,
    /// and the caller feeds the text of the other kinds as verbatim.
    pub(crate) fn site(&mut self, key: &str) -> Site {
        let escaped = self.outer.escaped
            || self
                .nested
                .as_ref()
                .is_some_and(|nested| nested.scanner.escaped);
        if escaped {
            return Site::Literal;
        }
        if self.env_split() {
            return Site::EnvSplit;
        }
        Site::Live(self.reference(key))
    }

    /// Renders the reference for a live site at the current position.
    fn reference(&mut self, key: &str) -> String {
        let name = EnvRefs::pod_name(key);
        match self.nested.as_mut() {
            Some(nested) => {
                if nested.scanner.quote == Quote::Bare {
                    nested.words.current.push('$');
                }
                encode(self.outer.quote, &direct(nested.scanner.quote, &name))
            }
            None => {
                if self.outer.quote == Quote::Bare {
                    self.words.current.push('$');
                }
                direct(self.outer.quote, &name)
            }
        }
    }

    /// Whether the site's word is an argument that `env -S` splits again.
    fn env_split(&self) -> bool {
        let pending = match &self.nested {
            Some(nested) => nested.words.pending(),
            None => self.words.pending(),
        };
        walk(&pending).env_split == Some(pending.len() - 1)
    }

    fn feed_command(&mut self, ch: char) {
        if self.outer.quote == Quote::Bare
            && !self.outer.escaped
            && matches!(ch, '\'' | '"')
            && self.words.current.is_empty()
            && invokes_shell_c(&self.words.done)
        {
            // A quote that starts a word right after `sh -c` opens the script.
            self.nested = Some(Nested::default());
        }
        track(&mut self.words, self.outer, ch);
        self.outer.feed(ch);
    }

    /// Feeds one character of the quoted script. The outer shell removes one level of quoting
    /// first, so the script sees the unescaped text.
    fn feed_nested(&mut self, ch: char) {
        let before = self.outer;
        self.outer.feed(ch);
        if self.outer.quote == Quote::Bare {
            // The quote that closes the `sh -c` argument ends the script.
            self.nested = None;
            return;
        }
        match (before.quote, before.escaped, ch) {
            (Quote::Double, false, '\\') => {}
            (Quote::Double, true, '\n') => {}
            (Quote::Double, true, '$' | '`' | '"' | '\\') => self.feed_nested_char(ch),
            (Quote::Double, true, _) => {
                // Any other `\x` keeps both characters.
                self.feed_nested_char('\\');
                self.feed_nested_char(ch);
            }
            _ => self.feed_nested_char(ch),
        }
    }

    fn feed_nested_char(&mut self, ch: char) {
        if let Some(nested) = self.nested.as_mut() {
            let before = nested.scanner;
            nested.scanner.feed(ch);
            track(&mut nested.words, before, ch);
        }
    }
}

/// Advances one level's word state over `ch`, read with the scanner state `before` it.
fn track(words: &mut Words, before: Scanner, ch: char) {
    match before.quote {
        Quote::Bare if before.escaped => words.current.push(ch),
        Quote::Bare => words.bare(ch),
        Quote::Single | Quote::Double => {}
    }
}

/// The reference a site expands to in `quote` context, closing and reopening quotes as needed.
fn direct(quote: Quote, name: &str) -> String {
    match quote {
        Quote::Bare => format!("\"${{{name}}}\""),
        Quote::Double => format!("${{{name}}}"),
        Quote::Single => format!("'\"${{{name}}}\"'"),
    }
}

/// Quotes `text` for the outer shell's `quote` context so the outer shell hands it over unchanged.
fn encode(quote: Quote, text: &str) -> String {
    match quote {
        Quote::Double => {
            let mut out = String::with_capacity(text.len() + 4);
            for ch in text.chars() {
                if matches!(ch, '\\' | '"' | '$' | '`') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        }
        Quote::Single => text.replace('\'', r"'\''"),
        Quote::Bare => text.to_owned(),
    }
}

/// Whether the command words end in `[wrappers…] <shell> [-flag…] -<letters>c`, the shape of
/// `sh -c`. Wrappers run the shell without changing its arguments.
fn invokes_shell_c(words: &[String]) -> bool {
    let Some((flag, head)) = words.split_last() else {
        return false;
    };
    if !is_c_flag(flag) {
        return false;
    }
    let Some(shell) = walk(head).shell else {
        return false;
    };
    head[shell + 1..].iter().all(|flag| flag.starts_with('-'))
}

/// `-c`, `-lc`, `-ec`, … : a dash, then letters ending in `c`.
fn is_c_flag(word: &str) -> bool {
    word.strip_prefix('-').is_some_and(|letters| {
        letters.ends_with('c') && letters.chars().all(|ch| ch.is_ascii_alphabetic())
    })
}

#[cfg(test)]
mod tests {
    use super::{Quote, ShellScan};

    #[test]
    fn shell_scan_tracks_the_quote_of_a_site() {
        let mut scan = ShellScan::default();
        for ch in "echo 'a' \"b".chars() {
            scan.feed(ch);
        }
        assert_eq!(scan.outer.quote, Quote::Double);
        assert_eq!(scan.reference("K"), "${SLIPFORK_ENV_K}");
    }
}
