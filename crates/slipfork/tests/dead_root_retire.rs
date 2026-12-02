//! A root whose checkout and store are both gone: a same-name checkout never adopts the dead row,
//! and `down` removes that row.
//!
//! Real `/var/tmp` disk and the real `slipfork` binary; no Btrfs is needed. The dead store is a
//! path that never existed, so it is not a usable Btrfs store, and the fresh world boots in its
//! own store instead of the dead one.

use std::fs;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_world::WorldName;
use slipfork_world::ledger::{ForkLedger, RootRequest, StatePaths};

const NOW: i64 = 1_700_000_000_000;

fn scratch() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    let root = PathBuf::from("/var/tmp")
        .join(format!("slipfork-dead-root-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&root).expect("create the scratch root");
    root
}

fn run(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .output()
        .expect("the slipfork binary must be runnable")
}

fn shutdown(root: &Path) {
    let socket = root.join("run/daemon.sock");
    if let Ok(mut stream) = UnixStream::connect(socket) {
        let _ = stream.write_all(b"{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}\n");
        let mut reply = [0_u8; 256];
        let _ = stream.read(&mut reply);
    }
}

fn checkout(path: &Path) {
    fs::create_dir_all(path).expect("create the checkout");
    fs::write(path.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
}

fn ledger(state: &StatePaths, writer: bool) -> ForkLedger {
    fs::create_dir_all(&state.state_dir).expect("state dir");
    if writer {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(state.state_dir.join("daemon.lock"))
            .expect("daemon lock");
        ForkLedger::open_writer(state.clone(), lock).expect("writer")
    } else {
        ForkLedger::open_reader(state.state_dir.clone()).expect("reader")
    }
}

fn hello_rows(state: &StatePaths) -> Vec<String> {
    ledger(state, false)
        .list()
        .expect("rows")
        .worlds
        .into_iter()
        .filter(|row| row.world_name == "hello")
        .map(|row| row.checkout_path.display().to_string())
        .collect()
}

/// The dead row is registered under a checkout that vanishes, with a store that never existed.
#[test]
fn a_dead_root_is_retired_not_adopted_and_down_removes_it() {
    let guard = Scratch(scratch());
    let root = guard.0.clone();
    let state = StatePaths::new(root.join("state/slipfork"));
    let dead_store = root.join("gone/.slipfork-store");
    let old = root.join("a/hello");
    checkout(&old);
    let writer = ledger(&state, true);
    writer
        .register_root(RootRequest {
            name: WorldName::parse("hello").expect("valid name"),
            checkout_path: old.clone(),
            store_root: dead_store.clone(),
            now_ms: NOW,
        })
        .expect("register the dead row");
    drop(writer);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    // A same-name checkout runs `up`: the dead row is retired, never adopted into its store.
    let new = root.join("b/hello");
    checkout(&new);
    let up = run(&root, &new, &["up"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&up.stdout),
        String::from_utf8_lossy(&up.stderr)
    );
    assert!(!text.contains("adopted world"), "no adoption: {text}");
    assert!(
        text.contains("retired `hello`: its checkout"),
        "one informational retire line: {text}"
    );
    assert!(
        !text.contains(&format!("store: `{}`", dead_store.display())),
        "the fresh boot never fails against the dead store: {text}"
    );
    assert_eq!(
        hello_rows(&state),
        vec![new.display().to_string()],
        "exactly the new checkout owns `hello`"
    );

    // The vanished checkout is removed by `down`, and no read-only verb still lists it.
    fs::remove_dir_all(&new).expect("the new checkout vanishes");
    let down = run(&root, &root, &["down", "hello"]);
    assert_eq!(down.status.code(), Some(0), "{down:?}");
    assert!(
        hello_rows(&state).is_empty(),
        "`down` removes the broken root row"
    );
    let status = run(&root, &root, &["status", "--json"]);
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(
        !stdout.contains("\"world\":\"hello\""),
        "status no longer lists the removed world: {stdout}"
    );
}

/// Stops the scratch daemon and removes the scratch root, even when an assertion fails first.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        shutdown(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}
