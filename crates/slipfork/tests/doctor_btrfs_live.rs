//! Live (real Btrfs mounts, the shipped `slipfork` binary) proof of `slipfork doctor`'s populated
//! `Btrfs mounts:` list.
//!
//! One journey on a host with a real writable Btrfs mount: `doctor` run from `/` and from a project
//! on Btrfs lists the same mounts, and only the `Storage` verdict about the working directory
//! differs. The list is checked against the kernel's own mount table: it holds the project's own
//! mount and every effective (not shadowed by a later mount at the same point), read-write,
//! writable Btrfs mount outside the hidden and container-runtime storage. The install guide's
//! loop-mounted workspace image is one of them. It also holds nothing under `/snap` or
//! `/var/lib/snapd`.
//!
//! Precondition: `/` is not Btrfs, because the from-`/` journey asserts the `not on Btrfs` verdict.
//! The test fails closed otherwise.
//!
//! Nothing is mocked and no daemon is booted. A missing Btrfs root fails closed with a remedy.

#![cfg(feature = "live")]

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use live_lab::MOUNT_REMEDY;

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use slipfork_world::is_btrfs_path;

/// Storage the doctor never offers a project, whatever backs it.
const HIDDEN_ROOTS: [&str; 2] = ["/snap", "/var/lib/snapd"];
/// The doctor's documented noise: container-runtime and per-user storage, never a project home.
const RUNTIME_ROOTS: [&str; 8] = [
    "/var/lib/docker",
    "/var/lib/containers",
    "/var/lib/containerd",
    "/var/lib/podman",
    "/run/docker",
    "/run/containerd",
    "/run/podman",
    "/run/user",
];

/// One `/proc/self/mountinfo` line: where it is mounted, its filesystem and what backs it.
struct KernelMount {
    point: PathBuf,
    fstype: String,
    source: String,
    read_only: bool,
}

/// The scratch directories plus an isolated home, removed on `Drop`.
struct Run {
    root: PathBuf,
    project: PathBuf,
}

impl Run {
    fn new() -> Self {
        let Some(base) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty())
        else {
            panic!(
                "fail closed: SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test"
            )
        };
        let base = PathBuf::from(base);
        assert!(
            matches!(is_btrfs_path(&base), Ok(true)),
            "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            base.display()
        );
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_nanos();
        let root = base.join(format!("doctor-live-{}-{nanos}", std::process::id()));
        let project = root.join("project");
        fs::create_dir_all(&project).expect("create the project directory");
        fs::create_dir_all(root.join("home")).expect("create the isolated home");
        Self { root, project }
    }

    /// `slipfork doctor [args]` from `cwd`, plain (no colour) and with an isolated home.
    fn doctor(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .arg("doctor")
            .args(args)
            .current_dir(cwd)
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .expect("doctor must run")
    }

    fn json(&self, cwd: &Path) -> Value {
        let output = self.doctor(cwd, &["--json"]);
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "doctor --json from {} is not JSON ({error}): {}",
                cwd.display(),
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }

    fn text(&self, cwd: &Path) -> String {
        String::from_utf8(self.doctor(cwd, &[]).stdout).expect("doctor prints UTF-8")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let octal = (bytes[at] == b'\\' && at + 3 < bytes.len())
            .then(|| std::str::from_utf8(&bytes[at + 1..at + 4]).ok())
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match octal {
            Some(byte) => {
                out.push(byte);
                at += 4;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Every line of the kernel's own mount table, in mount order (a later line shadows an earlier one
/// at the same point).
fn kernel_mounts() -> Vec<KernelMount> {
    let table = fs::read_to_string("/proc/self/mountinfo").expect("read /proc/self/mountinfo");
    table
        .lines()
        .filter_map(|line| {
            let (head, tail) = line.split_once(" - ")?;
            let mut head = head.split_ascii_whitespace();
            let point = PathBuf::from(unescape(head.nth(4)?));
            let options = head.next()?;
            let mut tail = tail.split_ascii_whitespace();
            Some(KernelMount {
                point,
                fstype: tail.next()?.to_owned(),
                source: tail.next().unwrap_or_default().to_owned(),
                read_only: options.split(',').any(|option| option == "ro"),
            })
        })
        .collect()
}

/// The mounts a path actually sees: a later mount at the same point shadows the earlier ones.
fn effective(table: &[KernelMount]) -> Vec<&KernelMount> {
    table
        .iter()
        .enumerate()
        .filter(|(at, mount)| {
            !table[at + 1..]
                .iter()
                .any(|later| later.point == mount.point)
        })
        .map(|(_, mount)| mount)
        .collect()
}

fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        // SAFETY: `access` only reads the NUL-terminated path.
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

fn hidden(point: &Path) -> bool {
    HIDDEN_ROOTS.iter().any(|root| point.starts_with(root))
}

fn runtime(point: &Path) -> bool {
    RUNTIME_ROOTS.iter().any(|root| point.starts_with(root))
}

fn listed(json: &Value) -> Vec<PathBuf> {
    json["btrfs_mounts"]
        .as_array()
        .expect("btrfs_mounts is an array")
        .iter()
        .map(|point| PathBuf::from(point.as_str().expect("a mount point is a string")))
        .collect()
}

fn storage_detail(json: &Value) -> String {
    let checks = json["checks"].as_array().expect("checks is an array");
    let storage = checks
        .iter()
        .find(|check| check["name"] == "Storage")
        .expect("a Storage row");
    storage["detail"].to_string()
}

fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no `{needle}` line in:\n{text}"))
}

#[test]
fn doctor_lists_the_same_btrfs_mounts_from_everywhere_with_a_per_folder_verdict() {
    let root = Path::new("/");
    assert!(
        matches!(is_btrfs_path(root), Ok(false)),
        "fail closed: `/` is on Btrfs or its filesystem is unknown, so the from-/ journey cannot show `not on Btrfs`.\nnext: run the live lab on a host whose / is not Btrfs (ext4, xfs, ...)"
    );
    let run = Run::new();
    let project = run.project.canonicalize().expect("canonical project");

    let from_root = run.json(root);
    let from_project = run.json(&project);
    let mounts = listed(&from_project);

    // The list is populated and identical; only the verdict about the working directory moves.
    assert!(!mounts.is_empty(), "no Btrfs mount listed: {from_project}");
    assert_eq!(
        mounts,
        listed(&from_root),
        "the list must not depend on the cwd"
    );
    assert_eq!(from_project["cwd_ok"], true, "{from_project}");
    assert_eq!(from_root["cwd_ok"], false, "{from_root}");
    assert!(storage_detail(&from_project).contains("on Btrfs"));
    assert!(storage_detail(&from_root).contains("not on Btrfs"));

    // The list agrees with the kernel's table, mount point by mount point.
    let table = kernel_mounts();
    let visible = effective(&table);
    let kernel: Vec<&KernelMount> = table
        .iter()
        .filter(|mount| mount.fstype == "btrfs")
        .collect();
    let holding = visible
        .iter()
        .filter(|mount| project.starts_with(&mount.point))
        .max_by_key(|mount| mount.point.components().count())
        .expect("the project sits on a mount");
    assert!(
        mounts.contains(&holding.point),
        "the project's own mount `{}` is missing from {mounts:?}",
        holding.point.display()
    );
    for point in &mounts {
        assert!(!hidden(point), "`{}` is hidden storage", point.display());
        assert!(
            kernel.iter().any(|mount| &mount.point == point),
            "`{}` is not a Btrfs mount",
            point.display()
        );
    }
    // Every effective, read-write, writable Btrfs mount outside hidden and runtime storage (the
    // install guide's loop-mounted workspace image is one of them) must be listed.
    let required: Vec<&KernelMount> = visible
        .iter()
        .copied()
        .filter(|mount| mount.fstype == "btrfs")
        .filter(|mount| !mount.read_only && writable(&mount.point))
        .filter(|mount| !hidden(&mount.point) && !runtime(&mount.point))
        .collect();
    for mount in &required {
        assert!(
            mounts.contains(&mount.point),
            "writable Btrfs `{}` ({}) is missing from {mounts:?}",
            mount.point.display(),
            mount.source
        );
    }
    let loops = required
        .iter()
        .filter(|mount| mount.source.starts_with("/dev/loop"))
        .count();

    // The same journey in the human view: the same `Btrfs mounts:` line, a different Storage row.
    let plain_root = run.text(root);
    let plain_project = run.text(&project);
    let list_root = line_with(&plain_root, "Btrfs mounts:");
    assert_eq!(list_root, line_with(&plain_project, "Btrfs mounts:"));
    assert!(plain_root.contains("not on Btrfs"), "{plain_root}");
    assert!(plain_root.contains("next: cd "), "{plain_root}");
    assert!(plain_project.contains("on Btrfs"), "{plain_project}");
    assert!(!plain_project.contains("not on Btrfs"), "{plain_project}");
    assert!(!plain_root.contains('\u{1b}') && !plain_project.contains('\u{1b}'));

    // The proof lines for the issue thread: run with `--nocapture`.
    println!(
        "from /: {}\nfrom project: {}\n{}\n{} mounts listed, {} writable required, {} loop-mounted, {} hidden under /snap or /var/lib/snapd",
        line_with(&plain_root, "Storage").trim(),
        line_with(&plain_project, "Storage").trim(),
        list_root.trim(),
        mounts.len(),
        required.len(),
        loops,
        kernel.iter().filter(|mount| hidden(&mount.point)).count(),
    );
}
