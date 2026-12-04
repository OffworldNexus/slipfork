//! The one ingress exchange the live suites use to reach a world: the accepted socket is handed to
//! the daemon's `ingress.accept`, exactly as the `:80` socket activation does it. A pod's port is
//! never on host loopback, so a `127.0.0.1:<port>` probe can never reach a world; this route can.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// Why one exchange failed: the front door (`daemon.sock`) could not be reached, or another step.
#[derive(Debug)]
pub enum ExchangeError {
    /// `daemon.sock` refused the connection or was not there: the daemon is not listening.
    FrontDoor(std::io::Error),
    /// Any other step failed; the text names it.
    Step(String),
}

/// Hands one accepted `:80` descriptor to `ingress.accept` and returns the raw HTTP response,
/// keeping the front-door failure typed so a caller can tell a swapped daemon from a broken route.
///
/// # Errors
///
/// [`ExchangeError::FrontDoor`] when `daemon.sock` cannot be connected; [`ExchangeError::Step`]
/// for every other step.
pub fn ingress_exchange_checked(runtime: &Path, request: &str) -> Result<String, ExchangeError> {
    let step = |what: &str, error: std::io::Error| ExchangeError::Step(format!("{what}: {error}"));
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| step("bind the ingress probe listener", error))?;
    let address = listener
        .local_addr()
        .map_err(|error| step("read the ingress probe address", error))?;
    let mut client =
        TcpStream::connect(address).map_err(|error| step("connect the ingress probe", error))?;
    let (accepted, _) = listener
        .accept()
        .map_err(|error| step("accept the probe connection", error))?;
    let daemon =
        UnixStream::connect(runtime.join("daemon.sock")).map_err(ExchangeError::FrontDoor)?;
    slipfork_ingress::IngressHandoff::new(1)
        .send(&daemon, accepted.as_fd())
        .map_err(|error| {
            ExchangeError::Step(format!(
                "hand the accepted :80 descriptor to the daemon: {error}"
            ))
        })?;
    drop(accepted);
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| step("configure the ingress probe", error))?;
    client
        .write_all(request.as_bytes())
        .map_err(|error| step("write the ingress request", error))?;
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .map_err(|error| step("read the ingress response", error))?;
    Ok(response)
}

/// [`ingress_exchange_checked`] with every failure as one line of text.
///
/// # Errors
///
/// Returns the one step that failed, in words, so a caller can name it.
pub fn ingress_exchange(runtime: &Path, request: &str) -> Result<String, String> {
    ingress_exchange_checked(runtime, request).map_err(|error| match error {
        ExchangeError::FrontDoor(error) => format!("connect daemon.sock: {error}"),
        ExchangeError::Step(detail) => detail,
    })
}
