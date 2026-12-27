//! The checkout preconditions `up` proves before it registers, adopts, or builds anything.
//!
//! A fresh boot needs a Btrfs directory with a readable `Forkfile` that compiles. A moved checkout
//! and a never-registered one must meet the same bar. The facts are read from disk once and judged
//! by one pure function; a refusal is one `error:` line plus one `next:` remedy, and it lands
//! before the ledger is written, the image store is sealed, or a supervisor is spawned.

use std::path::Path;

use slipfork_world::{is_btrfs_path, read_project_forkfile};

use crate::daemon::Failure;
use crate::doctor::storage_remedy_for;
use crate::world::HostEnv;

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
            forkfile: read_project_forkfile(project).map_err(|error| error.to_string()),
        }
    }
}

/// The one refusal for a checkout that fails a precondition a fresh `up` needs, or `None`.
///
/// Checks run in the order a boot would hit them: the directory, its filesystem, then its
/// `Forkfile`. The first failing check is the only one reported, so the user gets one cause. A
/// checkout off Btrfs gets the same Storage remedy `slipfork doctor` prints, from `host`'s mounts.
pub(crate) fn refusal(host: &HostEnv, project: &Path, facts: &CheckoutFacts) -> Option<Failure> {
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
                    "`{shown}` is not on Btrfs\nnext: {}",
                    storage_remedy_for(host, "slipfork up")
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
    match slipfork_forkfile::compile_in(source, project) {
        Ok(_) => None,
        Err(diagnostics) => Some(Failure::new(
            "checkout-forkfile",
            diagnostics.refusal_line(),
        )),
    }
}

/// Proves `project` is a usable checkout before anything is registered or built for it.
pub(crate) fn validate(host: &HostEnv, project: &Path) -> Result<(), Failure> {
    refusal(host, project, &CheckoutFacts::read(project)).map_or(Ok(()), Err)
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use slipfork_image::RegistryCredentials;
    use tempfile::TempDir;

    use super::{CheckoutFacts, refusal, validate};
    use crate::mounts::parse_mount_entries;
    use crate::world::HostEnv;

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

    /// A host whose only consulted value is the mount table parsed from `mountinfo`.
    fn host(mountinfo: &str) -> HostEnv {
        HostEnv {
            exe: PathBuf::from("slipfork"),
            path: Vec::new(),
            runtime_dir: PathBuf::from("/run/user/1000"),
            state_dir: PathBuf::from("/var/tmp/state"),
            mount_table: parse_mount_entries(mountinfo),
            arch: std::env::consts::ARCH,
            uid: 1000,
            gid: 1000,
            resolv_conf: PathBuf::from("/etc/resolv.conf"),
            home: None,
            install_root: PathBuf::from("/"),
            display: false,
            ssh: false,
            color: false,
            opener: None,
            env: BTreeMap::new(),
            config_dir: PathBuf::from("/var/tmp/config"),
            registry_credentials: RegistryCredentials::default(),
            store_override: None,
            drop_fault: None,
        }
    }

    const MISSING_IMAGE: &str =
        "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n";

    /// A checkout whose `Forkfile` names an implicit image with no `./<id>` folder is refused on the
    /// same one-line `Forkfile:L:C` error every boot path prints, and the folder makes it pass.
    #[test]
    fn a_missing_image_folder_is_refused_with_the_one_line_forkfile_error() {
        let dir = checkout(Some(MISSING_IMAGE));
        let Some(failure) = refusal(&host(""), dir.path(), &facts(dir.path(), Ok(true))) else {
            panic!("the missing ./api folder must refuse the checkout");
        };
        assert_eq!(
            message(&failure),
            "Forkfile:3:7: image `api` has no folder `./api`\nnext: create ./api, or name the folder: image api <dir> {"
        );
        fs::create_dir(dir.path().join("api")).expect("create ./api");
        assert!(refusal(&host(""), dir.path(), &facts(dir.path(), Ok(true))).is_none());
    }

    fn message(failure: &super::Failure) -> &str {
        failure.message.as_str()
    }

    #[test]
    fn a_btrfs_checkout_with_a_compiling_forkfile_passes() {
        let dir = checkout(Some(FORKFILE));
        assert!(refusal(&host(""), dir.path(), &facts(dir.path(), Ok(true))).is_none());
    }

    #[test]
    fn a_non_btrfs_checkout_is_refused_with_the_doctor_remedy_for_a_listed_mount() {
        let dir = checkout(Some(FORKFILE));
        let mount = TempDir::new_in("/var/tmp").expect("a writable Btrfs mount point");
        let mountinfo = format!(
            "31 1 7:0 / {} rw - btrfs /dev/loop0 rw\n",
            mount.path().display()
        );
        let failure = refusal(&host(&mountinfo), dir.path(), &facts(dir.path(), Ok(false)))
            .expect("a non-Btrfs checkout is refused");
        assert_eq!(failure.code, "checkout-not-btrfs");
        assert_eq!(
            message(&failure),
            format!(
                "`{}` is not on Btrfs\nnext: cd {}, then run `slipfork up` there",
                dir.path().display(),
                mount.path().display()
            ),
            "one cause line and the doctor's `cd` remedy, exactly"
        );
    }

    #[test]
    fn a_non_btrfs_checkout_with_no_listed_mount_names_the_install_guide() {
        let dir = checkout(Some(FORKFILE));
        let failure = refusal(&host(""), dir.path(), &facts(dir.path(), Ok(false)))
            .expect("a non-Btrfs checkout is refused");
        assert_eq!(failure.code, "checkout-not-btrfs");
        assert_eq!(
            message(&failure),
            format!(
                "`{}` is not on Btrfs\nnext: mount a Btrfs workspace image (Install guide, \"Only on ext4 or XFS\"), then run `slipfork up`",
                dir.path().display()
            )
        );
    }

    #[test]
    fn a_checkout_without_a_forkfile_is_refused_before_any_build() {
        let dir = checkout(None);
        let failure = refusal(&host(""), dir.path(), &facts(dir.path(), Ok(true)))
            .expect("a checkout with no Forkfile is refused");
        assert_eq!(failure.code, "checkout-forkfile");
        assert!(message(&failure).contains("is not readable"), "{failure:?}");
        assert_eq!(message(&failure).matches("next:").count(), 1);
        // A Forkfile that is a link is never read, whatever it points at.
        fs::write(dir.path().join("Forkfile.src"), FORKFILE).expect("write the source");
        std::os::unix::fs::symlink(dir.path().join("Forkfile.src"), dir.path().join("Forkfile"))
            .expect("link the Forkfile");
        assert!(
            CheckoutFacts::read(dir.path()).forkfile.is_err(),
            "a Forkfile that is a link is not read"
        );
    }

    #[test]
    fn a_forkfile_that_does_not_compile_is_refused() {
        let dir = checkout(Some("this is not a forkfile\n"));
        let failure = refusal(&host(""), dir.path(), &facts(dir.path(), Ok(true)))
            .expect("a broken Forkfile is refused");
        assert_eq!(failure.code, "checkout-forkfile");
        assert_eq!(
            message(&failure),
            "Forkfile:1:1: missing `# forkfile: 0.1` header\nnext: add `# forkfile: 0.1` as line 1",
            "{failure:?}"
        );
    }

    #[test]
    fn a_missing_checkout_is_refused_as_not_a_directory() {
        let dir = checkout(None);
        let gone = dir.path().join("gone");
        let failure = refusal(&host(""), &gone, &facts(&gone, Err("not found".to_owned())))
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
            &host(""),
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
        let failure = validate(&host(""), &gone).expect_err("a path that is not there is refused");
        assert_eq!(failure.code, "checkout-missing");
    }
}
