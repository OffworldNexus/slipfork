//! The typed NDJSON frames shared by the supervisor, the init, and separate clients.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::namespaces::NamespaceIdentity;

/// Frame version; both peers reject anything else.
pub const PROTOCOL_VERSION: u32 = 1;

/// A typed failure returned by the world init.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlError {
    /// Short machine-readable code (`launch-failed`, `invalid-pod`, …).
    pub code: String,
    /// One human line; never contains secret values.
    pub message: String,
    /// The OS error number behind a spawn failure, so the client classifies it without the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errno: Option<i32>,
}

impl ControlError {
    /// The typed error a failed reply carries. This is the one place an errno becomes
    /// [`Error::PodSpawn`]; any other failure takes `otherwise`, so each caller keeps its variant.
    #[must_use]
    pub fn into_error(self, message: String, otherwise: impl FnOnce(String) -> Error) -> Error {
        match self.errno {
            Some(errno) => Error::PodSpawn {
                message,
                source: std::io::Error::from_raw_os_error(errno),
            },
            None => otherwise(message),
        }
    }
}

/// Which stream one [`InitFrame::Output`] line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
    /// The merged `<pods>/logs/<id>.log` capture (replayed by `logs`).
    Combined,
}

impl Stream {
    /// The wire name shared by the daemon and the CLI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
            Self::Combined => "combined",
        }
    }
}

/// What one output line represents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputKind {
    /// A normal stdout/stderr line.
    #[default]
    Line,
    /// A `── <id> started|restarted ──` divider.
    Divider,
    /// No more lines for this pod in the current replay.
    Eof,
}

impl OutputKind {
    /// The wire name shared by the daemon and the CLI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Divider => "divider",
            Self::Eof => "eof",
        }
    }
}

/// Frames the world init writes to its control channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "kebab-case")]
pub enum InitFrame {
    /// Handshake: namespaces are live and loopback is up.
    Ready {
        /// Protocol version.
        v: u32,
        /// PID as seen inside the child PID namespace (always `1`).
        init_pid: u32,
        /// Namespace inode identities for the supervisor to verify.
        namespaces: NamespaceIdentity,
    },
    /// Answer to one request.
    Reply {
        /// Protocol version.
        v: u32,
        /// The request id being answered.
        id: String,
        /// Result payload on success.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<serde_json::Value>,
        /// Failure detail on error.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ControlError>,
    },
    /// One live output line from a run-once, `logs`, or `exec` request.
    Output {
        /// Protocol version.
        v: u32,
        /// The request id this line belongs to.
        id: String,
        /// Pod that produced the line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pod: Option<String>,
        /// Which stream produced the line.
        stream: Stream,
        /// Whether this is pod output, a divider, or the end of a pod's replay.
        #[serde(default)]
        kind: OutputKind,
        /// Epoch milliseconds when the line was captured, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ts_ms: Option<u64>,
        /// `true` when this piece continues the line before it: no line break follows it.
        #[serde(default, skip_serializing_if = "is_false")]
        more: bool,
        /// Base64 bytes of a piece that is not UTF-8; `line` is then empty.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        /// `true` when the stream ended here without a line break after this piece.
        #[serde(default, skip_serializing_if = "is_false")]
        unterminated: bool,
        /// The line, without its terminator.
        line: String,
    },
    /// Teardown is complete; the process exits `0` immediately after.
    Stopped {
        /// Protocol version.
        v: u32,
    },
}

/// Encodes one frame plus its newline terminator.
pub fn encode(frame: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(frame).map_err(|source| Error::Protocol {
        message: format!("could not encode a control frame: {source}"),
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Decodes one init frame, rejecting an unknown version.
pub fn decode_init_frame(line: &str) -> Result<InitFrame> {
    let frame: InitFrame = serde_json::from_str(line).map_err(|source| Error::Protocol {
        message: format!("bad init frame: {source}"),
    })?;
    let version = match &frame {
        InitFrame::Ready { v, .. }
        | InitFrame::Reply { v, .. }
        | InitFrame::Output { v, .. }
        | InitFrame::Stopped { v } => *v,
    };
    check_version(version)?;
    Ok(frame)
}

/// Fails closed on a protocol version the peer cannot speak.
pub fn check_version(version: u32) -> Result<()> {
    if version == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(Error::Protocol {
            message: format!("control protocol v{version} != v{PROTOCOL_VERSION}"),
        })
    }
}

/// One newline scanner for every NDJSON frame and captured log.
///
/// The pending buffer is the only place a partial line lives, so callers never re-scan
/// delimiters or hold a second copy. `feed` bounds the buffer at `cap` bytes by emitting
/// oversized pieces as their own line.
#[derive(Debug, Default)]
pub struct FrameLines {
    pending: Vec<u8>,
    /// The last [`Piece`] `feed_pieces` emitted left its line open (`more`).
    continued: bool,
}

impl FrameLines {
    /// An empty scanner.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends raw bytes.
    pub fn extend(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
    }

    /// Bytes held for an incomplete trailing line.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Pops one complete line without its `\n`.
    pub fn next_line(&mut self) -> Option<Vec<u8>> {
        let position = self.pending.iter().position(|byte| *byte == b'\n')?;
        let rest = self.pending.split_off(position + 1);
        let mut line = std::mem::replace(&mut self.pending, rest);
        line.truncate(position);
        Some(line)
    }

    /// Appends bytes and returns every completed line, cutting oversized lines at `cap`.
    pub fn feed(&mut self, bytes: &[u8], cap: usize) -> Vec<Vec<u8>> {
        self.extend(bytes);
        let mut lines = Vec::new();
        loop {
            if let Some(line) = self.next_line() {
                lines.push(line);
                continue;
            }
            if self.pending.len() > cap {
                lines.push(self.pending.drain(..cap).collect());
                continue;
            }
            break;
        }
        lines
    }

    /// Takes a trailing partial line (used when a producer stops without a newline).
    pub fn take_partial(&mut self) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }

    /// Ends a [`Self::feed_pieces`] stream: the trailing partial line, or an empty closing piece
    /// when the last piece left its line open. `None` when the stream already ended on a line break.
    pub fn finish_pieces(&mut self) -> Option<Piece> {
        if self.pending.is_empty() && !self.continued {
            return None;
        }
        self.continued = false;
        let bytes = self.pending.to_vec();
        self.pending.clear();
        Some(Piece {
            bytes,
            more: false,
            unterminated: true,
        })
    }

    /// Appends bytes and returns bounded [`Piece`]s, so no piece is longer than `cap` bytes.
    ///
    /// A line that ends within the first `cap` bytes is one whole piece; a longer one is cut into
    /// `cap`-byte pieces marked `more`. Rebuilding each whole line with its `\n` and each `more`
    /// piece as-is returns the input byte for byte, whatever the cut.
    ///
    /// Each piece owns a copy of exactly its own bytes, so its capacity is its length and a
    /// backlog of short lines holds no more memory than the lines themselves. The pending buffer is
    /// walked with an offset and its consumed prefix drained once, so one call is linear in its
    /// input however many lines it holds.
    pub fn feed_pieces(&mut self, bytes: &[u8], cap: usize) -> Vec<Piece> {
        let cap = cap.max(1);
        self.extend(bytes);
        let mut pieces = Vec::new();
        let mut start = 0;
        loop {
            let window_end = self.pending.len().min(start + cap);
            if let Some(index) = self.pending[start..window_end]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                pieces.push(Piece {
                    bytes: self.pending[start..start + index].to_vec(),
                    more: false,
                    unterminated: false,
                });
                start += index + 1;
                self.continued = false;
            } else if self.pending.len() - start >= cap {
                let cut = start + char_safe_cut(&self.pending[start..start + cap]);
                pieces.push(Piece {
                    bytes: self.pending[start..cut].to_vec(),
                    more: true,
                    unterminated: false,
                });
                start = cut;
                self.continued = true;
            } else {
                break;
            }
        }
        self.pending.drain(..start);
        pieces
    }
}

/// One bounded piece of a stream: a whole line (`more == false`, terminator removed) or the next
/// part of a longer line (`more == true`). See [`FrameLines::feed_pieces`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// The bytes exactly as the producer wrote them.
    pub bytes: Vec<u8>,
    /// Whether the line continues in the next piece.
    pub more: bool,
    /// The stream ended without a line break after this piece (its closing piece).
    pub unterminated: bool,
}

/// Where a full cut window may end without splitting a UTF-8 code point: before a trailing
/// incomplete sequence, which the next piece carries. A window on a boundary, or with invalid
/// bytes, is cut whole; invalid bytes then travel exactly as base64 `data`.
fn char_safe_cut(window: &[u8]) -> usize {
    match std::str::from_utf8(window) {
        Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => error.valid_up_to(),
        _ => window.len(),
    }
}

/// Serde skip predicate: a `false` continuation flag stays off the wire.
const fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    use super::{FrameLines, Piece};

    /// Rebuilds a stream: each piece's bytes, plus the line break that ends a whole line.
    fn rebuild(pieces: &[Piece]) -> Vec<u8> {
        let mut out = Vec::new();
        for piece in pieces {
            out.extend_from_slice(&piece.bytes);
            if !piece.more && !piece.unterminated {
                out.push(b'\n');
            }
        }
        out
    }

    #[test]
    fn utf8_lines_are_never_cut_inside_a_code_point() {
        let input = "aé€😀b\n€€€€€\n".as_bytes();
        let mut lines = FrameLines::new();
        let mut pieces = Vec::new();
        for byte in input.chunks(1) {
            pieces.extend(lines.feed_pieces(byte, 4));
        }
        pieces.extend(lines.finish_pieces());
        assert!(pieces.iter().all(|piece| piece.bytes.len() <= 4));
        assert!(
            pieces
                .iter()
                .all(|piece| std::str::from_utf8(&piece.bytes).is_ok()),
            "a valid UTF-8 line must never be cut inside a code point"
        );
        assert_eq!(rebuild(&pieces), input);
    }

    #[test]
    fn pieces_stay_bounded_and_rebuild_the_exact_stream() {
        let input = b"abcdefghij\nxy\n\nwxyz\nlong-without-end";
        let mut lines = FrameLines::new();
        let mut pieces = Vec::new();
        for chunk in input.chunks(3) {
            pieces.extend(lines.feed_pieces(chunk, 4));
        }
        pieces.extend(lines.finish_pieces());
        assert!(pieces.iter().all(|piece| piece.bytes.len() <= 4));
        assert!(
            pieces.iter().all(|piece| piece.bytes.capacity() <= 4),
            "a piece must own only its own bytes, never the buffer it was cut from"
        );
        assert_eq!(
            rebuild(&pieces),
            b"abcdefghij\nxy\n\nwxyz\nlong-without-end"
        );
    }

    #[test]
    fn many_short_lines_in_one_feed_keep_every_piece_its_own_size() {
        let mut input = Vec::new();
        for number in 0..50_000 {
            input.extend_from_slice(format!("{number}\n").as_bytes());
        }
        input.extend_from_slice(b"tail-without-end");
        let mut lines = FrameLines::new();
        let mut pieces = lines.feed_pieces(&input, 64);
        pieces.extend(lines.finish_pieces());
        assert_eq!(pieces.len(), 50_001);
        assert!(
            pieces
                .iter()
                .all(|piece| piece.bytes.len() <= 64 && piece.bytes.capacity() <= 64),
            "one large feed must not hand out pieces that pin the whole input"
        );
        assert_eq!(rebuild(&pieces), input);
    }
}
