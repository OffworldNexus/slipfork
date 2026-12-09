//! The wrappers that can sit between a command and the shell it runs: `env`, `sudo` and `timeout`,
//! with the options each one takes. An option that takes an argument consumes the next word unless
//! the argument is attached to its own word, so the scanner reaches the shell word, and it finds the
//! argument that `env -S` splits again.

/// What the wrapper words at the start of a command reach.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chain {
    /// The index of the shell word, when the wrappers run a shell.
    pub(crate) shell: Option<usize>,
    /// The index of the argument that `env -S` splits again, when the wrappers give one.
    pub(crate) env_split: Option<usize>,
}

/// `env` options that take an argument: `-u NAME`, `-C DIR`, `-a ARG`, `-S STRING`, `-P ALTPATH`.
const ENV_SHORT_ARG: &str = "uCaSP";
const ENV_LONG_ARG: [&str; 4] = ["unset", "chdir", "argv0", "split-string"];

/// `timeout` options that take an argument: `-k DURATION`, `-s SIGNAL`.
const TIMEOUT_SHORT_ARG: &str = "ks";
const TIMEOUT_LONG_ARG: [&str; 2] = ["kill-after", "signal"];

/// `sudo` options that take an argument. `-h host` takes an argument; bare `-h` is help and runs nothing.
const SUDO_SHORT_ARG: &str = "CDghpRrTtUu";
const SUDO_LONG_ARG: [&str; 11] = [
    "close-from",
    "chdir",
    "group",
    "host",
    "prompt",
    "chroot",
    "role",
    "command-timeout",
    "type",
    "other-user",
    "user",
];

/// Walks the wrapper words at the start of `words`. The walk stops at the first word that is
/// neither a wrapper, an option of one, nor a `NAME=value` assignment.
pub(crate) fn walk(words: &[String]) -> Chain {
    let mut chain = Chain::default();
    let mut index = 0;
    while let Some(word) = words.get(index).map(String::as_str) {
        if is_shell(word) {
            chain.shell = Some(index);
            break;
        }
        index += 1;
        match word {
            "exec" | "nohup" | "time" | "command" => {}
            "env" => {
                let env = options(words, index, ENV_SHORT_ARG, &ENV_LONG_ARG, true);
                if env.split.is_some() {
                    chain.env_split = env.split;
                }
                index = env.end;
            }
            "sudo" => index = options(words, index, SUDO_SHORT_ARG, &SUDO_LONG_ARG, false).end,
            "timeout" => {
                let timeout = options(words, index, TIMEOUT_SHORT_ARG, &TIMEOUT_LONG_ARG, false);
                // The duration is the one word after the options.
                index = timeout.end + 1;
            }
            _ if is_assignment(word) => {}
            _ => break,
        }
    }
    chain
}

/// Where a wrapper's options end, and the `env -S` argument when the options give one.
struct Options {
    end: usize,
    split: Option<usize>,
}

/// Skips the options of one wrapper starting at `index`. `short` and `long` name the options that
/// take an argument, `-S` and `--split-string` being the ones whose argument is split again.
/// `assignments` allows `NAME=value` words among the options, as `env` does.
fn options(
    words: &[String],
    mut index: usize,
    short: &str,
    long: &[&str],
    assignments: bool,
) -> Options {
    let mut split = None;
    while let Some(word) = words.get(index).map(String::as_str) {
        if word == "--" {
            return Options {
                end: index + 1,
                split,
            };
        }
        if let Some(letters) = word.strip_prefix('-') {
            let argument = match letters.strip_prefix('-') {
                Some(_) => long_argument(word, long)
                    .map(|(name, attached)| (name == "split-string", attached)),
                None => cluster_argument(letters, short)
                    .map(|(letter, attached)| (letter == 'S', attached)),
            };
            let (is_split, attached) = argument.unwrap_or((false, true));
            if is_split {
                split = Some(if attached { index } else { index + 1 });
            }
            index += if attached { 1 } else { 2 };
        } else if assignments && is_assignment(word) {
            index += 1;
        } else {
            break;
        }
    }
    Options { end: index, split }
}

/// The first option letter of a `-letters` cluster that takes an argument, and whether that
/// argument is attached: the rest of the same word, not the next one.
fn cluster_argument(letters: &str, takes: &str) -> Option<(char, bool)> {
    letters
        .char_indices()
        .find(|&(_, ch)| takes.contains(ch))
        .map(|(pos, ch)| (ch, pos + ch.len_utf8() < letters.len()))
}

/// The name and whether `=value` is attached, for a `--name[=value]` word whose name is in `takes`.
fn long_argument<'a>(word: &'a str, takes: &[&str]) -> Option<(&'a str, bool)> {
    let long = word.strip_prefix("--")?;
    let (name, attached) = long
        .split_once('=')
        .map_or((long, false), |(name, _)| (name, true));
    takes.contains(&name).then_some((name, attached))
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

/// A POSIX-style shell, by basename: `sh`, `/bin/bash`, `dash`, …
fn is_shell(word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or(word);
    matches!(name, "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh")
}

#[cfg(test)]
mod tests {
    use super::{Chain, walk};

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn option_arguments_are_skipped_only_when_they_are_separate_words() {
        assert_eq!(walk(&words("sudo -u u sh")).shell, Some(3));
        assert_eq!(walk(&words("sudo -nu u sh")).shell, Some(3));
        assert_eq!(walk(&words("sudo -uroot sh")).shell, Some(2));
        assert_eq!(walk(&words("sudo --user=u sh")).shell, Some(2));
        assert_eq!(walk(&words("env -u N sh")).shell, Some(3));
        assert_eq!(walk(&words("env -uN sh")).shell, Some(2));
        assert_eq!(walk(&words("env -S printf")).env_split, Some(2));
        assert_eq!(walk(&words("env -iS printf")).env_split, Some(2));
        assert_eq!(walk(&words("env -Sx printf")).env_split, Some(1));
        assert_eq!(walk(&words("env --split-string=x")).env_split, Some(1));
        assert_eq!(
            walk(&words("env -i sh")),
            Chain {
                shell: Some(2),
                env_split: None
            }
        );
        assert_eq!(walk(&words("timeout 5 sh")).shell, Some(2));
        assert_eq!(walk(&words("timeout -k 1 5 sh")).shell, Some(4));
        assert_eq!(walk(&words("timeout -s KILL 5 sh")).shell, Some(4));
        assert_eq!(walk(&words("timeout --signal=KILL 5 sh")).shell, Some(3));
        assert_eq!(
            walk(&words("timeout --kill-after 1 -v 5 sh")).shell,
            Some(5)
        );
        assert_eq!(walk(&words("timeout -sKILL 5 sh")).shell, Some(3));
    }
}
