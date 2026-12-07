//! Request framing and the two poll loops: NDJSON streaming, and duplex stdin pumping.

use std::io::{Read, Write};
use std::os::fd::RawFd;

use base64::Engine as _;
use serde_json::Value;

use super::super::wire;
use super::wire::parse_response;
use super::{DaemonClient, DaemonError};

impl DaemonClient {
    /// Sends one request, forwards every `event` frame, and returns the final `ok` payload.
    ///
    /// # Errors
    ///
    /// Propagates transport failures and the daemon's typed error.
    pub fn call_streaming(
        &mut self,
        method: &str,
        params: Value,
        on_event: &mut dyn FnMut(&Value),
    ) -> Result<Value, DaemonError> {
        let id = self.begin(method, params)?;
        self.read_replies(&id, method, on_event)
    }

    /// Sends one request and pumps the injected stdin as base64 `input` frames.
    ///
    /// `input_fd` is polled alongside the daemon socket, so no reader thread and no ambient
    /// `std::io::stdin()` live in this client. Used by `shell`, `exec`, `db`, and `valkey`.
    pub fn call_duplex(
        &mut self,
        method: &str,
        params: Value,
        input: &mut dyn Read,
        input_fd: RawFd,
        on_event: &mut dyn FnMut(&Value),
    ) -> Result<Value, DaemonError> {
        let id = self.begin(method, params)?;
        let mut lines = slipfork_world::control::FrameLines::new();
        let mut input_done = false;
        loop {
            if self.is_interrupted() {
                return Err(DaemonError::new(
                    "interrupted",
                    format!("`{method}` interrupted"),
                ));
            }
            let mut fds = [
                libc::pollfd {
                    fd: std::os::fd::AsRawFd::as_raw_fd(&self.stream),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: input_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two valid `pollfd`s live across the call; 100ms bounds the wait.
            let ret = unsafe { libc::poll(fds.as_mut_ptr(), 2, 100) };
            if ret < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(DaemonError::new(
                    "daemon-unavailable",
                    format!("poll `{method}`: {error}"),
                ));
            }
            let readable = libc::POLLIN | libc::POLLHUP | libc::POLLERR;
            if !input_done && fds[1].revents & readable != 0 {
                let mut buffer = [0_u8; 8192];
                let forwarded = match input.read(&mut buffer) {
                    Ok(0) => {
                        input_done = true;
                        self.send_input(&id, "")
                    }
                    Ok(read) => {
                        let data =
                            base64::engine::general_purpose::STANDARD.encode(&buffer[..read]);
                        self.send_input(&id, &data)
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => Ok(()),
                    Err(_) => {
                        input_done = true;
                        self.send_input(&id, "")
                    }
                };
                match forwarded {
                    Ok(()) => {}
                    // A peer that refused has closed its socket while stdin is still queued: stop
                    // forwarding, and let the reply already in the socket carry the real refusal.
                    Err(error) if closed_peer(&error) => input_done = true,
                    Err(error) => {
                        return Err(DaemonError::new(
                            "daemon-unavailable",
                            format!("send stdin: {error}"),
                        ));
                    }
                }
            }
            if fds[0].revents & readable != 0 {
                let mut buffer = [0_u8; 8192];
                let read = match self.stream.read(&mut buffer) {
                    Ok(read) => read,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        return Err(DaemonError::new(
                            "daemon-unavailable",
                            format!("read `{method}` reply: {error}"),
                        ));
                    }
                };
                if read == 0 {
                    return Err(DaemonError::new(
                        "daemon-unavailable",
                        format!(
                            "the daemon closed the connection during `{method}` (see `{}`)",
                            self.socket.display()
                        ),
                    ));
                }
                lines.extend(&buffer[..read]);
                while let Some(raw) = lines.next_line() {
                    let text = std::str::from_utf8(&raw).map_err(|error| {
                        DaemonError::new("protocol", format!("non-UTF-8 daemon frame: {error}"))
                    })?;
                    if let Some(value) = parse_response(text, &id, on_event)? {
                        return Ok(value);
                    }
                }
            }
        }
    }

    /// Forwards this process's stdin to the daemon as base64 `input` frames; EOF sends an empty one.
    pub(super) fn send_input(&mut self, id: &str, data: &str) -> std::io::Result<()> {
        let bytes = wire::input(id, data);
        self.stream
            .write_all(&bytes)
            .and_then(|()| self.stream.flush())
    }

    pub(super) fn begin(&mut self, method: &str, params: Value) -> Result<String, DaemonError> {
        self.next += 1;
        let id = format!("cli-{}", self.next);
        let bytes = wire::request(&id, method, params);
        self.stream
            .write_all(&bytes)
            .and_then(|()| self.stream.flush())
            .map_err(|error| {
                DaemonError::new("daemon-unavailable", format!("send `{method}`: {error}"))
            })?;
        Ok(id)
    }

    pub(super) fn read_replies(
        &mut self,
        id: &str,
        method: &str,
        on_event: &mut dyn FnMut(&Value),
    ) -> Result<Value, DaemonError> {
        let mut lines = slipfork_world::control::FrameLines::new();
        loop {
            if self.is_interrupted() {
                return Err(DaemonError::new(
                    "interrupted",
                    format!("`{method}` interrupted"),
                ));
            }
            let mut pollfd = libc::pollfd {
                fd: std::os::fd::AsRawFd::as_raw_fd(&self.stream),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid `pollfd` lives across the call; 100ms keeps Ctrl-C responsive.
            let ret = unsafe { libc::poll(&mut pollfd, 1, 100) };
            if ret < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(DaemonError::new(
                    "daemon-unavailable",
                    format!("poll `{method}`: {error}"),
                ));
            }
            let readable = libc::POLLIN | libc::POLLHUP | libc::POLLERR;
            if pollfd.revents & readable == 0 {
                continue;
            }
            let mut buffer = [0_u8; 8192];
            let read = match self.stream.read(&mut buffer) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(DaemonError::new(
                        "daemon-unavailable",
                        format!("read `{method}` reply: {error}"),
                    ));
                }
            };
            if read == 0 {
                return Err(DaemonError::new(
                    "daemon-unavailable",
                    format!(
                        "the daemon closed the connection during `{method}` (see `{}`)",
                        self.socket.display()
                    ),
                ));
            }
            lines.extend(&buffer[..read]);
            while let Some(raw) = lines.next_line() {
                let text = std::str::from_utf8(&raw).map_err(|error| {
                    DaemonError::new("protocol", format!("non-UTF-8 daemon frame: {error}"))
                })?;
                if let Some(value) = parse_response(text, id, on_event)? {
                    return Ok(value);
                }
            }
        }
    }
}

/// Whether a failed stdin write means the daemon's socket is already closed: only that is absorbed.
fn closed_peer(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
    )
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc::{self, Receiver};
    use std::thread;

    use serde_json::{Value, json};

    use super::super::DaemonClient;

    /// Stdin that is ready on a real pipe but releases its bytes only once `gate` fires. The gate
    /// is the test's ordering: the bytes reach the socket after the daemon side has closed.
    struct GatedStdin {
        gate: Receiver<()>,
        data: &'static [u8],
        released: bool,
    }

    impl Read for GatedStdin {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.released {
                return Ok(0);
            }
            let _ = self.gate.recv();
            self.released = true;
            let len = self.data.len().min(buffer.len());
            buffer[..len].copy_from_slice(&self.data[..len]);
            Ok(len)
        }
    }

    /// A refusing daemon replies with its typed failure, then closes while the client still has
    /// stdin queued. The client's forward hits the closed socket, and that must not win: the
    /// refusal the daemon already sent is what the caller sees, not `send stdin: Broken pipe`.
    #[test]
    fn a_refused_exec_reports_the_daemon_refusal_not_the_closed_stdin() {
        let dir = tempfile::Builder::new()
            .prefix("sf-call-refusal")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        let socket = dir.path().join("d.sock");
        let listener = UnixListener::bind(&socket).expect("bind the loopback socket");
        let (gate_tx, gate_rx) = mpsc::channel::<()>();

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept the client");
            let mut request = String::new();
            BufReader::new(&stream)
                .read_line(&mut request)
                .expect("read the request");
            let id = serde_json::from_str::<Value>(&request).expect("a JSON request")["id"]
                .as_str()
                .expect("a request id")
                .to_owned();
            let frame = json!({
                "v": 1,
                "id": id,
                "error": {
                    "code": "ambiguous-target",
                    "message": "2 candidates: one, two",
                },
            });
            (&stream)
                .write_all(format!("{frame}\n").as_bytes())
                .expect("send the refusal");
            drop(stream);
            gate_tx.send(()).expect("release the client's stdin");
        });

        let client_stream = UnixStream::connect(&socket).expect("connect to the daemon");
        let mut client = DaemonClient {
            stream: client_stream,
            socket,
            next: 0,
            interrupt: None,
        };
        let (stdin_ready, mut stdin_writer) = std::io::pipe().expect("a stdin pipe");
        stdin_writer.write_all(b"x").expect("queue stdin");
        let mut stdin = GatedStdin {
            gate: gate_rx,
            data: b"queued after the refusal",
            released: false,
        };
        let error = client
            .call_duplex(
                "exec",
                json!({}),
                &mut stdin,
                stdin_ready.as_raw_fd(),
                &mut |_: &Value| {},
            )
            .expect_err("the refusal must come back");
        server.join().expect("the daemon thread finishes");

        assert_eq!(error.code, "ambiguous-target", "{}", error.message);
        assert_eq!(error.message, "2 candidates: one, two");
    }
}
