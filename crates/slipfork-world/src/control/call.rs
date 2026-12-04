//! The one typed request/reply call over `<pods>/control.sock`: one frame out, one reply back.

use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::{InitFrame, Request, control_socket_path, decode_init_frame, encode};

/// The longest a caller waits on one control reply when it does not name its own budget.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// One control call's failure, typed by the stage that failed.
///
/// Its `Display` is the daemon's wording. A caller that words its own failure matches the variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// `control.sock` could not be resolved, reached, or configured.
    Socket(String),
    /// The request could not be encoded into one frame.
    Encode(String),
    /// The frame could not be written to the socket.
    Send(String),
    /// The reply line could not be read.
    Read(String),
    /// The reply line was not a valid init frame.
    Decode(String),
    /// The world refused the request with its own message.
    Refused(String),
    /// The world answered with a reply that carried neither `ok` nor `error`.
    Empty,
    /// The world closed the channel with a `Stopped` frame before replying.
    Stopped,
    /// The world answered with a frame that is not a reply (output or ready).
    UnexpectedFrame,
}

impl fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(cause)
            | Self::Encode(cause)
            | Self::Decode(cause)
            | Self::Refused(cause) => formatter.write_str(cause),
            Self::Send(cause) => write!(formatter, "send: {cause}"),
            Self::Read(cause) => write!(formatter, "read reply: {cause}"),
            Self::Empty => formatter.write_str("the world sent an empty reply"),
            Self::Stopped => formatter.write_str("the world stopped before replying"),
            Self::UnexpectedFrame => {
                formatter.write_str("unexpected frame on a reply-only channel")
            }
        }
    }
}

/// Sends `request` to the world's `control.sock` and returns the reply's `ok` payload.
///
/// # Errors
///
/// Returns the stage that failed; see [`RequestError`].
pub fn request(pods_root: &Path, request: &Request) -> Result<Value, RequestError> {
    request_within(pods_root, request, REQUEST_TIMEOUT)
}

/// Like [`request`], with a caller-bounded reply wait.
///
/// # Errors
///
/// Returns the stage that failed; see [`RequestError`].
pub fn request_within(
    pods_root: &Path,
    request: &Request,
    timeout: Duration,
) -> Result<Value, RequestError> {
    let path =
        control_socket_path(pods_root).map_err(|error| RequestError::Socket(error.to_string()))?;
    let mut stream = UnixStream::connect(&path)
        .map_err(|error| RequestError::Socket(format!("connect `{}`: {error}", path.display())))?;
    stream.set_read_timeout(Some(timeout)).map_err(|error| {
        RequestError::Socket(format!("configure `{}`: {error}", path.display()))
    })?;
    let bytes = encode(request).map_err(|error| RequestError::Encode(error.to_string()))?;
    stream
        .write_all(&bytes)
        .and_then(|()| stream.flush())
        .map_err(|error| RequestError::Send(error.to_string()))?;
    let mut line = String::new();
    BufReader::new(&stream)
        .read_line(&mut line)
        .map_err(|error| RequestError::Read(error.to_string()))?;
    match decode_init_frame(line.trim()).map_err(|error| RequestError::Decode(error.to_string()))? {
        InitFrame::Reply { ok, error, .. } => match (error, ok) {
            (Some(error), _) => Err(RequestError::Refused(error.message)),
            (None, Some(value)) => Ok(value),
            (None, None) => Err(RequestError::Empty),
        },
        InitFrame::Stopped { .. } => Err(RequestError::Stopped),
        InitFrame::Output { .. } | InitFrame::Ready { .. } => Err(RequestError::UnexpectedFrame),
    }
}
