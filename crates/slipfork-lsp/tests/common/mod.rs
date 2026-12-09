//! The stdio JSON-RPC harness for the `slipfork-lsp` integration tests: the real standalone server
//! as a child process, `Content-Length` framing, and a bounded wait on every reply.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The longest a test waits for the server before it fails instead of hanging.
const REPLY_DEADLINE: Duration = Duration::from_secs(20);

/// A live `slipfork-lsp` child. A reader thread frames its stdout into `messages`, so every wait is
/// a bounded `recv_timeout`, and stderr drains on its own thread so the pipe never fills.
pub struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: Receiver<Value>,
    stderr: Option<JoinHandle<String>>,
    next_id: i64,
}

impl Client {
    /// Starts the server and wires its stdio.
    pub fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_slipfork-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn `slipfork-lsp`");
        let stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            while let Some(message) = read_frame(&mut stdout) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let mut stderr_pipe = child.stderr.take().expect("stderr");
        let stderr = thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr_pipe.read_to_string(&mut text);
            text
        });
        Self {
            child,
            stdin: Some(stdin),
            messages,
            stderr: Some(stderr),
            next_id: 1,
        }
    }

    fn send(&mut self, message: &Value) {
        let body = serde_json::to_vec(message).expect("encode");
        let stdin = self.stdin.as_mut().expect("stdin is open");
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).expect("header");
        stdin.write_all(&body).expect("body");
        stdin.flush().expect("flush");
    }

    /// Sends a request and waits for its reply, skipping any notification in between.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        let deadline = Instant::now() + REPLY_DEADLINE;
        loop {
            let message = self.read_before(deadline);
            if message.get("id").and_then(Value::as_i64) == Some(id) {
                return message.get("result").cloned().unwrap_or(Value::Null);
            }
        }
    }

    /// Sends a notification; the server sends no reply.
    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }));
    }

    /// Waits for the next notification named `method`, skipping any other message.
    pub fn notification(&mut self, method: &str) -> Value {
        let deadline = Instant::now() + REPLY_DEADLINE;
        loop {
            let message = self.read_before(deadline);
            if message.get("method").and_then(Value::as_str) == Some(method) {
                return message.get("params").cloned().unwrap_or(Value::Null);
            }
        }
    }

    /// Shuts the server down with `shutdown` then `exit`, and asserts it exits cleanly in time.
    pub fn finish(mut self) {
        assert_eq!(self.request("shutdown", Value::Null), Value::Null);
        self.notify("exit", Value::Null);
        self.stdin = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("wait") {
                assert!(status.success(), "`slipfork-lsp` exited with {status}");
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let stderr = self
            .stderr
            .take()
            .and_then(|pipe| pipe.join().ok())
            .unwrap_or_default();
        panic!("`slipfork-lsp` did not exit after `exit`; stderr:\n{stderr}");
    }

    /// The next server message, failing once `deadline` passes.
    fn read_before(&mut self, deadline: Instant) -> Value {
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.messages.recv_timeout(wait) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => {
                panic!("no message from `slipfork-lsp` within {REPLY_DEADLINE:?}")
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("`slipfork-lsp` closed stdout before replying")
            }
        }
    }
}

impl Drop for Client {
    /// A test that panics mid-journey must not leave the server running.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads one `Content-Length` framed message; `None` once the server closes stdout.
fn read_frame(stdout: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = Some(value.trim().parse::<usize>().expect("length"));
        }
    }
    let mut body = vec![0_u8; length.expect("Content-Length")];
    stdout.read_exact(&mut body).expect("body");
    Some(serde_json::from_slice(&body).expect("json"))
}
