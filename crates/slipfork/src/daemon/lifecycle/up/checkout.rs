//! The checkout preconditions `up` proves before it registers, adopts, or builds anything.
//!
//! A fresh boot needs a Btrfs directory with a readable `Forkfile` that compiles. A moved checkout
//! and a never-registered one must meet the same bar. The facts are read from disk once and judged
//! by one pure function; a refusal is one `error:` line plus one `next:` remedy, and it lands
//! before the ledger is written, the image store is sealed, or a supervisor is spawned.

use std::fs;
use std::path::Path;

use slipfork_world::is_btrfs_path;

use crate::daemon::Failure;

/// What disk says about one checkout, read once by [`CheckoutFacts::read`].
#[derive(Debug)]
pub(crate) struct CheckoutFacts {
    /// Whether the checkout path names a directory.
    pub(crate) is_dir: bool,
    /// `Ok(true)` on Btrfs, `Ok(false)` on any other filesystem, `Err` when the probe itself failed.
    pub(crate) btrfs: Result<bool, String>,
    /// The `Forkfile` source, or the read error's text.
    pub(crate) forkfile: Result<String, String>,
}

impl CheckoutFacts {
    /// Reads the three facts from disk. Nothing is written.
    pub(crate) fn read(project: &Path) -> Self {
        Self {
            is_dir: project.is_dir(),
            btrfs: is_btrfs_path(project)
                .map_err(|error| first_line(&error.to_string()).to_owned()),
            forkfile: fs::read_to_string(project.join("Forkfile"))
                .map_err(|error| error.to_string()),
        }
    }
}

/// The one refusal for a checkout that fails a precondition a fresh `up` needs, or `None`.
///
/// Checks run in the order a boot would hit them: the directory, its filesystem, then its
/// `Forkfile`. The first failing check is the only one reported, so the user gets one cause.
pub(crate) fn refusal(project: &Path, facts: &CheckoutFacts) -> Option<Failure> {
    let shown = project.display();
    if !facts.is_dir {
        return Some(Failure::new(
            "checkout-missing",
            format!(
                "`{shown}` is not a directory\nnext: restore the checkout at `{shown}`, then run `slipfork up` there"
            ),
        ));
    }
    match &facts.btrfs {
        Ok(true) => {}
        Ok(false) => {
            return Some(Failure::new(
                "checkout-not-btrfs",
                format!(
                    "`{shown}` is not on Btrfs\nnext: move the project onto a Btrfs filesystem, e.g. under ~/, then run `slipfork up` there"
                ),
            ));
        }
        Err(cause) => {
            return Some(Failure::new(
                "checkout-unreadable",
                format!(
                    "cannot read `{shown}`: {cause}\nnext: make `{shown}` readable, then run `slipfork up` again"
                ),
            ));
        }
    }
    let forkfile = project.join("Forkfile");
    let source = match &facts.forkfile {
        Ok(source) => source,
        Err(cause) => {
            return Some(Failure::new(
                "checkout-forkfile",
                format!(
                    "`{}` is not readable: {cause}\nnext: add a Forkfile at `{shown}`, then run `slipfork up` again",
                    forkfile.display()
                ),
            ));
        }
    };
    match slipfork_forkfile::compile(source) {
        Ok(_) => None,
        Err(diagnostics) => {
            let cause = diagnostics
                .first()
                .map_or("invalid Forkfile", |item| first_line(&item.message));
            Some(Failure::new(
                "checkout-forkfile",
                format!(
                    "`{}` does not compile: {cause}\nnext: fix that Forkfile, then run `slipfork up` again",
                    forkfile.display()
                ),
            ))
        }
    }
}

/// Proves `project` is a usable checkout before anything is registered or built for it.
pub(crate) fn validate(project: &Path) -> Result<(), Failure> {
    refusal(project, &CheckoutFacts::read(project)).map_or(Ok(()), Err)
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;

    use super::{CheckoutFacts, refusal, validate};

    const FORKFILE: &str = "# forkfile: 0.1\n\nimage box from python:3.13-slim {\n  service web {\n    port 8101\n    route /\n    run: python3 -m http.server 8101\n  }\n}\n";

    /// Facts for a real directory: the `Forkfile` is read from disk, the filesystem is injected.
    fn facts(project: &Path, btrfs: Result<bool, String>) -> CheckoutFacts {
        CheckoutFacts {
            is_dir: project.is_dir(),
            btrfs,
            forkfile: fs::read_to_string(project.join("Forkfile")).map_err(|e| e.to_string()),
        }
    }

    fn checkout(forkfile: Option<&str>) -> TempDir {
        let dir = TempDir::new_in("/var/tmp").expect("disk-backed checkout");
        if let Some(source) = forkfile {
            fs::write(dir.path().join("Forkfile"), source).expect("write the Forkfile");
        }
        dir
    }

    fn message(failure: &super::Failure) -> &str {
        failure.message.as_str()
    }

    #[test]
    fn a_btrfs_checkout_with_a_compiling_forkfile_passes() {
        let dir = checkout(Some(FORKFILE));
        assert!(refusal(dir.path(), &facts(dir.path(), Ok(true))).is_none());
    }

    #[test]
    fn a_non_btrfs_checkout_is_refused_with_one_cause_and_one_remedy() {
        let dir = checkout(Some(FORKFILE));
        let failure = refusal(dir.path(), &facts(dir.path(), Ok(false)))
            .expect("a non-Btrfs checkout is refused");
        assert_eq!(failure.code, "checkout-not-btrfs");
        let text = message(&failure);
        assert_eq!(
            text.lines().next(),
            Some(format!("`{}` is not on Btrfs", dir.path().display()).as_str()),
            "the first line names the path and the cause: {text}"
        );
        assert_eq!(text.matches("next:").count(), 1, "{text}");
        assert!(
            !text.contains("restart"),
            "a precondition never points at the daemon: {text}"
        );
    }

    #[test]
    fn a_checkout_without_a_forkfile_is_refused_before_any_build() {
        let dir = checkout(None);
        let failure = refusal(dir.path(), &facts(dir.path(), Ok(true)))
            .expect("a checkout with no Forkfile is refused");
        assert_eq!(failure.code, "checkout-forkfile");
        assert!(message(&failure).contains("is not readable"), "{failure:?}");
        assert_eq!(message(&failure).matches("next:").count(), 1);
    }

    #[test]
    fn a_forkfile_that_does_not_compile_is_refused() {
        let dir = checkout(Some("this is not a forkfile\n"));
        let failure = refusal(dir.path(), &facts(dir.path(), Ok(true)))
            .expect("a broken Forkfile is refused");
        assert_eq!(failure.code, "checkout-forkfile");
        assert!(
            message(&failure).contains("does not compile"),
            "{failure:?}"
        );
    }

    #[test]
    fn a_missing_checkout_is_refused_as_not_a_directory() {
        let dir = checkout(None);
        let gone = dir.path().join("gone");
        let failure = refusal(&gone, &facts(&gone, Err("not found".to_owned())))
            .expect("a missing checkout is refused");
        assert_eq!(failure.code, "checkout-missing");
        assert!(
            message(&failure).contains("is not a directory"),
            "{failure:?}"
        );
    }

    #[test]
    fn an_unreadable_filesystem_names_the_probe_cause() {
        let dir = checkout(Some(FORKFILE));
        let failure = refusal(
            dir.path(),
            &facts(
                dir.path(),
                Err("Permission denied (os error 13)".to_owned()),
            ),
        )
        .expect("an unprobeable checkout is refused");
        assert_eq!(failure.code, "checkout-unreadable");
        assert!(
            message(&failure).contains("Permission denied"),
            "{failure:?}"
        );
    }

    #[test]
    fn validate_refuses_a_missing_path_from_disk_alone() {
        let dir = checkout(None);
        let gone = dir.path().join("gone");
        let failure = validate(&gone).expect_err("a path that is not there is refused");
        assert_eq!(failure.code, "checkout-missing");
    }
}
