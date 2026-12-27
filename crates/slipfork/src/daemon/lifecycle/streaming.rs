//! `shell` and `exec` relays: a real PTY master, or typed duplex frames for a pipe.
//!
//! Both tty verbs converge on [`Daemon::relay_world_pty`], so descriptor passing, resize pumping,
//! and the final `{"exit":n}` exist once. `exec` with `tty: true` reuses `shell`'s machinery but
//! keeps the caller's argv, while `shell` still builds bash/`psql`/`valkey-cli` argv in [`super::pty`].

use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use slipfork_world::control::{
    FrameLines, InitFrame, StreamFrame, discard_one_off, launch_one_off,
};

use super::super::frames::{FrameReader, write_frame};
use super::super::{Daemon, Failure, wire};
use super::pty::PtyLink;
use super::stream::{ExecLookup, ExecTarget, finish_exec, one_off_failure};

/// A one-off pod this `exec` started: the door that made it, its id, and the grey (`meta`) line
/// it prints.
struct OneOffPod {
    pods_dir: PathBuf,
    pod: String,
    note: String,
}

impl Daemon {
    /// Relays one `shell` as the `exec` of its resolved argv. A named target, a cwd pick, and a
    /// one-off image share `exec`'s resolve, one-off pod, PTY, and pipe paths.
    pub(in crate::daemon) fn handle_shell(
        &self,
        request: &wire::Request,
        reader: &mut FrameReader,
        writer: &mut UnixStream,
    ) -> Result<Value, Failure> {
        let params = self.core()?.shell_exec_params(&request.params)?;
        let exec = wire::Request {
            v: request.v,
            id: request.id.clone(),
            method: "exec".to_owned(),
            params,
        };
        self.handle_exec(&exec, reader, writer)
    }

    /// Relays one `exec`: a PTY master under `tty: true`, else world frames plus client input.
    ///
    /// A service that is not running, or an image id, first starts a fresh one-off pod. That pod is
    /// discarded when the command ends, however it ends, so no pod outlives its `exec`.
    pub(in crate::daemon) fn handle_exec(
        &self,
        request: &wire::Request,
        reader: &mut FrameReader,
        writer: &mut UnixStream,
    ) -> Result<Value, Failure> {
        let tty = request
            .params
            .get("tty")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // The supervisor builds the one-off pod, so the core lock is released before it boots.
        let lookup = self.core()?.resolve_exec(&request.params)?;
        let (target, one_off) = match lookup {
            ExecLookup::Running(target) => (target, None),
            ExecLookup::OneOff(spec) => {
                let note = spec.note();
                let pods_dir = self.core()?.live_pods_dir(&spec.project)?;
                let pod = match launch_one_off(&pods_dir, &spec.subject, &spec.image) {
                    Ok(pod) => pod,
                    Err(refusal) => return Err(one_off_failure(&self.core()?.host, refusal)),
                };
                let target = ExecTarget {
                    project: spec.project,
                    pod: pod.clone(),
                    argv: spec.argv,
                };
                (
                    target,
                    Some(OneOffPod {
                        pods_dir,
                        pod,
                        note,
                    }),
                )
            }
        };
        let note = one_off.as_ref().map(|one_off| one_off.note.as_str());
        let outcome = if tty {
            self.core()
                .and_then(|mut core| core.open_exec_pty(&request.params, &target))
                .and_then(|link| self.relay_world_pty(reader, writer, link, note))
        } else {
            self.relay_exec_frames(request, reader, writer, &target, note)
        };
        if let Some(one_off) = one_off
            && let Err(error) = discard_one_off(&one_off.pods_dir, &one_off.pod)
        {
            // The pod is still in the world: say so on the stream, before the final reply.
            let line = format!(
                "warning: could not remove one-off pod {}: {error}\nnext: slipfork down",
                one_off.pod
            );
            let frame = wire::event(&request.id, json!({ "kind": "warning", "line": line }));
            let _ = write_frame(writer, &frame);
        }
        outcome
    }

    /// The pipe `exec`: the one grey (`meta`) note, then typed output frames out and client input
    /// in.
    fn relay_exec_frames(
        &self,
        request: &wire::Request,
        reader: &mut FrameReader,
        writer: &mut UnixStream,
        target: &ExecTarget,
        note: Option<&str>,
    ) -> Result<Value, Failure> {
        let (mut client, stdin) = self.core()?.open_exec(&request.params, target)?;
        let id = request.id.clone();
        if let Some(note) = note {
            let frame = wire::event(&id, json!({ "kind": "note", "line": note }));
            if write_frame(writer, &frame).is_err() {
                return Err(Failure::new(
                    "client-gone",
                    "the client closed during `exec`",
                ));
            }
        }
        let pump = if stdin {
            Some(
                client
                    .input_writer()
                    .map_err(|error| Failure::new("world-unavailable", error.to_string()))?,
            )
        } else {
            None
        };
        std::thread::scope(|scope| {
            let handle = pump
                .map(|input| scope.spawn(move || super::super::frames::pump_input(reader, input)));
            let result = (|| -> Result<Value, Failure> {
                loop {
                    // A silent command writes nothing, so no failed write ever reports a client that
                    // was killed or interrupted: poll the connection itself, as the PTY relay does.
                    // Returning drops `client`, which closes the world stream, and the world kills
                    // the command's process group.
                    if super::super::frames::peer_closed(writer) {
                        return Err(Failure::new(
                            "client-gone",
                            "the client closed during `exec`",
                        ));
                    }
                    match client.poll() {
                        Ok(Some(StreamFrame::Output(event))) => {
                            let mut row = json!({
                                "kind": event.kind.as_str(),
                                "pod": event.pod,
                                "stream": event.stream.as_str(),
                                "line": event.line,
                            });
                            if event.more {
                                row["more"] = json!(true);
                            }
                            if event.unterminated {
                                row["unterminated"] = json!(true);
                            }
                            if let Some(data) = &event.data {
                                row["data"] = json!(data);
                            }
                            let frame = wire::event(&id, row);
                            if write_frame(writer, &frame).is_err() {
                                return Err(Failure::new(
                                    "client-gone",
                                    "the client closed during `exec`",
                                ));
                            }
                        }
                        Ok(Some(StreamFrame::Reply { ok, error })) => {
                            let value = finish_exec(&self.core()?.host, ok, error)?;
                            let code = value.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                            return Ok(json!({ "exit": code }));
                        }
                        Ok(None) => thread::sleep(Duration::from_millis(40)),
                        Err(error) => {
                            return Err(Failure::new("world-stream", error.to_string()));
                        }
                    }
                }
            })();
            let _ = writer.shutdown(std::net::Shutdown::Read);
            if let Some(handle) = handle {
                let _ = handle.join();
            }
            result
        })
    }

    /// The one PTY relay: hand the master to the client, pump resizes, read the final `exit`.
    ///
    /// The descriptor's payload is `pty`, or `pty` + newline + the one-off note the CLI prints
    /// before attaching: a note cannot travel as a frame, because the client reads the descriptor
    /// first.
    fn relay_world_pty(
        &self,
        reader: &mut FrameReader,
        writer: &mut UnixStream,
        PtyLink { mut socket, master }: PtyLink,
        note: Option<&str>,
    ) -> Result<Value, Failure> {
        let payload = match note {
            Some(note) => format!("pty\n{note}").into_bytes(),
            None => b"pty".to_vec(),
        };
        slipfork_world::fdpass::send_fd(writer, &payload, Some(master.as_fd())).map_err(
            |error| Failure::new("client-gone", format!("send the PTY descriptor: {error}")),
        )?;
        drop(master);
        let resizes = socket.try_clone().map_err(|error| {
            Failure::new(
                "world-unavailable",
                format!("clone the PTY socket: {error}"),
            )
        })?;
        std::thread::scope(|scope| {
            let handle = scope.spawn(move || super::super::frames::pump_resizes(reader, resizes));
            let result = (|| -> Result<Value, Failure> {
                let mut lines = FrameLines::new();
                loop {
                    if super::super::frames::peer_closed(writer) {
                        // Returning drops `socket`, which hangs up on the world; its supervisor
                        // kills the command's process group.
                        return Err(Failure::new(
                            "client-gone",
                            "the client closed during the PTY relay",
                        ));
                    }
                    let mut pollfd = libc::pollfd {
                        fd: socket.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: one valid `pollfd` lives across the call; 100ms bounds the wait so
                    // a vanished client is noticed promptly.
                    let ready = unsafe { libc::poll(&mut pollfd, 1, 100) };
                    if ready < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(Failure::new(
                            "world-stream",
                            format!("poll the PTY reply: {error}"),
                        ));
                    }
                    if ready == 0 {
                        continue;
                    }
                    let mut chunk = [0_u8; 4096];
                    let read = socket.read(&mut chunk).map_err(|error| {
                        Failure::new("world-stream", format!("read the PTY reply: {error}"))
                    })?;
                    if read == 0 {
                        return Err(Failure::new(
                            "world-stream",
                            "the world closed the PTY control socket",
                        ));
                    }
                    lines.extend(&chunk[..read]);
                    let Some(raw) = lines.next_line() else {
                        continue;
                    };
                    let text = std::str::from_utf8(&raw).map_err(|error| {
                        Failure::new("world-stream", format!("non-UTF-8 PTY reply: {error}"))
                    })?;
                    match slipfork_world::control::decode_init_frame(text.trim()) {
                        Ok(InitFrame::Reply { ok, error, .. }) => {
                            let value = finish_exec(&self.core()?.host, ok, error)?;
                            let code = value.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                            return Ok(json!({ "exit": code }));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            return Err(Failure::new("world-stream", error.to_string()));
                        }
                    }
                }
            })();
            // The terminal is over; end the resize reader so the scope can join.
            let _ = writer.shutdown(std::net::Shutdown::Read);
            let _ = handle.join();
            result
        })
    }
}
