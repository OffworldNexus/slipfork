//! The one-off door's wire: the daemon asks the supervisor to start or reap one `exec` pod over
//! `<pods>/oneoff.sock`, one JSON line each way.
//!
//! The supervisor owns the listener because only it holds the sealed heads and identities a pod
//! needs. The frames both sides share, and the daemon's client, live here beside `control.sock`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::socket::one_off_socket_path;

/// The longest one door call waits on either side before it gives up.
pub const ONEOFF_TIMEOUT: Duration = Duration::from_secs(120);

/// One request the daemon sends the supervisor, as one JSON line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OneOffCall {
    /// Start one idle pod from `image`, with `subject`'s merged env; the answer names it.
    Launch { subject: String, image: String },
    /// Stop one pod this door launched and reap its rootfs clone.
    Discard { pod: String },
}

impl OneOffCall {
    /// Decodes the request line a client sent.
    ///
    /// # Errors
    ///
    /// Returns a message naming the unreadable request when the line is not one [`OneOffCall`].
    pub fn decode(line: &str) -> Result<Self, String> {
        serde_json::from_str(line).map_err(|error| format!("unreadable one-off request: {error}"))
    }
}

/// The supervisor's one JSON line back: a pod id on launch, or the cause of a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneOffAnswer {
    /// The launched pod's id, when the call launched one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod: Option<String>,
    /// The refusal's cause, when the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The OS error behind a refusal that ran out of process slots, so the daemon classifies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errno: Option<i32>,
}

impl OneOffAnswer {
    /// The answer to a launch: the new pod's id.
    #[must_use]
    pub fn launched(pod: String) -> Self {
        Self {
            pod: Some(pod),
            error: None,
            errno: None,
        }
    }

    /// The answer to a discard: nothing to name.
    #[must_use]
    pub fn done() -> Self {
        Self {
            pod: None,
            error: None,
            errno: None,
        }
    }

    /// The answer to a refused call: its cause alone.
    #[must_use]
    pub fn refused(cause: &str) -> Self {
        Self {
            pod: None,
            error: Some(cause.to_owned()),
            errno: None,
        }
    }

    /// The answer to a refused call whose host ran out of process slots: the errno rides along.
    #[must_use]
    pub fn refused_with_errno(cause: &str, errno: Option<i32>) -> Self {
        Self {
            pod: None,
            error: Some(cause.to_owned()),
            errno,
        }
    }

    /// The answer as one JSON line, newline included.
    #[must_use]
    pub fn to_line(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(self).unwrap_or_default();
        bytes.push(b'\n');
        bytes
    }
}

/// Starts one idle one-off pod of `image` with `subject`'s env and returns its id.
///
/// # Errors
///
/// Returns the door's refusal, or a transport message when the door is missing or silent.
pub fn launch_one_off(
    pods_root: &Path,
    subject: &str,
    image: &str,
) -> Result<String, OneOffRefusal> {
    let call = OneOffCall::Launch {
        subject: subject.to_owned(),
        image: image.to_owned(),
    };
    let answer = call_door(pods_root, &call).map_err(OneOffRefusal::plain)?;
    if let Some(message) = answer.error {
        return Err(OneOffRefusal {
            message,
            errno: answer.errno,
        });
    }
    answer.pod.ok_or_else(|| {
        OneOffRefusal::plain("the one-off door answered without a pod id".to_owned())
    })
}

/// Stops and reaps one one-off pod; an id this world never launched is refused.
///
/// # Errors
///
/// Returns the door's refusal, or a transport message when the door is missing or silent.
pub fn discard_one_off(pods_root: &Path, pod: &str) -> Result<(), String> {
    let answer = call_door(
        pods_root,
        &OneOffCall::Discard {
            pod: pod.to_owned(),
        },
    )?;
    match answer.error {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

/// One refused one-off call: its cause, and the OS error when the host ran out of process slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneOffRefusal {
    /// The refusal's cause, without any remedy line.
    pub message: String,
    /// The errno of a spawn that failed for want of a process slot.
    pub errno: Option<i32>,
}

impl OneOffRefusal {
    /// A refusal with no OS error behind it.
    #[must_use]
    pub fn plain(message: String) -> Self {
        Self {
            message,
            errno: None,
        }
    }
}

/// One request line out, one answer line back, over the one-off door.
fn call_door(pods_root: &Path, call: &OneOffCall) -> Result<OneOffAnswer, String> {
    let path = one_off_socket_path(pods_root);
    let mut socket = UnixStream::connect(&path)
        .map_err(|error| format!("connect `{}`: {error}", path.display()))?;
    socket
        .set_read_timeout(Some(ONEOFF_TIMEOUT))
        .map_err(|error| format!("configure `{}`: {error}", path.display()))?;
    let mut bytes =
        serde_json::to_vec(call).map_err(|error| format!("encode one-off request: {error}"))?;
    bytes.push(b'\n');
    socket
        .write_all(&bytes)
        .map_err(|error| format!("send one-off request: {error}"))?;
    let mut line = String::new();
    BufReader::new(&socket)
        .read_line(&mut line)
        .map_err(|error| format!("read one-off answer: {error}"))?;
    let answer: OneOffAnswer =
        serde_json::from_str(&line).map_err(|error| format!("decode one-off answer: {error}"))?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::thread::{self, JoinHandle};

    use tempfile::TempDir;

    /// The pod root shape the daemon composes (`<runtime>/slipfork/pods/<world>`), so the socket
    /// lands in the tempdir's own `slipfork/` directory rather than beside it.
    fn pods_root(dir: &TempDir) -> std::path::PathBuf {
        let root = dir.path().join("slipfork/pods/door");
        fs::create_dir_all(&root).expect("create the pod root shape");
        root
    }

    use super::{OneOffAnswer, OneOffCall, discard_one_off, launch_one_off, one_off_socket_path};

    /// Binds a real socket at the door path under `dir` and answers one connection with `answer`,
    /// reading the call through the shared codec. This is a wire-codec fixture, not the
    /// supervisor's door: the real door is covered live by `critical_oneoff_live.rs`.
    fn answer_once(dir: &Path, answer: OneOffAnswer) -> JoinHandle<OneOffCall> {
        let path = one_off_socket_path(dir);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind the codec fixture socket");
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept one call");
            let mut line = String::new();
            BufReader::new(&stream)
                .read_line(&mut line)
                .expect("read the call line");
            stream
                .write_all(&answer.to_line())
                .expect("write the answer line");
            OneOffCall::decode(&line).expect("the client encoded a valid call")
        })
    }

    /// The shared frames encode and decode identically on both sides of a real `AF_UNIX` socket:
    /// a launch names its pod, a discard acknowledges, and a refusal surfaces its cause alone.
    /// This is a wire-codec test only; the supervisor's door is covered live by
    /// `critical_oneoff_live.rs`.
    #[test]
    fn the_one_off_codec_round_trips_over_a_real_socket() {
        let dir = TempDir::new_in("/var/tmp").expect("disk-backed pods dir");

        let codec = answer_once(
            &pods_root(&dir),
            OneOffAnswer::launched("oneoff-7".to_owned()),
        );
        let pod = launch_one_off(&pods_root(&dir), "web", "app").expect("launch names a pod");
        assert_eq!(pod, "oneoff-7");
        assert_eq!(
            codec.join().expect("codec thread"),
            OneOffCall::Launch {
                subject: "web".to_owned(),
                image: "app".to_owned(),
            }
        );

        let codec = answer_once(&pods_root(&dir), OneOffAnswer::done());
        discard_one_off(&pods_root(&dir), "oneoff-7").expect("discard acknowledges");
        assert_eq!(
            codec.join().expect("codec thread"),
            OneOffCall::Discard {
                pod: "oneoff-7".to_owned(),
            }
        );

        let codec = answer_once(
            &pods_root(&dir),
            OneOffAnswer::refused("`web` has no sealed image head"),
        );
        let refusal = discard_one_off(&pods_root(&dir), "oneoff-9").expect_err("refusal surfaces");
        assert_eq!(refusal, "`web` has no sealed image head");
        codec.join().expect("codec thread");
    }
}
