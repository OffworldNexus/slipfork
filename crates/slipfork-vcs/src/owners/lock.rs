//! The owner hint a failed step prints for a locked file (`specs/02` §5): the first refused path the
//! step's output names, and the identity the fork lacks to unlock it.

use std::path::{Path, PathBuf};

use super::{OwnedFork, refusal};

/// The owner check a failed step consults: the fork's decision state and the checkout whose paths the
/// output names.
#[derive(Debug, Clone)]
pub struct LockCheck {
    fork: OwnedFork,
    checkout: PathBuf,
}

impl LockCheck {
    /// The check of `fork`, checked out at `checkout`.
    #[must_use]
    pub fn new(fork: OwnedFork, checkout: PathBuf) -> Self {
        Self { fork, checkout }
    }

    /// The first refused path that the output lines name, as its message and its `next:` remedy.
    /// A path the fork may change is skipped, so a retry of a free file never blames its owner.
    #[must_use]
    pub fn hint(&self, lines: &[String]) -> Option<(String, String)> {
        for path in locked_paths(lines, &self.checkout) {
            let verdict = self.fork.decide(&path);
            if verdict.writable {
                continue;
            }
            let message = match verdict.note {
                Some(note) => format!("{path}: {note}"),
                None => format!(
                    "{path} belongs to {}, and this fork does not have that identity",
                    super::phrase(&verdict.owners)
                ),
            };
            let (_, next) = refusal(&[verdict]);
            return Some((message, next));
        }
        None
    }
}

/// Whether one output line reports a locked file: the kernel's read-only or busy answer.
#[must_use]
pub fn mentions_lock(line: &str) -> bool {
    line.contains("Read-only file system") || line.contains("resource busy")
}

/// The root-relative paths a line names under the container's `/project` or the checkout's own
/// absolute path, in the order they appear, each once.
fn locked_paths(lines: &[String], checkout: &Path) -> Vec<String> {
    let host = format!("{}/", checkout.display());
    let mut paths: Vec<String> = Vec::new();
    for line in lines {
        for prefix in ["/project/", host.as_str()] {
            let mut rest = line.as_str();
            while let Some(at) = rest.find(prefix) {
                let tail = &rest[at + prefix.len()..];
                let end = tail
                    .find(|c: char| c.is_whitespace() || "'\"`:,)".contains(c))
                    .unwrap_or(tail.len());
                let path = tail[..end].trim_end_matches('.');
                if !path.is_empty() && !paths.iter().any(|known| known == path) {
                    paths.push(path.to_owned());
                }
                rest = &tail[end..];
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::super::{Baseline, CodeOwners};
    use super::*;

    /// A fork whose parent owns `/pnpm-lock.yaml` for `@acme/platform` and `/docs/*` for `@acme/docs`.
    fn check(identities: &[&str]) -> LockCheck {
        let fork = OwnedFork::new(
            Some(CodeOwners::parse(
                ".github/CODEOWNERS",
                "/pnpm-lock.yaml @acme/platform\n/docs/* @acme/docs\n",
            )),
            identities.iter().map(|id| (*id).to_owned()).collect(),
            Baseline::default(),
        );
        LockCheck::new(fork, PathBuf::from("/host/checkout"))
    }

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn a_busy_lockfile_names_its_owner_and_the_identity_the_fork_lacks() {
        let hint = check(&[]).hint(&lines(&[
            "EBUSY: resource busy or locked, rename '/project/pnpm-lock.yaml.2423' -> '/project/pnpm-lock.yaml'",
        ]));
        assert_eq!(
            hint,
            Some((
                "pnpm-lock.yaml belongs to @acme/platform, and this fork does not have that identity"
                    .to_owned(),
                "stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @acme/platform` themselves"
                    .to_owned(),
            ))
        );
    }

    #[test]
    fn a_held_identity_or_a_free_path_or_no_path_gives_no_hint() {
        let busy = lines(&["touch: /project/pnpm-lock.yaml: Read-only file system"]);
        assert_eq!(check(&["@acme/platform"]).hint(&busy), None);
        assert_eq!(
            check(&[]).hint(&lines(&[
                "touch: /project/README.md: Read-only file system"
            ])),
            None
        );
        assert_eq!(check(&[]).hint(&lines(&["Read-only file system"])), None);
    }

    #[test]
    fn a_host_path_inside_the_checkout_names_the_same_file() {
        let hint = check(&[]).hint(&lines(&[
            "cannot write /host/checkout/pnpm-lock.yaml: Read-only file system",
        ]));
        assert!(hint.is_some_and(|(message, _)| message.starts_with("pnpm-lock.yaml belongs to")));
    }

    #[test]
    fn only_the_two_kernel_refusals_are_locks() {
        assert!(mentions_lock("EBUSY: resource busy or locked"));
        assert!(mentions_lock(
            "sh: cannot create /project/a: Read-only file system"
        ));
        assert!(!mentions_lock("all good"));
    }
}
