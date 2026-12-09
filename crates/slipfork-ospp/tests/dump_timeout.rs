//! A dump client that stops reading mid-stream cannot stall the reference server.
//!
//! The reference dump endpoint serves connections one at a time. Client A opens the
//! first dump, reads a single byte and then stops reading while keeping its socket
//! open, so the sealed stream blocks once the pinned send buffer and A's receive
//! buffer are full. The server's write timeout must end A's connection with a
//! recorded reason, and client B's dump must then be served intact on the same listener.

// `critical_ospp` drives the rest of the reference server (live pushes, pairing, seal helpers).
#[allow(dead_code)]
mod support;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use slipfork_ospp::{
    OsppClaims, OsppClient, OsppTimeouts, SoftwareP256Key, SoftwareP256Signer, SubscribeRequest,
    SubscriptionEnv, WsOsppClient,
};
use support::server::{ReferenceOsppServer, ReferenceServerConfig};

/// Far larger than the pinned send buffer plus A's receive buffer, so a non-reading client wedges.
const PLAINTEXT_LEN: usize = 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
/// Generous for the reading client (per read, well above the write timeout), so load cannot flake it.
const CLIENT_IO: Duration = Duration::from_secs(10);

/// Deterministic, non-compressible bytes for the dump body.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

/// Split `http://127.0.0.1:<port>/dumps/<token>` into the authority and the path.
fn split_dump_url(url: &str) -> (&str, &str) {
    let rest = url
        .strip_prefix("http://")
        .expect("loopback dump URL uses http");
    rest.split_once('/').expect("dump URL has a path")
}

#[test]
fn a_stalled_dump_reader_times_out_and_the_next_dump_is_served_intact() {
    let signer = SoftwareP256Signer::new(
        SoftwareP256Key::from_scalar_bytes(&[0x21; 32]).expect("fixed machine key"),
    );
    let public_key = signer.public_key_hex().to_owned();
    let payload = pattern(PLAINTEXT_LEN);
    let server = ReferenceOsppServer::start_with_dump_write_timeout(
        ReferenceServerConfig {
            accepted_keys: vec![public_key],
            dumps: BTreeMap::from([("pg_databases.main".to_owned(), payload.clone())]),
            ..ReferenceServerConfig::default()
        },
        WRITE_TIMEOUT,
    );
    let client = WsOsppClient::new(
        server.endpoint(),
        Arc::new(signer),
        None,
        OsppTimeouts {
            handshake: Duration::from_secs(5),
            io: CLIENT_IO,
            pairing_approval: Duration::from_secs(5),
        },
    );
    let session = client
        .connect(Box::new(|_environment: SubscriptionEnv| {}))
        .expect("hello -> auth_ok");
    session
        .subscribe(&SubscribeRequest {
            id: "sub-1".to_owned(),
            remote: "git@github.com:acme/web.git".to_owned(),
            forkfile: "env app {\n    LOG_LEVEL = \"info\"\n}\n".to_owned(),
            claims: OsppClaims {
                resources: BTreeMap::from([("pg_databases".to_owned(), vec!["main".to_owned()])]),
                ..OsppClaims::default()
            },
        })
        .expect("subscribe -> env_resolved");

    let first = session
        .dump("sub-1", "pg_databases.main")
        .expect("first dump_ready");
    let second = session
        .dump("sub-1", "pg_databases.main")
        .expect("second dump_ready");

    // Client A takes the first dump, reads one byte, then stops reading with its socket open.
    let (authority, path) = split_dump_url(&first.url);
    let token = path.rsplit('/').next().expect("dump token");
    let mut stalled = TcpStream::connect(authority).expect("connect the stalled reader");
    stalled
        .set_read_timeout(Some(CLIENT_IO))
        .expect("read timeout");
    stalled
        .write_all(
            format!("GET /{path} HTTP/1.1\r\nhost: {authority}\r\nconnection: close\r\n\r\n")
                .as_bytes(),
        )
        .expect("send the stalled GET");
    let mut first_byte = [0_u8; 1];
    stalled
        .read_exact(&mut first_byte)
        .expect("first byte of the sealed stream");
    assert_eq!(
        first_byte[0], b'H',
        "the stream starts with the status line"
    );

    // Client B is served only after A's connection has ended, and must receive every byte.
    let mut restored = Vec::new();
    second
        .open(CLIENT_IO)
        .expect("open the second dump")
        .read_to_end(&mut restored)
        .expect("second dump streams to its sealed end");
    assert_eq!(restored.len(), payload.len());
    assert_eq!(Sha256::digest(&restored), Sha256::digest(&payload));

    // The failure is recorded before the listener accepts B, so one read after B suffices.
    let state = server.state();
    assert_eq!(
        state.dump_failures.len(),
        1,
        "only the stalled reader failed: {:?}",
        state.dump_failures
    );
    assert!(
        state.dump_failures[0].contains("write timeout"),
        "failure names the write timeout: {}",
        state.dump_failures[0]
    );
    assert!(
        !state.dump_failures[0].contains(token),
        "the failure leaked the bearer token"
    );
    assert_eq!(state.dump_urls, 2);

    // Only now release A's socket: closing it earlier would end the stream for the wrong reason.
    drop(stalled);
    session.close().expect("close");
    server.shutdown();
}
