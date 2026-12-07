//! The shell quoting context of each `$env.KEY` site.
//!
//! A site lowers to a reference that the shell expands as exactly one word. The scanner follows the
//! command as written. Inside the quoted script of `sh -c "…"` (or `'…'`, `bash -lc "…"`, …) it also
//! follows that script, so the reference is quoted for the shell that finally expands it: the outer
//! shell only unescapes the script text, and the inner shell expands the reference inside its quotes.

use crate::expr::EnvRefs;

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

/// The quoting state of one command as written, plus the nested script while the command is inside
/// the quoted argument of a `sh -c`-style call.
#[derive(Debug, Default)]
pub(crate) struct ShellScan {
    /// The command as written.
    outer: Scanner,
    /// The script inside the open `sh -c "…"` / `'…'` argument, when there is one.
    script: Option<Scanner>,
    /// Bare command words since the last separator, for recognising a `sh -c` call.
    words: Vec<String>,
    /// The bare word being built.
    word: String,
}

impl ShellScan {
    /// Advances past one verbatim character of the command.
    pub(crate) fn feed(&mut self, ch: char) {
        if self.script.is_some() {
            self.feed_script(ch);
        } else {
            self.feed_command(ch);
        }
    }

    /// Renders the reference for a `$env.KEY` site at the current position.
    pub(crate) fn reference(&mut self, key: &str) -> String {
        let name = EnvRefs::pod_name(key);
        let reference = match self.script {
            Some(script) => encode(self.outer.quote, &direct(script.quote, &name)),
            None => direct(self.outer.quote, &name),
        };
        // A site is one token: a pending escape ends before it, and bare text continues its word.
        self.outer.escaped = false;
        if let Some(script) = self.script.as_mut() {
            script.escaped = false;
        }
        if self.outer.quote == Quote::Bare {
            self.word.push('$');
        }
        reference
    }

    fn feed_command(&mut self, ch: char) {
        match self.outer.quote {
            Quote::Bare if self.outer.escaped => self.word.push(ch),
            Quote::Bare => self.feed_bare(ch),
            Quote::Single | Quote::Double => {}
        }
        self.outer.feed(ch);
    }

    fn feed_bare(&mut self, ch: char) {
        match ch {
            '\'' | '"' => {
                // A quote that starts a word right after `sh -c` opens the script.
                if self.word.is_empty() && invokes_shell_c(&self.words) {
                    self.script = Some(Scanner::default());
                }
                self.word.push(ch);
            }
            '\n' | ';' | '&' | '|' | '(' | ')' => {
                self.end_word();
                self.words.clear();
            }
            _ if ch.is_whitespace() => self.end_word(),
            _ => self.word.push(ch),
        }
    }

    fn end_word(&mut self) {
        if !self.word.is_empty() {
            self.words.push(std::mem::take(&mut self.word));
        }
    }

    /// Feeds one character of the quoted script. The outer shell removes one level of quoting
    /// first, so the script sees the unescaped text.
    fn feed_script(&mut self, ch: char) {
        let before = self.outer;
        self.outer.feed(ch);
        if self.outer.quote == Quote::Bare {
            // The quote that closes the `sh -c` argument ends the script.
            self.script = None;
            return;
        }
        match (before.quote, before.escaped, ch) {
            (Quote::Double, false, '\\') => {}
            (Quote::Double, true, '\n') => {}
            (Quote::Double, true, '$' | '`' | '"' | '\\') => self.feed_script_char(ch),
            (Quote::Double, true, _) => {
                // Any other `\x` keeps both characters.
                self.feed_script_char('\\');
                self.feed_script_char(ch);
            }
            _ => self.feed_script_char(ch),
        }
    }

    fn feed_script_char(&mut self, ch: char) {
        if let Some(script) = self.script.as_mut() {
            script.feed(ch);
        }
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
    let Some(shell) = shell_word_index(head) else {
        return false;
    };
    head[shell + 1..].iter().all(|flag| flag.starts_with('-'))
}

/// The index of the shell word in `head`, after leading wrapper words: `exec`, `nohup`, `time`,
/// `command`, `env [-flag|NAME=value]…`, `sudo [-flag]…`, `timeout [-flag]… <duration>`, and bare
/// `NAME=value` assignments. Any other word before the shell means the shell is not run here.
fn shell_word_index(head: &[String]) -> Option<usize> {
    let mut index = 0;
    loop {
        let word = head.get(index)?.as_str();
        if is_shell(word) {
            return Some(index);
        }
        index += 1;
        match word {
            "exec" | "nohup" | "time" | "command" => {}
            "env" => index = skip_words(head, index, |w| w.starts_with('-') || is_assignment(w)),
            "sudo" => index = skip_words(head, index, |w| w.starts_with('-')),
            "timeout" => index = skip_words(head, index, |w| w.starts_with('-')) + 1,
            _ if is_assignment(word) => {}
            _ => return None,
        }
    }
}

/// The first index at or after `index` whose word is not `skipped`.
fn skip_words(head: &[String], mut index: usize, skipped: impl Fn(&str) -> bool) -> usize {
    while head.get(index).is_some_and(|word| skipped(word.as_str())) {
        index += 1;
    }
    index
}

/// `NAME=value`, where `NAME` is a shell identifier.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// `-c`, `-lc`, `-ec`, … : a dash, then letters ending in `c`.
fn is_c_flag(word: &str) -> bool {
    word.strip_prefix('-').is_some_and(|letters| {
        letters.ends_with('c') && letters.chars().all(|ch| ch.is_ascii_alphabetic())
    })
}

/// A POSIX-style shell, by basename: `sh`, `/bin/bash`, `dash`, …
fn is_shell(word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or(word);
    matches!(name, "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh")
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
