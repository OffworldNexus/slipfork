//! Doctor rows built from injected host facts.
//!
//! [`Doctor::probe`] reads only the [`HostEnv`] it is given: `PATH`, the mount table, the runtime
//! and state directories, and the host probe methods the composition root defines in
//! `compose/host_probes.rs`. It decides what each fact means and what the reader should do next;
//! it never spawns a process or touches `/proc` or `/sys` itself. The renderer never probes.

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use slipfork_world::{ForkLedger, checkout_chain};

use super::Check;
use super::limits;
use super::remedy::storage_remedy;
use super::workspace::{BtrfsMounts, cwd_fstype, shorten};
use crate::daemon::store_choice::{StoreChoice, choose, unusable_message};
use crate::world::HostEnv;

/// One styled fragment of a doctor row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// A filesystem path.
    Path(String),
    /// Secondary prose.
    Meta(String),
    /// A bold label.
    Bold(String),
    /// A primary URL.
    Url(String),
    /// A healthy state word.
    Ok(String),
    /// A failed state word.
    Bad(String),
    /// A near-limit state word: the row still works, but a reader should look.
    Warn(String),
}

impl Part {
    /// The plain text this fragment contributes to `--json`.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Path(text)
            | Self::Meta(text)
            | Self::Bold(text)
            | Self::Url(text)
            | Self::Ok(text)
            | Self::Bad(text)
            | Self::Warn(text) => text,
        }
    }

    /// The same fragment under the shipped palette.
    #[must_use]
    pub fn render(&self, palette: &crate::ui::report::Palette) -> String {
        match self {
            Self::Path(text) => palette.path(text),
            Self::Meta(text) => palette.meta(text),
            Self::Bold(text) => palette.label(text),
            Self::Url(text) => palette.url(text),
            Self::Ok(text) => palette.status(text),
            Self::Bad(text) => palette.error(text),
            Self::Warn(text) => palette.warn(text),
        }
    }
}

/// The resolved host verdict for the five host requirements, plus the writable Btrfs mounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doctor {
    /// `Storage` row.
    pub storage: Check,
    /// `Containers` row.
    pub containers: Check,
    /// `Daemon` row.
    pub daemon: Check,
    /// `Domains` row.
    pub domains: Check,
    /// `Process limits` row: three levels, and only `✗` counts toward the verdict.
    pub limits: Check,
    /// The writable Btrfs mounts on this machine, printed under the Storage row.
    pub(crate) mounts: BtrfsMounts,
}

impl Doctor {
    /// Reads the injected host facts once and turns them into the five rows; the writable Btrfs
    /// mounts are the mount table filtered by [`HostEnv::can_write`].
    #[must_use]
    pub fn probe(host: &HostEnv, cwd: &Path) -> Self {
        let mounts = BtrfsMounts::select(&host.mount_table, HostEnv::can_write);
        let process = host.process_limits();
        Self {
            storage: storage(cwd, host, &mounts),
            containers: containers(host),
            daemon: daemon(host),
            domains: domains(host),
            limits: limits::check(&process),
            mounts,
        }
    }
}

/// The Storage row: whether the working directory itself is on Btrfs, and where to work instead.
fn storage(cwd: &Path, host: &HostEnv, mounts: &BtrfsMounts) -> Check {
    let home = host.home.as_deref();
    let shown = shorten(cwd, home);
    if host.on_btrfs(cwd) {
        return project_storage(cwd, host, &shown);
    }
    let fstype = cwd_fstype(&host.mount_table, cwd);
    let first = mounts.points().first().map(|point| shorten(point, home));
    storage_row(&shown, false, fstype.as_deref(), first.as_deref())
}

/// The Storage row for a folder on Btrfs: the store its project's world uses must be usable, which
/// is the same read-only decision `up` makes for that project.
fn project_storage(cwd: &Path, host: &HostEnv, shown: &str) -> Check {
    let root = checkout_chain(cwd)
        .first()
        .map_or_else(|| cwd.to_path_buf(), |(path, _)| path.clone());
    let rows =
        match ForkLedger::open_reader(host.state_dir.clone()).and_then(|ledger| ledger.list()) {
            Ok(rows) => rows,
            Err(error) => return unusable_row(shown, &error.to_string()),
        };
    let store = match choose(host, &rows, &root) {
        StoreChoice::Use(store) | StoreChoice::Rehome { to: store, .. } => store,
    };
    match unusable_message(&store) {
        Some(message) => unusable_row(shown, &message),
        None => Check::new(
            "Storage",
            true,
            vec![
                Part::Path(shown.to_owned()),
                Part::Bold("on Btrfs".to_owned()),
                Part::Meta("this folder works".to_owned()),
            ],
            None,
        ),
    }
}

/// A failing Storage row whose evidence and remedy are the one refusal `up` prints for that store.
fn unusable_row(shown: &str, message: &str) -> Check {
    let (cause, next) = match message.split_once("\nnext: ") {
        Some((cause, next)) => (cause, Some(next.to_owned())),
        None => (message, None),
    };
    Check::new(
        "Storage",
        false,
        vec![
            Part::Path(shown.to_owned()),
            Part::Bold("not usable".to_owned()),
            Part::Meta(cause.to_owned()),
        ],
        next,
    )
}

/// The shipped `Storage` copy: the folder, one bold verdict phrase, one consequence or remedy.
///
/// Three parts means one separator each; the verdict is a single bold phrase so `--json` never
/// reads `~/demo · on · Btrfs · …`. `first_mount` is shell-quoted only where the `cd` needs it.
fn storage_row(
    shown: &str,
    on_btrfs: bool,
    fstype: Option<&str>,
    first_mount: Option<&str>,
) -> Check {
    if on_btrfs {
        return Check::new(
            "Storage",
            true,
            vec![
                Part::Path(shown.to_owned()),
                Part::Bold("on Btrfs".to_owned()),
                Part::Meta("this folder works".to_owned()),
            ],
            None,
        );
    }
    let place = match first_mount {
        Some(_) => fstype.map_or_else(
            || "this folder is on another filesystem".to_owned(),
            |fs| format!("this folder is on {fs}"),
        ),
        None => "no writable Btrfs mount found on this machine".to_owned(),
    };
    let next = storage_remedy(first_mount, "slipfork up", "slipfork doctor");
    let parts = vec![
        Part::Path(shown.to_owned()),
        Part::Bold("not on Btrfs".to_owned()),
        Part::Meta(place),
    ];
    // A writable Btrfs mount exists: the reader should work there, so the row warns and passes.
    if first_mount.is_some() {
        return Check::warned("Storage", parts, Some(next));
    }
    Check::new("Storage", false, parts, Some(next))
}

/// The `crun` version from its `--version` text: the first line's word after `version `, or
/// `installed` when no version can be read (an empty or unrecognised output).
fn crun_version(text: &str) -> String {
    text.lines()
        .next()
        .map(str::trim)
        .and_then(|first| {
            first
                .split_once("version ")
                .map(|(_, version)| version.trim().to_owned())
        })
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| "installed".to_owned())
}

/// Whether rootless container sandboxing can start on this host.
enum Sandbox {
    /// User namespaces work.
    Enabled,
    /// AppArmor denies the user-namespace clone.
    AppArmor,
    /// The kernel or sysctl refuses user namespaces.
    Unavailable,
}

fn containers(host: &HostEnv) -> Check {
    let Some(crun) = host.tool("crun").ok() else {
        return Check::new(
            "Containers",
            false,
            vec![
                Part::Bold("crun not installed".to_owned()),
                Part::Meta("rootless container sandboxing unavailable".to_owned()),
            ],
            Some("install crun (for example `sudo apt-get install crun`) and retry".to_owned()),
        );
    };
    let version = crun_version(&host.crun_version_text(&crun).unwrap_or_default());
    let label = format!("crun {version}");
    let (mut ready, mut parts, mut remedy) = match sandbox(host) {
        Sandbox::Enabled => (
            true,
            vec![
                Part::Bold(label),
                Part::Meta("rootless container sandboxing enabled".to_owned()),
            ],
            None,
        ),
        Sandbox::AppArmor => (
            false,
            vec![
                Part::Bold(label),
                Part::Meta("rootless container sandboxing blocked by AppArmor".to_owned()),
            ],
            Some(
                "sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 and retry"
                    .to_owned(),
            ),
        ),
        Sandbox::Unavailable => (
            false,
            vec![
                Part::Bold(label),
                Part::Meta("rootless container sandboxing unavailable".to_owned()),
            ],
            Some("sudo sysctl -w user.max_user_namespaces=2147483647 and retry".to_owned()),
        ),
    };
    // One row carries both tools a rootless world needs: `crun` for pods and `slirp4netns` for
    // world egress. Missing egress demotes the row but never hides the sandbox verdict.
    if host.tool("slirp4netns").is_err() {
        ready = false;
        parts.push(Part::Bold("slirp4netns not installed".to_owned()));
        parts.push(Part::Meta(
            "pods cannot reach PyPI, npm, or HTTPS".to_owned(),
        ));
        let egress_remedy =
            "install slirp4netns (for example `sudo apt install slirp4netns`) and retry";
        remedy = Some(match remedy {
            Some(sandbox) => format!("{sandbox}; {egress_remedy}"),
            None => egress_remedy.to_owned(),
        });
    }
    Check::new("Containers", ready, parts, remedy)
}

/// The sandbox verdict: user namespaces clone and the sysctl ceiling allows them, else AppArmor
/// when it is the enabled LSM, else unavailable.
fn sandbox(host: &HostEnv) -> Sandbox {
    let clone = host.can_unshare_user();
    let maximum = host.user_namespace_limit();
    if clone && maximum.is_none_or(|maximum| maximum > 0) {
        return Sandbox::Enabled;
    }
    if host.apparmor_enabled() {
        Sandbox::AppArmor
    } else {
        Sandbox::Unavailable
    }
}

fn daemon(host: &HostEnv) -> Check {
    // `daemon.sock` is a Unix socket, so `Path::is_file()` is always false; check the socket bit.
    let listening = fs::metadata(host.runtime_dir.join("daemon.sock"))
        .is_ok_and(|metadata| metadata.file_type().is_socket());
    if listening {
        return Check::new(
            "Daemon",
            true,
            vec![
                Part::Ok("running".to_owned()),
                Part::Meta("background user service active".to_owned()),
            ],
            None,
        );
    }
    Check::new(
        "Daemon",
        false,
        vec![
            Part::Bad("not running".to_owned()),
            Part::Meta("`slipfork up` starts it automatically".to_owned()),
        ],
        Some(
            "run `slipfork up` (packages enable `slipfork.service`; otherwise \
             `systemctl --user enable --now slipfork`)"
                .to_owned(),
        ),
    )
}

/// The ingress socket unit as shipped: packages use `/usr/lib`, hand installs `/etc`.
fn ingress_socket(install_root: &Path) -> Option<PathBuf> {
    ["etc/systemd/system", "usr/lib/systemd/system"]
        .iter()
        .map(|directory| install_root.join(directory).join("slipfork-ingress.socket"))
        .find(|path| path.is_file())
}

/// Whether OpenRC ships the ingress service under this install root.
fn openrc_ingress(install_root: &Path) -> bool {
    install_root.join("etc/init.d/slipfork-ingress").is_file()
}

fn domains(host: &HostEnv) -> Check {
    if host.ingress_service_active() {
        return Check::new(
            "Domains",
            true,
            vec![
                Part::Url("http://*.localhost".to_owned()),
                Part::Meta("local domain routing active".to_owned()),
            ],
            None,
        );
    }
    let openrc = openrc_ingress(&host.install_root);
    let socket = ingress_socket(&host.install_root);
    let detail = if openrc || socket.is_some() {
        "local domain routing inactive"
    } else {
        "local domain routing not installed"
    };
    let next = if openrc {
        "start it with `sudo rc-service slipfork-ingress start`"
    } else if socket.is_some() {
        "enable it with `sudo systemctl enable --now slipfork-ingress.socket`"
    } else {
        "packages enable `slipfork-ingress.socket`; otherwise copy \
         `/usr/share/slipfork/systemd/*` into the unit directories, then \
         `sudo systemctl enable --now slipfork-ingress.socket`"
    };
    Check::new(
        "Domains",
        false,
        vec![
            Part::Url("http://*.localhost".to_owned()),
            Part::Meta(detail.to_owned()),
        ],
        Some(next.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::{crun_version, storage_row};

    #[test]
    fn storage_row_is_three_parts_and_one_separator_each() {
        let ready = storage_row("~/demo", true, None, None);
        assert_eq!(ready.detail, "~/demo · on Btrfs · this folder works");
        assert_eq!(ready.parts.len(), 3, "one separator per seam: {ready:?}");
        assert_eq!(ready.detail.matches(" · ").count(), 2, "{:?}", ready.detail);
        assert!(ready.ok);
        assert_eq!(ready.next, None);

        let elsewhere = storage_row("~/demo", false, Some("xfs"), Some("~/slipfork"));
        assert_eq!(
            elsewhere.detail,
            "~/demo · not on Btrfs · this folder is on xfs"
        );
        assert_eq!(elsewhere.parts.len(), 3, "{elsewhere:?}");
        assert_eq!(
            elsewhere.detail.matches(" · ").count(),
            2,
            "{:?}",
            elsewhere.detail
        );
        assert!(elsewhere.ok && elsewhere.warn, "{elsewhere:?}");
        assert_eq!(
            elsewhere.next.as_deref(),
            Some("cd ~/slipfork, then run `slipfork up` there")
        );

        let unknown = storage_row("~/demo", false, None, Some("~/slipfork"));
        assert_eq!(
            unknown.detail,
            "~/demo · not on Btrfs · this folder is on another filesystem"
        );

        let spaced = storage_row("~/demo", false, Some("xfs"), Some("~/my drive"));
        assert_eq!(
            spaced.next.as_deref(),
            Some("cd ~/'my drive', then run `slipfork up` there"),
            "a mount with a space is quoted for the shell"
        );

        let none = storage_row("~/demo", false, Some("xfs"), None);
        assert_eq!(
            none.detail,
            "~/demo · not on Btrfs · no writable Btrfs mount found on this machine"
        );
        assert_eq!(none.detail.matches(" · ").count(), 2, "{:?}", none.detail);
        assert!(
            none.next
                .as_deref()
                .is_some_and(|next| next.starts_with("mount a Btrfs workspace image")),
            "{none:?}"
        );
    }

    #[test]
    fn crun_version_reads_the_first_line_and_falls_back_to_installed() {
        let real = "crun version 1.14.1\ncommit: 2c3c6f0a1b7e\nrundir: /run/user/1000/crun\n\
                    spec: 1.0.0\n+SYSTEMD +SELINUX +APPARMOR +CAP +SECCOMP +EBPF +YAJL\n";
        assert_eq!(crun_version(real), "1.14.1");
        assert_eq!(crun_version("  crun version 0.20  \n"), "0.20");
        assert_eq!(crun_version(""), "installed");
        assert_eq!(crun_version("\n"), "installed");
        assert_eq!(crun_version("crun 1.14.1\n"), "installed");
        assert_eq!(crun_version("crun version \n"), "installed");
    }
}
