//! Readiness for a service port: a dial counts only when a listener keeps the connection.
//!
//! A dev server such as Vite checks its port by binding it, closing it, and listening for real
//! seconds later. A connect that lands in that window sits in the throwaway listener's queue, and
//! the kernel resets it when the listener closes, so a successful dial alone is not readiness.

use std::io::{ErrorKind, Read};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::time::Duration;

use slipfork_world::control::dial_tcp;

/// How long a dialed connection must stay open before it counts as held by a real server.
const HOLD: Duration = Duration::from_millis(100);

/// One readiness check: `true` when a dial reaches a listener that keeps the connection.
pub(super) fn port_is_held(pods_dir: &Path, port: u16) -> bool {
    let Ok(mut stream) = dial_tcp(pods_dir, port) else {
        return false;
    };
    let verdict = match held_verdict(&mut stream) {
        Some(verdict) => verdict,
        // Still open after the hold: no reset came, so one more dial must land too.
        None => dial_tcp(pods_dir, port).is_ok_and(|again| {
            let _ = again.shutdown(Shutdown::Both);
            true
        }),
    };
    let _ = stream.shutdown(Shutdown::Both);
    verdict
}

/// `Some(true)` for data or a clean close (a server accepted), `Some(false)` for a reset (the
/// listener closed with this connection queued), and `None` while the connection stays open.
fn held_verdict(stream: &mut TcpStream) -> Option<bool> {
    if stream.set_read_timeout(Some(HOLD)).is_err() {
        return Some(false);
    }
    let mut byte = [0_u8; 1];
    match stream.read(&mut byte) {
        Ok(_) => Some(true),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ) =>
        {
            None
        }
        Err(_) => Some(false),
    }
}
