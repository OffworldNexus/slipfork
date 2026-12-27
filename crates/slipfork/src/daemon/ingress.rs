//! The daemon's `ingress.accept` handler: one accepted `:80` fd, routed and streamed.
//!
//! The stateless ingress forwards only the descriptor; every route decision is made here from the
//! live worlds' evaluated `Forkfile` tables, and each upstream connection is dialed through the
//! world's own `control.sock` (`Dial`) so traffic never has to be reachable from the host.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::net::TcpStream;
use std::os::fd::OwnedFd;
use std::path::PathBuf;

use slipfork_ingress::{IngressRegistry, serve_connection};

use super::Failure;

/// Serves the accepted connection against a snapshot of every world's route table.
pub(super) fn serve(
    registry: IngressRegistry,
    pods: BTreeMap<String, PathBuf>,
    fd: OwnedFd,
) -> Result<(), Failure> {
    let client = TcpStream::from(fd);
    // The route this exchange dialed last, so a 502 is logged against the world and port it failed for.
    let routed = RefCell::new(None);
    let outcome = serve_connection(client, &registry, |matched| {
        *routed.borrow_mut() = Some((matched.world.clone(), matched.port));
        let pods_dir = pods.get(&matched.world).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("world `{}` is no longer running", matched.world),
            )
        })?;
        slipfork_world::control::dial_tcp(pods_dir, matched.port).map_err(io::Error::other)
    });
    outcome.map_err(|error| {
        if let (Some(cause), Some((world, port))) = (error.upstream_fault(), routed.into_inner()) {
            eprintln!("slipfork daemon: 502 Bad Gateway for world `{world}` port {port}: {cause}");
        }
        Failure::new("ingress-failed", error.to_string())
    })
}
