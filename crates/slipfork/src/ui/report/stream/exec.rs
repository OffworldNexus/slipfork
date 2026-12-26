//! `exec` lines: a plain pipe passes the child's bytes through, `--json` and the verbatim layout
//! hold a `more` piece until its line ends.
//!
//! A plain pipe writes each piece's bytes as it arrives, to the stream it came from. `--json` and
//! the verbatim layout render whole lines, so an escape or `\r` is stripped from complete text
//! only. A line that is not UTF-8 is never stripped: it travels as exact bytes (base64 `data` in
//! JSON).

use std::io;

use base64::Engine as _;
use serde_json::{Value, json};

use super::{StreamRenderer, visible};

/// The exact bytes one `line` event carries: base64 `data` when present, else its text.
fn piece_bytes(event: &Value) -> Vec<u8> {
    match event.get("data").and_then(Value::as_str) {
        Some(data) => base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap_or_default(),
        None => event
            .get("line")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .as_bytes()
            .to_vec(),
    }
}

impl StreamRenderer {
    /// A plain-pipe `exec` piece: its bytes, then a line break unless the line continues or the
    /// stream ended without one.
    pub(super) fn pass_piece(&mut self, event: &Value, stream: &str, more: bool) {
        let unterminated = event
            .get("unterminated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut bytes = piece_bytes(event);
        if !more && !unterminated {
            bytes.push(b'\n');
        }
        self.write_raw(stream, &bytes);
    }

    /// Holds a `more` piece, or completes its line and renders it as one whole line.
    pub(super) fn assemble_line(
        &mut self,
        event: &Value,
        pod: &str,
        stream: &str,
        more: bool,
        ts_ms: Option<u64>,
    ) {
        let slot = usize::from(stream == "stderr");
        let bytes = piece_bytes(event);
        if more {
            let open = &mut self.open[slot];
            open.0 = pod.to_owned();
            open.1.extend_from_slice(&bytes);
            return;
        }
        let (_, mut whole) = std::mem::take(&mut self.open[slot]);
        whole.extend_from_slice(&bytes);
        if self.json() {
            self.write_json_line(pod, stream, ts_ms, &whole);
        } else {
            self.write_exec_line(&whole, ts_ms);
        }
    }

    /// Renders whatever a stream still holds when it ends, as one whole line.
    pub(super) fn flush_open_lines(&mut self) {
        for slot in 0..self.open.len() {
            let (pod, whole) = std::mem::take(&mut self.open[slot]);
            if whole.is_empty() {
                continue;
            }
            let stream = if slot == 1 { "stderr" } else { "stdout" };
            if self.json() {
                self.write_json_line(&pod, stream, None, &whole);
            } else {
                self.write_exec_line(&whole, None);
            }
        }
    }

    /// Renders one whole exec line: UTF-8 text through the usual `visible` strip, anything else as
    /// its exact bytes. The `-t` stamp leads either form.
    fn write_exec_line(&mut self, whole: &[u8], ts_ms: Option<u64>) {
        let stamp = match ts_ms {
            Some(ts) if self.timestamps => format!(
                "{} ",
                self.renderer
                    .palette()
                    .meta(&self.renderer.wall().timestamp(ts))
            ),
            _ => String::new(),
        };
        match std::str::from_utf8(whole) {
            Ok(text) => {
                let line = visible(text, self.renderer.color(), false);
                self.write(&format!("{stamp}{line}\n"));
            }
            Err(_) => {
                let mut bytes = stamp.into_bytes();
                bytes.extend_from_slice(whole);
                bytes.push(b'\n');
                self.write_raw("stdout", &bytes);
            }
        }
    }

    /// Writes exact bytes to the named stream: a non-UTF-8 exec line, or a passthrough piece.
    pub(super) fn write_raw(&mut self, stream: &str, bytes: &[u8]) {
        use std::io::Write as _;
        let result = if stream == "stderr" {
            let mut out = io::stderr().lock();
            out.write_all(bytes).and_then(|()| out.flush())
        } else {
            let mut out = io::stdout().lock();
            out.write_all(bytes).and_then(|()| out.flush())
        };
        if let Err(error) = result
            && error.kind() != io::ErrorKind::BrokenPipe
        {
            self.failed = true;
        }
    }

    /// One `--json` row for a whole output line: UTF-8 text as `line`, anything else as base64
    /// `data` with its exact bytes.
    fn write_json_line(&mut self, pod: &str, stream: &str, ts_ms: Option<u64>, whole: &[u8]) {
        let mut payload = match std::str::from_utf8(whole) {
            Ok(text) => json!({
                "pod": pod,
                "stream": stream,
                "line": visible(text, self.renderer.color(), true),
                "kind": "line",
            }),
            Err(_) => json!({
                "pod": pod,
                "stream": stream,
                "line": "",
                "kind": "line",
                "data": base64::engine::general_purpose::STANDARD.encode(whole),
            }),
        };
        if let Some(ts_ms) = ts_ms {
            payload["ts_ms"] = json!(ts_ms);
        }
        self.write_json(&payload);
    }
}
