//! One-off pods: the supervisor's door for `exec` into a service that is not running, or an image.
//!
//! Only the supervisor holds the sealed heads, dev mounts, identities and resolved env a pod spec
//! needs, so it listens on `<pods>/oneoff.sock`. The wire frames and the daemon's client live in
//! `slipfork_world::control::oneoff`; this module is the listener. Nothing here writes a service
//! record, and a discarded pod leaves no rootfs clone behind.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::thread;

use slipfork_world::control::{ONEOFF_TIMEOUT, OneOffAnswer, OneOffCall, one_off_socket_path};

use super::runtime::WorldRuntime;

/// Binds `<pods>/oneoff.sock` and answers each connection on its own thread.
pub(super) fn serve(runtime: Arc<WorldRuntime>, pods_dir: &Path) -> Result<(), String> {
    let path = one_off_socket_path(pods_dir);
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
    stream.set_read_timeout(Some(ONEOFF_TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let answer = match OneOffCall::decode(&line) {
        Ok(OneOffCall::Launch { subject, image }) => {
            match runtime.launch_one_off(&subject, &image) {
                Ok(pod) => OneOffAnswer::launched(pod),
                Err(failure) => {
                    OneOffAnswer::refused_with_errno(cause(&failure.message), failure.os_errno)
                }
            }
        }
        Ok(OneOffCall::Discard { pod }) => match runtime.discard_one_off(&pod) {
            Ok(()) => OneOffAnswer::done(),
            Err(error) => OneOffAnswer::refused(cause(&error)),
        },
        Err(error) => OneOffAnswer::refused(cause(&error)),
    };
    stream.write_all(&answer.to_line())
}
