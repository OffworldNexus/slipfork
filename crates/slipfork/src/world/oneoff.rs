//! One-off pods: the supervisor's door for `exec` into a service that is not running, or an image.
//!
//! Only the supervisor holds the sealed heads, dev mounts, identities and resolved env a pod spec
//! needs, so it listens on `<pods>/oneoff.sock`. The daemon asks it to [`launch`] one idle pod,
//! `exec`s the command into that pod through the world's own control socket, then [`discard`]s it.
//! Nothing here writes a service record, and a discarded pod leaves no rootfs clone behind.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use slipfork_world::control::{
    InitFrame, PROTOCOL_VERSION, Request, control_socket_path, decode_init_frame, encode,
};

use super::runtime::WorldRuntime;

/// The socket name inside the pods directory.
pub(crate) const SOCKET: &str = "oneoff.sock";
/// The longest the daemon waits on one launch, discard, or stop before it gives up.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// One request the daemon sends the supervisor, as one JSON line.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Call {
    /// Start one idle pod from `image`, with `subject`'s merged env; the answer names it.
    Launch { subject: String, image: String },
    /// Stop one pod this door launched and reap its rootfs clone.
    Discard { pod: String },
}

/// The supervisor's one JSON line back: a pod id on launch, or a remedy-bearing error.
#[derive(Debug, Serialize, Deserialize)]
struct Answer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pod: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Binds `<pods>/oneoff.sock` and answers each connection on its own thread.
pub(super) fn serve(runtime: Arc<WorldRuntime>, pods_dir: &Path) -> Result<(), String> {
    let path = pods_dir.join(SOCKET);
    let _ = fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).map_err(|error| format!("bind `{}`: {error}", path.display()))?;
    thread::Builder::new()
        .name("slipfork-oneoff".to_owned())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let runtime = Arc::clone(&runtime);
                thread::spawn(move || {
                    let _ = answer(&runtime, stream);
                });
            }
        })
        .map(|_| ())
        .map_err(|error| format!("start the one-off door: {error}"))
}

/// The cause of a world error: its Display appends `\nnext: <remedy>`, and the daemon supplies the
/// one remedy for a one-off refusal, so the door answers with the cause alone.
fn cause(message: &str) -> &str {
    message.split("\nnext:").next().unwrap_or(message)
}

/// Serves one request line; every refusal is answered, never dropped.
fn answer(runtime: &WorldRuntime, mut stream: UnixStream) -> std::io::Result<()> {
    // A silent client must not pin this thread: the read gives up after the same budget a call has.
    stream.set_read_timeout(Some(CALL_TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Call>(&line) {
        Ok(Call::Launch { subject, image }) => {
            runtime.launch_one_off(&subject, &image).map(|pod| Answer {
                pod: Some(pod),
                error: None,
            })
        }
        Ok(Call::Discard { pod }) => runtime.discard_one_off(&pod).map(|()| Answer {
            pod: None,
            error: None,
        }),
        Err(error) => Err(format!("unreadable one-off request: {error}")),
    };
    let answer = reply.unwrap_or_else(|error| Answer {
        pod: None,
        error: Some(cause(&error).to_owned()),
    });
    let mut bytes = serde_json::to_vec(&answer).unwrap_or_default();
    bytes.push(b'\n');
    stream.write_all(&bytes)
}

/// Starts one idle one-off pod of `image` with `subject`'s env and returns its id.
pub(crate) fn launch(pods_dir: &Path, subject: &str, image: &str) -> Result<String, String> {
    let call = Call::Launch {
        subject: subject.to_owned(),
        image: image.to_owned(),
    };
    call_door(pods_dir, &call)?
        .pod
        .ok_or_else(|| "the one-off door answered without a pod id".to_owned())
}

/// Stops and reaps one one-off pod; an id this world never launched is refused.
pub(crate) fn discard(pods_dir: &Path, pod: &str) -> Result<(), String> {
    call_door(
        pods_dir,
        &Call::Discard {
            pod: pod.to_owned(),
        },
    )
    .map(|_| ())
}

/// One request line out, one answer line back, over the one-off door.
fn call_door(pods_dir: &Path, call: &Call) -> Result<Answer, String> {
    let path = pods_dir.join(SOCKET);
    let mut socket = UnixStream::connect(&path)
        .map_err(|error| format!("connect `{}`: {error}", path.display()))?;
    socket
        .set_read_timeout(Some(CALL_TIMEOUT))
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
    let answer: Answer =
        serde_json::from_str(&line).map_err(|error| format!("decode one-off answer: {error}"))?;
    match answer.error {
        Some(error) => Err(error),
        None => Ok(answer),
    }
}

/// Stops one pod through the world init's `control.sock`, which kills its process group and
/// deletes it, exactly as `restart` stops a service.
pub(super) fn stop_pod(pods_dir: &Path, pod: &str) -> Result<(), String> {
    let request = Request::Stop {
        v: PROTOCOL_VERSION,
        id: format!("oneoff-stop-{pod}"),
        pod: pod.to_owned(),
    };
    let path = control_socket_path(pods_dir).map_err(|error| error.to_string())?;
    let mut socket = UnixStream::connect(&path)
        .map_err(|error| format!("connect `{}`: {error}", path.display()))?;
    socket
        .set_read_timeout(Some(CALL_TIMEOUT))
        .map_err(|error| format!("configure `{}`: {error}", path.display()))?;
    socket
        .write_all(&encode(&request).map_err(|error| error.to_string())?)
        .map_err(|error| format!("send stop for `{pod}`: {error}"))?;
    let mut line = String::new();
    BufReader::new(&socket)
        .read_line(&mut line)
        .map_err(|error| format!("read stop answer for `{pod}`: {error}"))?;
    match decode_init_frame(line.trim_end()).map_err(|error| error.to_string())? {
        InitFrame::Reply {
            error: Some(error), ..
        } => Err(error.message),
        InitFrame::Reply { .. } => Ok(()),
        _ => Err(format!(
            "the world init answered the stop of `{pod}` with an unexpected frame"
        )),
    }
}
