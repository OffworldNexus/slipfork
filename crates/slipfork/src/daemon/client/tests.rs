use std::fs;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{STARTUP_CEILING, startup_remedy, wait_for_socket};

/// Real disk scratch space; `/tmp` is RAM-backed and never holds daemon state.
fn log_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    PathBuf::from("/var/tmp").join(format!(
        "slipfork-daemon-log-{name}-{}-{nanos}",
        std::process::id()
    ))
}

/// A fresh real directory holding one wait's daemon log and socket.
fn wait_dir(name: &str) -> PathBuf {
    let dir = log_path(name);
    fs::create_dir_all(&dir).expect("create the wait scratch directory");
    dir
}

/// A daemon that refused to start prints `error:` then `next:`; the last pair is the remedy.
#[test]
fn startup_remedy_returns_the_last_error_and_its_next_line() {
    let path = log_path("pair");
    fs::write(
        &path,
        "slipfork daemon: noise\n\
         error: open the world ledger: busy\nnext: check that the state directory is writable\n\
         error: state.db was written by a newer slipfork (migration m0009)\nnext: upgrade slipfork\n",
    )
    .expect("write the daemon log");
    assert_eq!(
        startup_remedy(&path, 0).as_deref(),
        Some("state.db was written by a newer slipfork (migration m0009)\nnext: upgrade slipfork")
    );
    let _ = fs::remove_file(&path);
}

/// Without an `error:`/`next:` pair the caller keeps its generic message.
#[test]
fn startup_remedy_is_none_without_a_pair() {
    let path = log_path("bare");
    fs::write(
        &path,
        "slipfork daemon: another daemon already holds the runtime lock\n",
    )
    .expect("write the daemon log");
    assert_eq!(startup_remedy(&path, 0), None);
    assert_eq!(
        startup_remedy(Path::new("/var/tmp/slipfork-daemon-log-missing"), 0),
        None
    );
    let _ = fs::remove_file(&path);
}

/// An earlier start's remedy sits before the spawn's offset and is never reported for this one;
/// a pair whose `next:` line is still being written is not reported yet.
#[test]
fn startup_remedy_reads_only_this_spawns_complete_pair() {
    let path = log_path("offset");
    let old = "error: old start failed\nnext: slipfork doctor\n";
    fs::write(&path, old).expect("write the daemon log");
    let from = u64::try_from(old.len()).expect("length fits");
    assert_eq!(startup_remedy(&path, from), None);
    fs::write(
        &path,
        format!("{old}error: open the world ledger: busy\nnext: check the state dir"),
    )
    .expect("write the daemon log");
    assert_eq!(startup_remedy(&path, from), None, "next line is incomplete");
    fs::write(
        &path,
        format!("{old}error: open the world ledger: busy\nnext: check the state dir\n"),
    )
    .expect("write the daemon log");
    assert_eq!(
        startup_remedy(&path, from).as_deref(),
        Some("open the world ledger: busy\nnext: check the state dir")
    );
    let _ = fs::remove_file(&path);
}

/// A real child that logs its own `error:`/`next:` pair and exits ends the wait at once with
/// that pair, long before `STARTUP_CEILING`, and no socket is ever needed.
#[test]
fn an_exited_child_reports_its_own_pair_at_once() {
    let dir = wait_dir("exited");
    let log = dir.join("daemon.log");
    let socket = dir.join("daemon.sock");
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(
            "printf 'error: open the world ledger: busy\\nnext: check the state dir\\n' >> \"$0\"; exit 1",
        )
        .arg(&log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the real child");
    let started = Instant::now();
    let error = wait_for_socket(
        &socket,
        Some(&mut child),
        &log,
        0,
        Instant::now() + STARTUP_CEILING,
        None,
        |_| Ok(Some(())),
    )
    .expect_err("a child that exits before answering is a failed start");
    let elapsed = started.elapsed();
    let _ = child.kill();
    let _ = child.wait();
    assert!(elapsed < Duration::from_secs(5), "waited {elapsed:?}");
    assert_eq!(error.code, "daemon-startup");
    assert_eq!(
        error.message,
        "open the world ledger: busy\nnext: check the state dir"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A real child that stays alive is waited for: the socket a real listener binds 300 ms later is
/// accepted, the child is still running then, and the live line is cleared when the wait ends.
#[test]
fn a_live_child_is_waited_for_until_its_socket_appears() {
    let dir = wait_dir("live");
    let log = dir.join("daemon.log");
    let socket = dir.join("daemon.sock");
    let mut child = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the real child");
    let binder = {
        let socket = socket.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            UnixListener::bind(&socket)
        })
    };
    let mut drawn: Vec<u8> = Vec::new();
    let started = Instant::now();
    let accepted = wait_for_socket(
        &socket,
        Some(&mut child),
        &log,
        0,
        Instant::now() + STARTUP_CEILING,
        Some(&mut drawn as &mut dyn Write),
        |stream| Ok(Some(stream)),
    );
    let elapsed = started.elapsed();
    let still_alive = child.try_wait().expect("poll the child").is_none();
    let listener = binder
        .join()
        .expect("the binder thread finishes")
        .expect("bind the socket");
    drop(listener);
    let _ = child.kill();
    let _ = child.wait();
    assert!(accepted.is_ok(), "the appearing socket is accepted");
    assert!(still_alive, "the wait kept the live child running");
    assert!(elapsed < Duration::from_secs(5), "waited {elapsed:?}");
    let text = String::from_utf8_lossy(&drawn).into_owned();
    assert!(text.contains("starting daemon ... "), "{text:?}");
    assert!(
        drawn.ends_with(b"\r\x1b[2K"),
        "the line is cleared: {text:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}
