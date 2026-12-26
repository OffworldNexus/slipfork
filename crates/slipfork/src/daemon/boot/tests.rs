//! The daemon's reader of the supervisor's errno note, and the EOF failure a supervisor that exits
//! before `ready` leaves. Real disk, a real `HostEnv`, a real child process that has exited, and a
//! real checkout for the plan. No mocks.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use slipfork_image::RegistryCredentials;
use slipfork_world::{Lease, SlotsErrno, StoreLayout, WorldName};
use tempfile::TempDir;

use super::{BootIdentity, BootPaths, BootSession, BootSupervisor, slots_runtime};
use crate::daemon::lease::{Planned, desired_for};
use crate::world::HostEnv;

/// A host whose only fact the slot classifier reads is this process's own limits. Every other field
/// is a fixed value that these tests never read.
fn host_at(scratch: &Path) -> HostEnv {
    HostEnv {
        exe: scratch.join("slipfork"),
        path: vec![PathBuf::from("/usr/bin")],
        runtime_dir: scratch.join("run"),
        state_dir: scratch.join("state"),
        mount_table: Vec::new(),
        arch: std::env::consts::ARCH,
        uid: 1000,
        gid: 1000,
        resolv_conf: PathBuf::from("/etc/resolv.conf"),
        home: Some(scratch.join("home")),
        install_root: PathBuf::from("/"),
        display: false,
        ssh: false,
        color: false,
        opener: None,
        env: BTreeMap::new(),
        config_dir: scratch.join("config"),
        registry_credentials: RegistryCredentials::default(),
        store_override: None,
        drop_fault: None,
    }
}

/// One boot session for world `world`, built the way `up` builds it: its plan comes from the real
/// checkout's `desired_for`, and its supervisor is a real child process that has already exited. The
/// child's stdout is read to its end here, so it is at EOF exactly as `run` finds it.
fn exited_session(scratch: &Path, world: &str) -> BootSession {
    let project = scratch.join("app");
    fs::create_dir_all(&project).expect("create the checkout");
    fs::write(project.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
    let name = WorldName::parse(world).expect("a valid world name");
    let head = desired_for(&project, &name)
        .unwrap_or_else(|failure| panic!("the checkout must compile: {}", failure.message));
    let lease = Lease {
        v: 1,
        world: world.to_owned(),
        origin: world.to_owned(),
        world_epoch: head.world_epoch.clone(),
        spec: head.spec.clone(),
        head: head.head,
        seeds: Vec::new(),
        services: BTreeMap::new(),
        effects: BTreeMap::new(),
    };
    let mut child = Command::new("sh")
        .args(["-c", "exit 1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the stand-in supervisor");
    let pid = child.id();
    let mut stdout = child.stdout.take().expect("the stand-in's stdout is piped");
    child.wait().expect("reap the stand-in supervisor");
    let mut rest = Vec::new();
    stdout
        .read_to_end(&mut rest)
        .expect("read the closed stdout");
    assert!(rest.is_empty(), "the stand-in supervisor wrote nothing");

    let store = scratch.join("store");
    let paths = BootPaths {
        log: scratch.join("host.boot.log"),
        pods_dir: scratch.join("pods"),
        project,
        store_root: store.clone(),
        errno: StoreLayout::at(&store).host_boot_errno(&name),
    };
    let identity = BootIdentity {
        key: world.to_owned(),
        world_id: 1,
        world: world.to_owned(),
        planned: Planned { head, lease },
    };
    BootSession::new(
        identity,
        paths,
        BootSupervisor {
            stdout: Some(stdout),
            pid,
        },
        host_at(scratch),
    )
}

/// The supervisor's slot note becomes the same raw text every other slot failure shows on its
/// `runtime:` row, and the first read consumes it.
#[test]
fn a_slot_note_becomes_the_runtime_row_once() {
    let scratch = TempDir::new_in("/var/tmp").expect("disk-backed scratch");
    let host = host_at(scratch.path());
    let note = scratch.path().join("host.boot.errno.json");
    SlotsErrno {
        os_errno: libc::EAGAIN,
    }
    .write(&note)
    .expect("the supervisor writes its note");

    assert_eq!(
        slots_runtime(&host, &note),
        Some(crate::host::raw_os_error(libc::EAGAIN))
    );
    assert_eq!(
        slots_runtime(&host, &note),
        None,
        "the first read consumed the note"
    );
}

/// An errno that is not a slot exhaustion names no runtime row, and a boot with no note names none.
#[test]
fn a_non_slot_note_or_no_note_names_no_runtime_row() {
    let scratch = TempDir::new_in("/var/tmp").expect("disk-backed scratch");
    let host = host_at(scratch.path());
    let note = scratch.path().join("host.boot.errno.json");
    SlotsErrno {
        os_errno: libc::ENOENT,
    }
    .write(&note)
    .expect("write the note");

    assert_eq!(
        slots_runtime(&host, &note),
        None,
        "ENOENT is not a slot exhaustion"
    );
    assert!(!note.exists(), "the non-slot note is consumed too");
    assert_eq!(slots_runtime(&host, &note), None, "no note, no row");
}

/// A note that cannot be read is no row, and it is reported on stderr rather than read as absent.
#[test]
fn an_unreadable_note_names_no_runtime_row() {
    let scratch = TempDir::new_in("/var/tmp").expect("disk-backed scratch");
    let host = host_at(scratch.path());
    let note = scratch.path().join("host.boot.errno.json");
    fs::create_dir(&note).expect("a directory where the note should be");
    assert_eq!(slots_runtime(&host, &note), None);
}

/// The EOF failure of a real exited supervisor, with the real note the supervisor wrote, carries the
/// raw OS error for the `-v` row. Deleting the `slots_runtime` call from `supervisor_exited` fails it.
#[test]
fn a_supervisor_that_exits_with_a_slot_note_fails_with_the_runtime_row() {
    let scratch = TempDir::new_in("/var/tmp").expect("disk-backed scratch");
    let session = exited_session(scratch.path(), "demo");
    let note = session.paths.errno.clone();
    fs::create_dir_all(note.parent().expect("a logs dir")).expect("the store's logs dir");
    SlotsErrno {
        os_errno: libc::EAGAIN,
    }
    .write(&note)
    .expect("the supervisor writes its note");

    let failure = session.supervisor_exited();

    assert_eq!(failure.code, "supervisor-exited");
    assert!(
        failure
            .message
            .contains("the world supervisor exited before `demo` was ready"),
        "{}",
        failure.message
    );
    assert_eq!(
        failure.runtime,
        Some(crate::host::raw_os_error(libc::EAGAIN)),
        "the EOF failure puts the raw OS error on the `-v` row"
    );
    assert!(!note.exists(), "the EOF failure consumed the note");
}

/// The same real exited supervisor with no note: its failure has no runtime row.
#[test]
fn a_supervisor_that_exits_with_no_note_has_no_runtime_row() {
    let scratch = TempDir::new_in("/var/tmp").expect("disk-backed scratch");
    let session = exited_session(scratch.path(), "demo");

    let failure = session.supervisor_exited();

    assert_eq!(failure.code, "supervisor-exited");
    assert_eq!(failure.runtime, None, "no note, no `-v` row");
}
