//! Interactive `exec`: one `crun exec` child inside a live pod, streaming stdio both ways.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;

use slipfork_world::control::{FrameLines, InitFrame, PROTOCOL_VERSION, Piece, Stream};

use crate::pod::{WorldShared, reap_zombies};
use crate::shared::{take_exit, wait_child};
use crate::{Fault, REMEDY_CRUN, REMEDY_PROTOCOL};

use super::lines::{
    IDLE, TempProcessSpec, peer_closed, pump_input, pump_pieces, refuse, refuse_fault, reply,
    write_piece,
};

/// Runs one command inside a live pod through `crun exec` and streams its stdio.
///
/// The reply follows the command's end, not the end of its pipes: a background process the command
/// started may keep stdout or stderr open, so the readers stop at the command's end (see
/// [`pump_pieces`]) and nothing waits on them.
pub(crate) fn serve_exec(
    shared: Arc<WorldShared>,
    request_id: String,
    pod: String,
    argv: Vec<String>,
    stdin: bool,
    mut stream: UnixStream,
    buffered: FrameLines,
) -> Result<(), Fault> {
    let Some(info) = shared.info(&pod) else {
        return refuse(
            &mut stream,
            &request_id,
            "no-pod",
            format!("pod `{pod}` is not running"),
        );
    };
    if argv.is_empty() {
        return refuse(
            &mut stream,
            &request_id,
            "empty-argv",
            "no command given".into(),
        );
    }
    // `crun exec` without `--process` defaults to uid 0 / gid 0 (unmapped in our identity-mapped
    // rootless pod userns -> `setresgid(0): EINVAL`, exit 255) and drops `config.json` `env`.
    // Deriving a mode-`0600` tmpfs `process.json` preserves identity uid/gid + pod env without
    // exposing secrets in `/proc/<pid>/cmdline`.
    let spec_file = match TempProcessSpec::write(&info, shared.next_exec_seq(), &argv) {
        Ok(file) => file,
        Err(fault) => {
            eprintln!("world init: {fault}");
            return refuse_fault(&mut stream, &request_id, "exec-failed", &fault);
        }
    };
    let mut command = shared.crun_command();
    command
        .args(["exec", "--process"])
        .arg(spec_file.path())
        .arg(&pod)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
        .process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(source) => {
            let fault = Fault::cause(
                format!("exec in pod `{pod}` with crun"),
                REMEDY_CRUN,
                source,
            );
            eprintln!("world init: {fault}");
            return refuse_fault(&mut stream, &request_id, "exec-failed", &fault);
        }
    };
    let child_pid = i32::try_from(child.id()).unwrap_or_default();
    shared.register_exec(child_pid);
    let client_gone = Arc::new(AtomicBool::new(false));
    let slot = child
        .stdin
        .take()
        .map(|stdin| Arc::new(Mutex::new(Some(stdin))));
    if let Some(slot) = slot {
        let input = stream
            .try_clone()
            .map_err(|source| Fault::cause("exec input clone", REMEDY_PROTOCOL, source))?;
        let gone = Arc::clone(&client_gone);
        // Detached on purpose: a pump blocked writing to a stdin pipe that a background process
        // holds ends with that process, and `shutdown` below ends it in the normal case.
        thread::spawn(move || pump_input(input, buffered, slot, gone));
    }

    // Each reader sends bounded pieces, never a whole line: one frame stays far below the client's
    // 1 MiB cap however long the child's line is. Readers are detached; see `pump_pieces`.
    let (sender, receiver) = mpsc::channel::<(Stream, Piece)>();
    let ended = Arc::new(AtomicBool::new(false));
    if let Some(stdout) = child.stdout.take() {
        let sender = sender.clone();
        let ended = Arc::clone(&ended);
        thread::spawn(move || pump_pieces(stdout, Stream::Stdout, sender, &ended));
    }
    if let Some(stderr) = child.stderr.take() {
        let sender = sender.clone();
        let ended = Arc::clone(&ended);
        thread::spawn(move || pump_pieces(stderr, Stream::Stderr, sender, &ended));
    }
    drop(sender);

    // Checked on every iteration: a chatty background process keeps `recv_timeout` busy, so the
    // command's end cannot wait for a quiet tick. The loop ends when both readers have sent what
    // they hold, which happens at the command's end even if a background process keeps a pipe open.
    let mut deliver = true;
    let mut finished = None;
    loop {
        if finished.is_none() {
            finished = take_exit(&shared, child_pid, &mut child);
            if finished.is_some() {
                ended.store(true, Ordering::Relaxed);
            }
        }
        match receiver.recv_timeout(IDLE) {
            Ok((kind, piece)) => {
                if write_piece(&mut stream, &request_id, &pod, kind, &piece).is_err() {
                    deliver = false;
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if shared.stopped() || client_gone.load(Ordering::Relaxed) || peer_closed(&stream) {
                    deliver = false;
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let code = match finished {
        Some(code) => code,
        None => match take_exit(&shared, child_pid, &mut child) {
            Some(code) => code,
            None => {
                // Only a command still running is killed: one that ended keeps what it started.
                if (!deliver || client_gone.load(Ordering::Relaxed) || shared.stopped())
                    && child_pid != 0
                {
                    slipfork_world::kill_tree(child_pid);
                }
                wait_child(&mut child, &shared, child_pid)
            }
        },
    };
    ended.store(true, Ordering::Relaxed);
    drop(spec_file);
    shared.unregister_exec(child_pid);
    // Unblock the stdin pump (it blocks on this socket, not on the child). It is never joined.
    let _ = stream.shutdown(Shutdown::Read);
    reap_zombies(&shared);
    if !deliver {
        return Ok(());
    }
    reply(
        &mut stream,
        &InitFrame::Reply {
            v: PROTOCOL_VERSION,
            id: request_id,
            ok: Some(serde_json::json!({ "exit_code": code, "pod": pod })),
            error: None,
        },
    )
}
